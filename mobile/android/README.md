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
no Firebase start-up provider in either manifest, exactly the permissions and exported
components the script lists in both, libraries, their GNU build IDs and the bundle's
symbol files (with a `.symtab`), the third-party notices in both, and 16 KB alignment of both;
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
  `AppLifecycleTest` (rotation is no move to the background, the process's first start is a move
  to the foreground, the order of the lifecycle calls, network reports), the push classes
  (`PushTokensTest`: the token's conditions and transitions, nothing at all for a new
  installation nobody signed in to, nothing asked or cleared while only accounts not known yet can
  say, a clear retried after a failed delete (the token's or the installation's) or in the next
  process, a failed, cancelled or unanswered Firebase call, a call given up that ends late (the
  waits run out by hand, `HandTime`), the token in nothing the flow carries, logs or holds;
  `PushGuardTest`: the manifest's and the sources' lines that no JVM test runs; `PushRulesTest`: the notification rules over a table
  of notes; `ReadElsewhereTest`: when a room read elsewhere takes its notification along;
  `PushCancelsTest`: which notifications go with a room, a thread and an account;
  `PushTapTest`: the tap's extras with hostile values, one data address per room, no
  replay from Recents; `PushSettingsTest`: the settings' lines, the permission's rules, the
  cancels; `PushCoreTest`: `AppCore` over a real `Rustket`, a start that resumes nothing until an
  activity starts, a push shown without the start, one that cannot be read yet waiting for it, the
  notices, the wiring of the token, the tap (a room the list lacks asks the server nothing), the ask after a sign-in, the cancels and the section; none of
  them lets a marker token or text reach the log, and every push log line has a fixed form), `AppCoreTest` (the app's core object over the REST stub: a login call's error, a
  sign-out's error, a refused link ending the pending browser login, a queued browser URL of an
  ended login, the reading rule, the server's version), `RoomListTest` (each field of a row to what
  is drawn, folded sections, a list and its filter, the first load, the strip and its saved line,
  links to rooms, the room screen, the settings), `RoomTimeTest`, `PictureLoaderTest`,
  `PictureRowTest` (the pictures the viewer goes along, its place while they change, the older page, the
  neighbour fetched beforehand, the saved picture, what a swipe and an arrow ask for),
  `RowStabilityTest` (a message row that did not change is not composed again: the types its functions
  take, against `compose-stability.conf` and the compiled classes), the picture process's
  tests (`decoder/`: `DecoderPolicyTest` for order, blame and rests, `WireTest` for what is taken from it,
  `DecoderLinkTest` with a process that dies, hangs or lies as told, `DecoderGuardTest` over the sources), `LetterAvatarTest`, `SearchTest`,
  `RoomListCoreTest` (search, sign-out, rooms, drafts, the room's session and links over the stub),
  `RoomTimelineTest` (a message's text to what is drawn, grouping, days, the divider, the top,
  the notes on what the core cut, saved rows instead of the first page's spinner),
  `RoomReadingTest` (rows on screen and their reports, paging, staying in place, the unread bar, the
  jump), `RoomSessionTest` (the open room over a fake handle: visibility, detaching once, sending,
  retry and discard, mark read, the jump, a new epoch, saved rows replaced by the page, the core's draft, the uploads beside the timeline), `RowTextsTest` (how much of a
  row's texts is drawn, against `mobile/rules/row-texts.json`, and "Show more"), `PictureFramesTest` (which pictures
  are decoded, by their headers alone), `AttachmentsTest` (each
  attachment kind to what is drawn, with missing fields, the nesting, a picture's place, sizes, the
  bounds of a row's texts, a file's address), `DownloadsTest` (one request per address for two
  askers, progress from another thread, cancel and its late progress, a failure kept until asked
  again, the errors' sentences, sign-out, a file the facade removed, what the viewer gives up, its action that
  waits for a file), `DownloadStateTest` (the next picture never has the last one's state), `MediaRulesTest` (what a
  tap on each attachment kind does in each state, the type handed to another app, the viewer's
  decode rules and sampling, a decoder that fails or runs out of memory, a decode freed after its
  screen was left, the picture freed while its screen is stopped, the bars over a black screen, the viewer's download caps, a picture shown as a file, the addresses the app
  reads, what happens to a save's document, its zoom arithmetic, the viewer's and player's place in the
  navigation, when a sound's screen is left for good), `AudioControllerTest` (the player's
  states through a fake: download first, play, pause, seek, another sound, the screen left, a
  failed download, a file that does not play, the audio focus, its loss given back and a play on
  after it), `UploadsTest` (a picked item's
  name, type and size limit known and unknown, a lying size and an endless stream, a failed or
  stopped copy, names that try to leave their directory, the start sweep, when a staged copy is
  deleted, the strip from an uploads list, the attach button by header state, the text's
  refusals), `SendSheetTest` (staging in order and at most ten, refused and unreadable items with
  their names, a provider that throws a runtime exception,
  remove, send in order with the text on the first file, a refusal kept, a refusal of the text, the
  sheet ending during a send, a copy deleted when its row leaves a room's list, the strip's
  buttons), `RoomReplyTest` (the quote bar's state, what a send passes on, each refusal's
  sentence), `MessageActionsTest` (the menu from an action list, its wait and
  `MessageGone`, a chip's tap, the quick row and the picker, who reacted, the editing state and each
  outcome of a save, the draft and reply kept aside, the leave question, delete, the link and the
  clipboard's confirmation, "Report" and "Report user" in the facade's order and the target each
  names), `SaveButtonTest` (which press of the button beside the
  field counts and what the next save of an edit replaces, against `mobile/rules/save-button.json`; a second
  tap on "Save", a text changed elsewhere, a refused send), `SelectTextTest` (the page of a message's text: what it shows, its copy's mark, where it stands,
  what closes it, nothing saved, logged or reported), `PickRoomTest` (forwarding: what the page lists, where
  it stands, the room picked and the way back, a refusal and its Retry, a forwarded message sent without
  words, nothing saved, printed or logged; a room marked unread is left for the list after the call went
  out), `ReportsTest` (the report sheet: the text counted and trimmed as the facade does, the
  field's bound and its "characters left", "Report" enabled and sent once, each end and its
  sentence, what is kept and what goes, a sheet closed while its report runs; source guards: the
  sheet opened only from the menu's two entries and the card's row, the description in no log
  line, saved state or file), `CallsTest` and `CallsCoreTest` (video calls: the card in every
  state, the start sheet and when it can be left, each failure's sentence, one start and one join
  at a time, the newest tap's call, a tap that stops counting, the address held for the
  activity, taken once and dropped; source guards: nothing saved, the intent's flags, no camera or microphone permission),
  `CollapsedRowsTest` (the line of an ignored or blocked author's row
  and what a tap does, what such a row draws and what not, a shown row kept with the timeline's
  memory; a source guard over the row composable), `FindTest` (the search's sections and lines, which answer belongs
  to which text, a `Cancelled` answer, a partial answer and its Retry, the text's limit),
  `TargetsTest` (a target's session: the room id from the handle, the handle taken once or
  detached, each failure's sentence; the room session over a target's handle, a preview; the
  screen without a list row; the navigation, a preview not restored; what each mention and link
  opens), `JoinTest` (the join bar's states, an unreadable preview, a join busy until it answers,
  a wrong code, the composer only after the header), `DirectoryTest` (tabs by abilities, sorts,
  a row's target, paging once per reach, a new query dropping old pages and late answers, a
  failure's Retry, the navigation), `NewRoomTest` (the "new" entries by abilities, what Start
  opens, the people picker's scope, limit, duplicates and rows, which answer belongs to which
  text; the form's name check after a pause, an older answer ignored, Create only for `Ok`, the
  fields sent, each refusal, the unknown outcome without a blind retry, a failed check's Retry,
  restored fields, the fields' limits; the saved state and the navigation), `StartCoreTest`
  (`AppCore`'s wiring over the REST stub with `open_target` and `create_room` answered by fakes:
  the handle an open answered is the room session's, joins through it and is detached once; an
  answer after the screen was left is closed; a created room opens by its id; Start opens once;
  a mention's tap and the user's own name; a form restored before its account comes back),
  `ShowTest` (a screen's `reveal` request: running, `Shown` scrolled to once and marked until the
  mark ends, announced once, `NotLoaded`, `Gone`, the silent endings and another error, a newer
  request replacing an older one whose late answer is ignored, the session's end; the chain of
  steps in each branch: the room on screen or another, with and without `locate`, a thread, a
  failure at each step and where the user is left, `MessageGone`; a link's tap: with a target, to
  the browser, a second tap while the first is answered; "Load older messages" after a `true`
  that showed nothing, and the app's paging going on after a `true` at once), `RoomStackTest`
  (rooms opened from inside one another: Back to where the user was, the list replacing them, at
  most eight, a room of the stack to the front, a room the facade closed, what a process death
  restores), `ShowCoreTest` (`AppCore` over the REST stub with `open_target` answered by fakes:
  the session of a room under another kept and the same after Back, each room leaving the stack
  detached once, the oldest dropped, a room of the stack to the front without a second open, a
  quote's message located and revealed, a link's room opened over the room and Back to it, a
quote of another room's message opened where `quote_target` says, a quote without a target in
its own room, a `rocketchat://room` link's message shown once its room is open),
  `SearchBlockTest` (a room that is not searched: each reason's sentence and the button, the hits and the words that go with the field, the lists without them, the field back),
  `MessageSearchTest` (a room's search: no call for a blank text, which answer belongs to which
  text, the cancelled call of an older text, the keyboard's action, the field's limit, paging by
  `next_offset` once per reach, nothing found, each failure's sentence and its Retry, a rate
  limit's wait without a call of its own, a restored text, the rows' marks, no text in the state's
  `toString`), `SearchAllTest` (the search of every room over a fake handle: the pause and the
  keyboard's action, a blank field cleared at once, only the newest serial shown and the old
  lines dimmed meanwhile and until the new text has a group or has ended (also offline), a stale
  line's own text and no `room_hits` for it, the lines dimmed under a refusal, a serial's first
  snapshot read once its call answered and never over a newer one, an answer of `room_hits` for a
  serial no longer shown dropped, a space typed after the word, a late snapshot of an old handle
  after a reopen, expand, fold
  and `room_hits` asked again only for a changed count or an empty answer, `NotConnected` asked
  again once and only once (at once when the account reads online), a text too long, `on_closed`
  of both kinds (a replaced search said as ended, asking nothing), the handle opened once and
  detached once (also one the facade ended when the scope ends first), any other exception with
  Retry or "Search again", one reopen per ask after `UnknownRoom`, nothing asked on a return to the screen or from the background, a restored text
  asked once, a failed open and its Retry, the progress sentence's pace, no text in a log line),
  `SearchAllRulesTest` (each phase's and counter's sentence, each stop's, the body by state, the
  lines and their keys, a group arriving above, the room list's "Search messages" entry, no text
  in the state's `toString`, the state compared by identity, where the list stands when its lines
  change, after a fold and when it is made anew), `SearchAllNavTest` (the search over the room list, a room opened
  from a hit over it and Back to it, its model kept and ended once, the saved state), `SearchNavTest` (the search over its room, a hit of the room with the search behind
  it and Back to it, a thread's hit over the search, the search leaving with its room, what a
  process death keeps), `SearchCoreTest` (`AppCore` over the REST stub with the room on a fake
  handle: the search of every room opened with the room list's text and ended by another
  workspace; the search asked of the room's handle, a hit revealed at its time without `locate`, Back
  to the same search with its text, hits and place, closing it cancelling its call),
  `PanelNavTest` (the details over the room and the screens over them, Back through them, a list's
  message with the list behind it, a search or a thread list over the details, a room over a
  list and Back to it, a room's search and screens under another room, a picture over the files
  only, a list's hit after a search's returning to the list, a sound of the files kept only while
  they are, what a process death keeps), `RoomDetailsTest` (a read per new digest and none for
  the same digest twice, a failed read and its Retry, the entries, actions, marks and kind by
  record, an action once per tap and done only after the facade, the confirmations, each
  failure's sentence and the unknown outcome, the sheet's failure in itself until it closes, an
  action that outlives its screen and runs once per room, the texts' links, no text in the
  state), `PanelListsTest` (a message list asked at once and paged as the search, its title and
  empty sentence, a refusal; the files by type and name, an older answer ignored, paging once per
  reach (reached again while a page is asked), a tap by shape, a row without an address and why,
  a thumbnail only for a small picture),
  `DetailsCoreTest` (`AppCore` over the REST stub with rooms on fake handles: the details read on
  the room's handle and again for a new digest only, hide and leave closing the room's screens
  after the facade answered, one's own leave not said as "no longer available" and said as left
  in either order of the room's end and the answer, a later removal said, a hide that goes on
  when the details are left, a refused leave, a list's message and Back to the same list, a list's
  call ended with its screen, a list and the files restored behind their room asking only in
  front, the details' place kept under an entry, a search under another room back as it was, the
  room list's sheet on a handle of its own detached once, opened again by Retry, a failure said in
  it, the saved state), `LostMessagesTest` (`AppCore` over the REST stub with `kept_messages`
  answered by a fake: a message that went with its room said once per room, the room on screen
  with one sentence, nothing for a room the user ended here, after a sign-out or to another user,
  a question only after a rise and one at a time), `PeopleTest` (the local
  time from the offset, also with minutes and across midnight, and when the clock moves on; a
  card's "Message" (the direct room, by user name, none on one's own card or when the user cannot
  write), its role chips (the room's first); which card is asked by id and
  which by user name; a card loading, shown, failed with Retry, a rate limit's wait, an unknown
  user without Retry, closed with its call cancelled; the members asked at once with their total,
  paged once per reach, "online only" and a text replacing the rows with an older call cancelled,
  `NotAllowed`, asked only in front and again on a pull; when a screen over a room is in front),
  `PeopleCoreTest` (`AppCore` over the REST stub: the members on the room's handle and a member's
  card whose "Message" opens the direct room over them, Back to the same list; a new direct room by
  user name; one's own card; a `@user` mention opening the card and a room's mention the room; a
  card closed by any change of the navigation and by another card, its call cancelled; a direct
  room's partner on its details, "Message" showing that room, the card ended with the details; a
  directory person's card without a room and Back to the directory), `MemberActionsTest` (each
  action `member` offers shown and no other, Block or Unblock after them where `block` or, from
  another room, `blocking` offers it (blocking only on a direct message's details), a block from a
  room sent once with its question and each end's sentence, also halfway, "Report user" where `can_report`, the
  confirmations before mute, remove and block only (in a `DialogText`), a block said and the card
  read again offering Unblock, one
  action at a time, the card read again after each outcome, each outcome's sentence, a call not
  stopped by closing the card, nothing sent again by a card opened anew, no name in the state),
  `AddPeopleTest` (the picker's limit of 50 and its stale answers, Add sent once, each part of the
  outcome where it belongs, "Try again" with exactly the names not tried after the rate limit's
  wait, a call left before its end, no name in the state), `InviteLinkTest` (the link asked once
  per tap, each failure's sentence, the caption, the link never in a `toString`), `AdminCoreTest`
  (`AppCore` over the REST stub: a member's action on the room's handle going on when the card
  closes, "Add users" over the members, the invite link only in its sheet and never in the saved
  state), `RoomSettingsTest` (the form's fields from the record and each lock, Save only on a
  difference and only the fields that differ, texts sent exactly as typed, the question before a
  type change, each outcome rebuilt from the record read again with the user's edits kept after a
  refusal or an unknown outcome, one save at a time, "Discard changes?", a form left while it
  saves, a restored form, the saved state and no text in a `toString`), `RoomNotifyTest`
  (a room's notification settings: the word and the entry, a change shown at once, kept once saved
  and taken back with its sentence, changes made while one runs, also from a closed screen, a change
  from elsewhere), `DiscussionsTest`
  (a room's discussions and a team's rooms: pages, search, failures; the form of a new one: its
  fields, one call per tap, no first message where none may go, each failure's sentence, left while
  it runs, its place on the navigation and in the saved state), `RoomAdminActionsTest`
  (archive, unarchive and delete offered by the record and only on the details, their
  confirmations and buttons, busy while running, each outcome's sentence), `SettingsCoreTest`
  (`AppCore` over the REST stub: the form saved on the room's handle and closed after `Ok`, Back
  with unsaved edits, its edits in the saved state and back after a process death with nothing
  sent, archive on the room's handle, a delete closing the room quietly after `Ok` and after an
  outcome not known when the room ends a moment later, and a later end said when it did not),
  `StatusRulesTest` (the own status's rules: Offline called "Invisible", the default of "Clear
  after" for a status pick and a text change, a preset with the device's UTC offset east and
  west, with minutes and under daylight saving, a custom time only in the future, when a text
  can be sent, the field's limit in UTF-16 units without splitting a pair, "Clears …" today and
  on another day, each outcome's sentence and the unknown answer, no text in a `toString`, the
  sheet over its account screen, the own avatar's address named by its notice), `OwnStatusTest`
  (the status sheet's model over a fake facade: only what the options offer, one write at a
  time and each sent once, each refusal's sentence with the typed text kept, the unknown answer
  keeping the choice and nothing sent again after a state change or a reopening, the options
  read again after an answer and on a state change, its line cleared by a later read, writes
  waiting for the connection with the text kept, the picker's today on the wall clock,
  `can_send` false, the cut text cleared but
  not edited, a text set closing the sheet with the expiry kept, "Keep this status", a preset's
  offset and a past time refused before any call, a call going on when the sheet closes and
  its failure said, a recent text, the own avatar dropped by its `AvatarChanged`, a burst of
  keystrokes taken whole and in order, "Invisible" in the own header only when chosen and
  shown offline, the chosen presence kept after the sheet closes),
  `AppSettingsTest` (the theme mode against a dark and a light system, each language's tag and
  none for "System", the device's clock followed and the others ignoring it; the model: a change
  shown at once and written once, in order, nothing written for a change to what is shown, a
  change before the core's start written once it has, a burst during a write writing the last),
  `AppSettingsCoreTest` (`AppCore` over a real `Rustket`: the settings read before the start, a
  change made before it in the core once it has and in the next process's first value, a change
  after it), `ProfileRulesTest` (the profile's rules: only touched and changed fields as edits,
  Save exactly without errors, with changes and nothing sending, each field error's and
  outcome's sentence, the rate limit's wait, when leaving asks, the inputs' limits in UTF-16
  units, no value in a `toString`, an avatar's copy of an earlier process swept at the start),
  `ProfileModelTest` (the profile screen's model over a fake facade: locked and cut fields take
  nothing, the check on every change, one write at a time across save and the avatar writes,
  each refusal's sentence with the edits kept, the unknown answer kept and nothing sent again,
  nothing sent by a reopened or restored model, a profile changed underneath, a picture over
  the limit refused before any call, the copy deleted after each answer, `avatar.change`,
  `NotSignedIn` and `NotConnected`, writes waiting for the connection with the edits kept, an
  unknown answer's line cleared by a later read, "Discard them?" and a failure after leaving
  posted, a burst of keystrokes taken whole and in order),
  `ProfileCoreTest` and `StatusCoreTest` (`AppCore`'s own wiring of the profile screen and the
  status sheet over a real `Rustket` with fake facade calls: the avatar's copies under
  `outgoing/avatar-*` and their sweep, the reads on a state change, the models closed with their
  screens and not by a late pass, a chosen time judged on the wall clock, writes following the
  account's connection), `CredentialRulesTest` (the password and e-mail sheet's rules: each factor's prompt,
  the proof sent, the policy's rules marked by the facade's check and absent while it is not
  known, the check's errors at their fields, Submit exactly as decided, each outcome, the
  snackbars, a locked section, no secret in a `toString`, each field's kind (only passwords secure,
  a code a plain field with a one-time-code hint), keyboard and bound, the proof's byte limit, the
  button's reason line, the sheet's source keeping nothing in a saved state, also through a
  composable of another file, and being a secure window), `CredentialModelTest` (its model over a fake facade and
  the real profile model: no code asked without a tap and one per tap, the check per change, one
  change per tap with the shown factor, one call at a time with the profile's writes, each
  outcome, another factor read again, the unknown answer sending nothing again, closing not
  stopping a change, a restored model empty, the new password sent as typed, a factor change
  emptying the proof, an earlier visit's read ignored, a failed re-read holding the change back,
  the bounds and their cut, a keystroke of the old prompt refused after a factor change, the
  screen's failed read said with "Retry", no secret in a state, a log line or a snackbar; a trip
  to the background emptying the secret fields of each kind and hiding them, keeping the sheet, a
  new address and a change under way, whose answer is said; `AppCore.appHidden` reaching it),
  `CredentialCoreTest` (`AppCore`'s wiring: the sheet only over its profile screen and closed with
  it while a change goes on and is said, with its account too, a late pass of the navigation not
  closing what the screen or the sheet opened since, a navigation change during a pass handled
  again, a screen opened and left before the navigation was looked at (`AppCore.navChanges` counts the
  changes: the state alone would equal the last one handled), a sign-out and an account switch closing it, nothing of it in the saved navigation or a
  new core), `DeleteAccountTest` (the own account's deletion: when its button takes a tap, each
  error's sentence, the last owner's lines, the login screen's line; its model over a fake facade:
  one call however often it is tapped, a wrong password or user name at the field, a last owner
  asked again with the same text and never by a second tap, an unknown answer not sent again, the
  background, a closed sheet's end as a notice, no secret in a state, a log line or a notice; the sheet's source: a
  secure window that saves nothing), `DeleteCoreTest` (`AppCore`'s wiring: the sheet only over its
  profile screen and closed with it, and after a deletion or an unknown outcome the login screen
  saying it once, a notice naming its workspace),
  `EncryptionRulesTest` (the banner per state, its "Later" and Retry, the state in
  words, each placeholder reason and row mark, the composer's line per block, the room's body,
  an unlock's outcomes, the copies' sensitive mark (the passphrase's, a decrypted row's), the
  short rows under a room's body, the warnings' texts, no
  passphrase in a `toString`, the screens' source saving nothing, being secure windows, offering
  nothing to autofill or to a selection), `EncryptionModelTest`
  (the sheet: empty, busy, a second tap, wrong, another failure, a stopped session, success, the
  value cleared on close, on a state change and in the background; the save screen: asked on
  open and on return, dropped on close and in the background, the confirmation and its 10 s hold,
  each failure, an answer for an earlier visit, closed when the state leaves; both, and "Later",
  through `Loading`; no passphrase in a log line), `LeaveGuardTest` (true, false, a failed or slow
  ask, the same of what was typed for a sign-out and a removal, one ask at a time, a cancelled ask's late answer, an answer for an account no longer on
  screen), `LeaveCoreTest` (what is being typed in the room and the thread told before the ask, the
  copies of an earlier process gone after a sign-out and a removal), `EncryptionCoreTest` (the removal's ask, the app's moves, a late pass of the
  navigation), `EncryptedWritingTest` (the composer's mark per `sending`, no attach on
  `ENCRYPTED`, a file that could no longer be encrypted and a refused command's sentence, each
  new refusal of a send and an edit with the text kept, a failed encrypted row, the draft never on
  disk, the composer's wiring, the field while the keys load and its line after a second, a text
  or a command tapped as encrypted that does not go out readable), `EncryptionTableTest` (the
  words, locks and actions against `mobile/rules/encryption.json`), `FileRouteTest` (how a file would go from every header, the
  warning and the send sheet's refusal line), `EncryptedFilesTest` (a received encrypted file's
  mark from `Attachment.encrypted` only, the file list's encrypted rows), `EncryptionQuestionTest`
  (the question per reason, its button's first 800 ms, the text kept, the yes with the reason shown,
  what waiting rows say, the empty field's words, the open lock, the order read out), `QuestionYesTest`
  (when the yes of a question counts, and that every dialog that asks has that button).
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
  not taken for a move to the background, the app's one card in Recents and its own task when
  another app starts it for a result (`MainActivityTest`), a browser login's return as the
  result of an Auth Tab (`SignInTabTest`: the test package stands in as the default browser,
  Android 10 and later, and the browser of before is put back), what "Save to phone" writes to
  (`SaveTargetTest`), quotes and cards taller than Compose lets a height be fixed and the place kept
  after "Show more" (`TallRowsTest`), the page of a message's text (`SelectTextScreenTest`: the longest text
  a row can carry, the selection's bar and copy, its keys and its saved state), the bar over unread messages
  in one line, with pictures (`UnreadBarScreenTest`), the encryption banner of each kind in one row, with
  pictures (`EncryptionBannerScreenTest`), the questions before a sign-out and a removal, with pictures,
  and no yes of theirs that counts at once (`LeaveDialogTest`), a room's notification settings 320 dp wide in five languages, with pictures
  (`RoomNotifyScreenTest`), the lists of discussions and of a team's rooms and the form of a new
  discussion the same way (`DiscussionsScreenTest`), the real picture process (`PictureServiceTest`: its pixels
  against a decode in the app, the viewer's and the send sheet's too, what it cannot reach, and that
  its crash, hang, memory or lie ends only itself; `ObedientPictureService` of the debug build does
  those on a word), a TLS handshake with a
  self-signed server on 127.0.0.1 run by the test (`assets/tls-test-server.p12`, which the
  platform verifier must reject: this proves the JNI path works offline; `TlsHandshakeLoopTest`
  repeats it many times and from several threads with the app's debug-level log sink), and
  `serverInfo` against a live server only when one is given, and with the dev server
  (`AppSettingsLiveTest`: alice signed in if she is not, the settings screen switched to Dark and
  to Russian, the activity made again in Russian and dark, the room list's top bar in Russian,
  everything put back). A fresh install starts with the terms pending, so the tests that need a
  resumed core or hand a link on first accept them as "I agree" would (`acceptTermsForTest`):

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
send to channel" (`AlsoSendBox`: read at the tap on "Send"; a choice made while that send is on its
way is for the next one), the message actions. A thread has one composer however it was
opened (keyed by its `tmid`), and its text, quotes and edit are kept in the activity's saved
state as the room's are. Back returns to where the thread was opened from (the room or the
list) as it was; the room's handle is not visible meanwhile.

The app has no read rule of its own for threads: the facade marks a thread read by itself. The
thread screen reports its rows as a room screen does (`set_visible`, `message_shown` for every
row laid out, the parent included, again when the snapshot's `viewing` is another one), and a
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
and comes back with its pill and search text after a process death.

## Finding and starting conversations

The room list's search finds more than the account's own rows. While the field has text, the
rows of `set_room_filter` stay as they are and two sections follow from `Account.find` (asked
after the same pause, `app/Find`: `FindSearch`, `SearchLines`, `FindRules`): "People" (those
whose direct room the list does not show; a row shows the avatar, the name, the user name and
the presence) and "Other rooms" (the account's hidden and archived rooms, marked so, and rooms
the user has not joined, marked "Not joined"). A person whose direct room the list shows (also
one made a moment ago, by its partner's user name) is not listed. The user's own visible rooms
that the core found but the list's filter did not show (the core matches more loosely, as the
desktop's switcher) come right after the list's rows, without a mark. Each person and room is
listed once, whatever the server repeats. A quiet line shows while the server is asked; a new
text drops the old rows at once and cancels its call, and an answer for an older text is never
shown; a partial answer (`complete` false, a failure, or `Cancelled`: the facade replaced the
call with another search's) shows the rows there are and "Could not ask the server" with Retry,
which takes a tap only after the facade's `retry_after_ms`: nothing is asked again by itself,
except once when the list comes back to the front with the search's text (a room opened from it
was left: `ScreenRules.listInFront`, `FindSearch.again`; its rows stay until the answer). As this
Retry goes, the keyboard's focus and a screen reader go to the field (`goesAtOnce`, `FieldPlace`,
`LocalBarField`), not to Back, where a second press would close the search; in the forms below too, for
the people and for the name (`goingButton`). A
text over 256 characters is not asked. The text is never logged.

A found row, a directory row (a tap; a long press on a person opens their card), a tapped
`#room` mention, the "Message" of a user's card (a tapped `@user` mention opens the person's card,
Room details; `MentionRules`: `@all`, `@here` and the user's own name open nothing, and no tap
opens a direct room with oneself) and a
`rocketchat://room` link or notification whose room the list lacks (by its id, or a channel's or
group's path by name, as the desktop: `RoomRequestRules.target`) open through
`Account.open_target` (`app/Targets`: `AppTarget`, `TargetSession`). The room screen then starts
from the target (`NavState.opening`, `Screen.Opening`): "Opening…" with the title of the row or
mention that was tapped (none for a link: its values are never shown), or the failure's sentence
with Back (`TargetText`: "This room does not exist or you cannot see it" for `UnknownRoom`, the
refusals' sentences, "There is no user with this name" for `Refused { Other }` of a user and
"Could not open the room" of a room, the usual errors), and Retry beside Back where a second try
may pass (`Network`, `Timeout`, `NotConnected`, and `RateLimited` once its wait is over). The
handle the facade returns names the room (`Room.rid`); the room's `RoomSession` takes it over
(`OpenedHandle`) instead of opening the room again, so the screen does not wait for the room
list and shows a room the list lacks (`RoomScreenRules.state` with `fromTarget`). A handle
nobody took (the screen left while it opened) is detached; leaving while the call runs cancels
it. Back from the room returns to the list, its search or the directory as they were; a room
opened from inside another room (a mention, a link) goes over it instead (Showing a message). A rotation
keeps the open; after a process death an open under way and a preview are not restored (the room
list shows), a room of the account is restored as before (`AppCore.savedNav`). A start without a saved
state shows the account last in use (its server id, kept in the preferences file `navigation`: `LastAccount`)
while it is not signed out, else the first that is not; with all signed out the last one, else the first
(`ScreenRules.startAccount`).

A preview (a room the user has not joined: the header's `send` is `NotJoined`) shows its
timeline where the server lets non-members read it, otherwise "Join this room to read its
messages" (or that only members can read it, without a join offer: `JoinRules.unreadable`). In
place of the composer a bar says "You are not a member of this room" with Join when
`header.join` is set, and a code field (a password field, kept only while the screen lives,
never logged or saved) when `code_required` (`JoinBar`, `JoinAction`): busy while `Room.join`
runs, a wrong code and other failures as a sentence in the bar. The composer appears on the same
screen once the header says the user is a member; the app changes nothing before. The message
menu lists what `message_actions` lists, as in any room.

The directory (`Screen.Directory`, `NavState.directory`; `app/Directory`: `DirectoryModel`,
`DirectoryRules`; `ui/Find`) is an entry of the workspace menu while
`abilities.directory_rooms` or `directory_people` is true. Its tabs are the ones the abilities
allow (Channels, People, then Teams) and stay at the top; under them one list scrolls: a search
field (asked after a pause, at most 256 characters), the sorts the kind offers in the desktop's
order and direction (the same sort again turns it round; the chips scroll sideways where they
do not fit), then the rows, so that a landscape screen shows rows. Pages of 25 are asked at the
page's `next_offset` when the list on screen reaches its end, once per reach
(`DirectoryRules.reached`: never on a layout from before the rows came). A new tab, sort or text
drops the pages loaded and shows its first page from the top; an answer for an older query is
ignored; a row a further page brings again (offset paging repeats one when the order shifts) is
dropped, the first kept. A row shows the avatar, the title, the topic (a person's user name) on
one line, the counts and "joined" (a room only; a person's mark is described as a user); a tap
opens it through `open_target`. A failure shows its sentence with Retry (after a
rate limit's wait). Tab, text, sort, pages and place survive a rotation and go when the screen is
left; the directory is not restored after a process death.

Starting a conversation (`app/NewRoom`: `NewRules`, `PeoplePicker`, `PickerLines`,
`NewRoomForm`, `FormRules`; `ui/NewRoom`). The room list has a "new" button (a floating button,
"Create new") while `abilities.create_direct`, `create_channel` or `create_private` is true; it
opens a sheet with the entries the abilities allow: "New direct message", "New channel", "New
private group". Each opens a screen over the room list (`NavState.create`, `Screen.New`, its
model in `AppCore.newScreen`, kept across a rotation). The people picker under both asks
`Account.find` with the text prefixed by `@` (the guide's people-only scope) after the search's
pause, through its own `FindSearch` (one spotlight per account: it and the room list's search
replace each other's waiting call, which ends `Cancelled`: the partial line with Retry). Its
rows are the answer's people and the direct messages the user already has (a `@` search lists
those as rooms of kind `Direct`; a direct room's `name` is the partner's user name), each user
name once, never the user's own, only for the text on screen; each is named by its display name
(a direct room's title) with the user name beside it. Its field takes 255 characters, so that
the `@` query stays one the facade takes. A tap chooses a person or takes them back; chips show
the chosen people, each with a remove button; a person is chosen once, and the picker takes at
most seven others for a direct message (the facade's default; a server that allows fewer answers
`InvalidArgument`, "Too many people for one direct message") and 100 members for a room. Start
opens one person through `open_target(User)` and several through `open_target(Users)`, as any
target ("Opening…" with the first name and "+N" for the others, then the room in the screen's
place); the screen gives way to the open in one change, so a second tap opens nothing more
(`ScreenRules.start`). The form of a channel or private group has the name, checked with
`check_room_name` after a pause (the answer under the field: free, `Invalid`, `Taken`; an answer
for an older text is ignored; a failed check says why, with Retry after a rate limit's wait),
the topic, the members, and "Read-only" and "Broadcast" with the desktop's help sentences
(broadcast turns read-only on and holds it; switched off it leaves read-only on, as the
desktop's dialog). A private group's form also has "Encrypted" where the account's
`Abilities.create_encrypted` offers it (`FormRules.encryptSwitch`; never on a channel's form,
nor before the abilities are known): preset to `create_encrypted_default` until the person
touches it, on and unchangeable with its own help line where `create_encrypted_forced`; the
group is created with `NewRoom.encrypted` as the switch shows it, false where no switch is shown
(the desktop's dialog has no such switch: the label is the room details' "Encrypted", the help
lines are the app's). The name takes 256 characters and the topic 1,000 (the facade's limits).
Create takes a tap only for a name checked `Ok` as it stands; it calls `create_room`, shows busy
(no shorter timeout of the app's: the facade may take ten seconds) until the screen gives way,
and opens the new room by its id once the facade answered, through `open_target(Room)` with the
name as the "Opening…" title, which does not wait for the list's row (nothing is shown as
created before; a failure to open it says why there). `NameTaken` and `NameInvalid` show under
the name, `NotAllowed` says the user may not create rooms; after `Network`, `Timeout`,
`RateLimited` or `Server` the form says that the room may have been created and to look for it
in the room list, and Create stays off until the name is changed and checked again (a room that
was made answers `Taken`). The form's fields (name, topic, members, switches) survive a rotation
and a process death (`SavedNav.form`, the activity's state, within the limits above); the busy
state does not, nor does the direct message's screen (the room list shows). A form restored
before its account is back gets its model once the account is there, and its name is checked
once the account is signed in again.

A discussion is started from its room (Discussions and a team's rooms, below). Not there yet:
making teams.

## Showing a message

A message is shown where it lives (`app/Show`: `ShowChain`, `ShowRules`, `LinkTaps`,
`LoadMoreRules`; `AppCore.showMessage`). The chain takes a room (the one on screen, one by id, or
a link's target), the message's id and what is known of its place (a search hit's thread and
time): it opens the room over the one on screen when it is another (through `open_target`; a room
already on the stack comes to the front instead), asks `Room.locate` when the place is not known,
then opens the thread over the room when the message is a reply (Back returns to the room) and
asks the thread's screen to show it, else the room's screen (a thread or the thread list over the
room gives way). While threads are switched off on the server (`RoomHeader.threads`) no thread
opens: the reply is looked for in the room (in its thread if that is on screen already), and where the room does not have
it the notice says that threads are off, not that it was not found. A step that fails ends the chain with its sentence and leaves the user on the
last screen that opened: the "Opening…" screen says why a room did not open, `MessageGone` from
`locate` says "The message was not found: it was deleted or you cannot see it". Leaving the room
ends the chain; a newer one replaces it. The app looks into no address: which link is a
message's link, where a message lives and whether it is shown are the facade's answers.

A room or thread screen asked to show a message (`RoomSession.show`) calls `Room.reveal` on its
handle; meanwhile a loading line runs at the top and the screen stays usable. Only on `Shown` the
list goes to the row, once (a rotation does not scroll again), and marks it with a tint that fades
after three seconds; TalkBack reads the row once
(`SpokenRules.shownRow`: never a hidden spoiler; a picture by its caption or name), without moving its focus. The row is put a
quarter of the list's height below its top, so that what precedes it is in view; for a taller row
the gap shrinks as far as the whole row needs, to none, and the row's start is always on screen,
also for a row taller than the list. The unread divider right above the row is part of that gap
(`RevealPlace.rowTop`: from the list's height, the row's and the divider's). `NotLoaded` ("Couldn't find the message in the history") and `Gone` ("The
message was deleted.") are a notice; `Cancelled`, `UnknownRoom` and `NotConnected` say nothing;
a reveal asked for while the account is suspended, or cut by that, waits for the resume and is asked
again, for 15 s in all (`Suspension`, `ShowRules.SUSPENDED_WAIT_MS`);
another error its sentence, with Retry (the same reveal again) for the network's, a time-out's and
the server's (`UserAction.Show`). A newer
request replaces a running one and the older one's late answer is ignored. The request lives with
the room's session: it survives a rotation, not a process death.

A tap on a link in a message, a thread or an attachment's text asks `Account.link_target` first
(`AppCore.tapLink`): a link to a message of the server runs the chain (a link to a message of the
room on screen opens no second room screen), any other link goes to the browser as before. A
second tap on the same link while its target, room and place are being answered starts nothing.
A tap on a quote asks `Room.quote_target` first, on the handle that shows the quoting row (the
room's or the thread's; `AppCore.showQuote`, `ShowChain.quote`): with an answer the quoted message
is shown as a tapped link's (its room opened over the one on screen, Back returns), without one
the chain runs in the room on screen with the quote's message id (`locate` finds its thread and
time; a message it does not find is told as "This message is in another conversation or was
deleted"). A `rocketchat://room` link that names a message (`LinkOutcome.OpenRoom.message_id`,
carried by `RoomRequest.messageId`) opens its room as before, then shows the message there through
the chain (`locate`, then the thread or the reveal); a room the list lacks is opened by
`open_target` first (`AppCore.openLinkTarget`). The app does not parse the link's path.

Rooms opened from inside one another form a stack (`NavState.below`, `ScreenRules`): a room
opened from a mention or a link goes over the room it was tapped in (with that room's thread or
thread list), and Back returns there as it was. The sessions of the rooms under it stay open and
hidden (`AppCore` keeps them: their place, a preview's handle), so that Back needs no second open;
what a room started stops when it goes under (a reveal, the jump to the first unread, a reply's
paging, a scroll not done: `RoomSession.hidden`), and its list starts again from its kept place
(the room screen is composed once per room, and a frame drawn with another room's view does not
replace that place: `RoomSession.listMemory`); each ends, and its handle is detached, when its
room leaves the stack. A sign-out that closes them all says so once. At most eight rooms, the
oldest dropped first; a room already on it comes to the front. A room opened from the list, its
search, the directory, "new", a `rocketchat://` link or a notice replaces what was over the list,
as before. A room's layer carries the screens over it (`RoomLayer.search`, `.panels`): its search
with its text, hits and place, its details and the lists, files or members over them; Back returns
to them as they were (the same models, kept while their room is on the stack). After a process
death the stack's rooms are restored by id (`SavedNav.below`, `layers`), never a
preview: a preview on screen gives way to the room under it (bringing its search and screens).
The saved state keeps kinds and ids only, and a search's text.

A row the facade marks `MessageRow.collapsed` (`IgnoredAuthor`: someone the user ignores in the
room; `BlockedAuthor`: the blocked partner of a direct room), in a room and in a thread, keeps its
author's avatar, name and time, as on the desktop, and shows one quiet line in place of all of the
message: "This message was ignored" or "Message from a blocked user" (`CollapseRules`,
`ui/MessageRow` `CollapsedLine`). Nothing else of it is drawn, read out by TalkBack, copied or
loaded: no text, picture or preview, no reactions, no thread bar or "in thread" line. A tap on the
line (48 dp, "Show message" to TalkBack) shows the message, as the desktop's click does; there is
no way back but a new timeline: the shown rows are kept with the list's memory of the timeline
(`ListMemory.shown`: a rotation and scrolling away keep them, leaving the room or a new timeline
forgets them). The long press on a collapsed row is its menu as on any row (that is where "Report"
is), without "Copy text" and "Select text…". Elsewhere (thread list previews, pinned, starred and mentions lists,
search, quotes, the room list's preview, notifications) the app draws what the facade gives and
adds nothing: those show such messages as before, as the desktop does.

The room's list asks for older messages when its top is reached, once per place
(`PagingTrigger`; the two oldest rows the server has). The facade may answer `load_older` `true` with nothing older shown (it stops a
long run of pages that show nothing): then, while older messages remain and no page loads, the
top of the list offers "Load older messages", which asks again on a tap (`RoomSession.stalled`,
`LoadMoreRules`). The app's own paging (the jump to the first unread, a thread opened at a reply,
a send that quotes a message not loaded) goes on after a `true` at once and ends by
`has_more_before`.
Such a send asks for no page for a message later than `loaded_from_ms`, from when on everything is
loaded: that message is gone (`QuoteRules`).

## Searching a room

The room's top bar has "Search messages" (`SearchMessagesAction`; also in a preview, not in a
thread). It opens the search of that room over its screen (`NavState.search`, `Screen.Search`;
`app/MessageSearch`: `MessageSearch`, `MessageSearchRules`; `ui/MessageSearch`): the field in the
top bar, focused with the keyboard up when the search opens empty (not when it comes back with a
text), with a clear button, and the room's name under it; Back closes the search; a notification,
a notice's "open" or a `rocketchat://` link for its room shows the room. The text is asked with `Room.search` on the room's handle after the desktop's pause for
its search panel (350 ms), or at once with the keyboard's search action; a blank text asks
nothing and shows the desktop's hint ("Type to search messages in this room"), and the field
takes at most 256 characters (the facade's limit), so a longer text is never sent. A new text
drops the hits shown and cancels the running call's coroutine; an answer is only shown under the
text it was asked for. Pages are asked at the page's `next_offset` when the list reaches its
end, once per reach, with a progress row (never by the count of hits: the server's page may lose
messages the facade leaves out); a hit a further page repeats is shown once; "No messages found"
for an empty answer with nothing more. A hit shows the author's avatar and name, its time (with
the date when it is not today), its one-line text on at most three lines, and its marks: the
files' count (the only content of a file alone), "(edited)", "Replied in a thread". A failure of
the first page is a sentence in the list's place, of a further page a row after the hits:
`Refused { Encrypted }` the desktop's "Encrypted content cannot be searched" (`MaybeEncrypted` and
`EncryptionUnknown` their own sentences), `Refused
{ NotAllowed }` "You cannot search the messages of this room", `InvalidArgument` "This search
could not be run. Check the pattern." (the text stays), these three without Retry (a changed text
asks again); `RateLimited` its sentence with Retry, which takes a tap only after
`retry_after_ms`; the other errors their sentence with Retry. Nothing is asked again by itself.

A tap on a hit shows its message through the chain of Showing a message with the hit's thread
and time (`AppCore.openSearchHit`, no `locate`): a hit of the room's own timeline shows the room
with the search behind it (`OpenSearch.front` false), a thread's reply opens its thread over the
search. Back from the room or the thread returns to the search with its text, hits and place as
they were (the same model; the room's search button also brings it back). The search's state
survives a rotation and goes when the search is closed or its room leaves the screen (another
room opened over it, the list). After a process death only the text is restored, with whether
the search was in front (`SavedNav.search`, `searchText`); its hits are asked again, once the
search is in front. The text and
the hits' texts are never logged (a failure logs its class only) and no hit reaches the saved
state.

Where the room's header says that words typed to search it stay on the phone
(`RoomEncryption.search`; `docs/mobile.md`, Words to search for), the search page, the thread
list's search field and the files' name field show why in their place (`SearchBlockRules`,
`SearchOff`, `SearchOffNote`). `AppCore.searchBlocks` brings the reason to the models (`Pager.block`,
`ThreadListSession.block`): a call that runs or waits is dropped with its rows, the thread list and
the files are loaded without the words, and the words are forgotten; while it is not known yet
whether the room is encrypted they wait, are left out of the saved state, and are asked once it is
known. Where the person may not write, no composer asks the question: the button under the sentence
(`SearchAgree`) says yes to it, as the question's own does. When the reason goes, the field is back.

## Searching all rooms

While the room list's search field holds a text the facade takes (`FindRules.askable`), a row
"Search messages" with the text (`SearchItem.Messages`) appears once the filtered list is computed
for the text (not while its waiting line shows), right after its rows (first when there is none) and
above every row the server sends later (the own rooms it found, the people and rooms), so that
nothing lands above it and the room a user opens out of habit keeps its place; a tap opens the search of every
room of the account over the room list (`NavState.searchAll`, `Screen.SearchAll`; `app/SearchAll`:
`SearchAll`, `SearchAllRules`, `SearchAllHolder`; `ui/SearchAll`) with that text in its field and
asked. The field is in the top bar, focused only when the screen opens empty, with a clear button;
Back leaves the screen, which ends the search.

`SearchAll` lives in `AppCore` (`searchAll`, made by `SearchAllHolder` for the destination), not
in the composable: the facade's handle (`Account.open_message_search`, imported as
`FfiMessageSearch` beside the app's own `MessageSearch` of a room) and the last snapshot survive a
rotation and a room opened from a hit over the screen; the handle is opened when the screen is
first shown and detached (then released, as a room's handle) when the destination leaves the
navigation. A failed open (a refusal or any other exception) says why, with Retry; a handle the
facade ended (`on_closed(Replaced)`, `UnknownRoom`) is opened anew when the screen is next shown
or the user asks (after `UnknownRoom` once per ask: a second one is a failure with "Search
again"). After `Replaced` the lines stay, said as an ended search (what it found, the rooms it left,
"Search again"); "Show all" asks nothing of them. A handle the facade ended is detached by a task of
its own, or by the model's end when that comes first. `on_closed(SignedOut)` leaves the screen. A change of the field calls `set_query` after 500 ms without a change, at once
on the keyboard's search action; a blank field clears the screen at once (and ends the running
search with an empty query, which asks the server nothing). The calls run one at a time, in order;
only a snapshot whose serial is the one the newest call answered is shown (the first one read with
`snapshot()` once the call answers, since the observer may have brought it before the serial was
known; that read never replaces a snapshot the observer brought meanwhile). The lines on screen
(`SearchAllLines`: the items, the text they were asked with, their serial, whether they are stale)
stay, dimmed, while a newer text waits for its call and then for as long as its snapshots have no
group and it has not ended (also offline, where a run can stay at zero rooms); the status, the
progress and the counters are the newer one's meanwhile. Its first group replaces them, its end
clears them. A stale line still opens its message, "More in this room" searches the room for the
lines' own text, and "Show all" / "Show less" do nothing. Under a refusal
the old lines are drawn whole again (nothing newer comes) and otherwise behave as dimmed ones. In
both cases the status adds "Below: the results of the previous search" (`listAlpha`, 75 %). The observer is called on the
facade's callback thread: it builds the list's lines from the snapshot (`SearchAllRules.items`,
once per accepted snapshot or expanded group, never per frame) and sets one `StateFlow` that
Compose collects on the main thread; a newer snapshot replaces it, nothing queues. An exception
in an observer call is caught and logged by its class only.

Nothing starts a search but the user's typing, the search action, "Search again", the one retry
after `NotConnected` (at once when the account reads online at the refusal, else when it is next
online; never more than one for one refusal: a refused retry waits for the user, "Not connected:
search again once the app is online.") and
the one ask of a text restored after a process death (`SavedNav.searchAll`, `searchAllText`)
when the screen is first shown. A rotation, Back from a room and a return from the background ask
nothing: a search the suspension stopped (`Stopped { NotConnected }`) keeps what it found and
offers "Search again".

Under the field a status line: a thin progress bar while the search runs (the share of rooms
asked once their number is known), "Searched N of M rooms" (the desktop's sentence; "Searching…"
before the rooms are known, with the account's connection while it is not online), "Waiting for
the server…" (`Waiting`); after `Done` or `Stopped` the found count (not when nothing was found:
"Nothing found" says it), the stop's reason
(`Rejected`: "This search could not be run. Check the pattern.", `TooLarge`, `TooMany`: "Too
many results: narrow the search.", `NotConnected`: interrupted, with "Search again"), then the
counters that are not zero: rooms that could not be searched, rooms a stop left unasked,
encrypted rooms and less active rooms that are not searched. The sentences on screen follow every
snapshot, as the bar does. The first line's semantics are only what is announced
(`SearchAllStatus.spoken`, `clearAndSetSemantics`): a polite live region whose numbers change at
most every five seconds while one search runs (`SearchAllRules.progressDue`), so TalkBack does not
read every room; a focus on the line reads that sentence too (up to five seconds old), and the bar
above it says the current share. `set_query`'s refusals:
`NotConnected` "Not connected: the search starts once the app is online.", `InvalidArgument` "The
search text is too long." (the field takes 256 characters), any other its sentence with "Search
again".

One lazy column holds the groups in the facade's order: a room's header (its avatar, kind mark
and name, a heading; a tap shows its newest hit), its five hits (the room search's row), "Show
all N" when its count is over five, which lists `room_hits(rid, serial)` of the snapshot on screen
in place ("Show less" folds it; an expanded room is asked again only when its count changes, or
after an empty answer), "More in this room" when the server's answer was cut (the room opened with
its own search and the same text), and after the last group "and N more rooms". The lines are
keyed by the room's id and the hit's id within it (a room or hit the facade repeated is drawn
once): a group that arrives above the first row on screen does not move it, as the lazy list keeps
its first visible line by key. The app overrides that in three cases only (`SearchAllPlaces`,
applied with `requestScrollToItem` before the next layout): a new text's lines show from their top;
a list at its very top (first line, no offset) stays at the top, so that a group arriving first
(a newer hit) is seen; "Show less" tapped below the group's header, with the header above the screen,
brings that header to the top (with the header on screen nothing moves). The place is kept as the
first visible line's key with its index and offset: a list made anew (a rotation, Back from a room
while the search ran on) starts at that line, at the index when the line is gone, at the top when
it was there. A hit's tap passes its room's name, so the "Opening…" screen of a room not in the list
has its title. A hit opens where
it lives (`AppCore.openAllHit`, the chain of Showing a message with its thread and time): the room
over the search, or its thread over the room; Back returns to the results as they were (the same
model, its place kept). The empty states: the hint with the `from:` and `in:` filters for a blank
field, "Nothing found" with the desktop's advice when the search ended without a hit.

When the user leaves a room whose group is on screen, the facade drops the group, but the found
count stays the run's (`hits_total`), so it can say more than the groups list.

The text is the only part of the screen in the saved state; neither it nor a hit reaches a log
line or a `toString`. Not there: the desktop's filter chips (the text takes the server's syntax),
a search of encrypted rooms.

## Room details

A tap on the room's title (avatar and name, one target "Room details") opens the room's details
over its screen (`NavState.panels`, `Screen.Panel`; `app/Panels`, `app/RoomDetails`;
`ui/RoomDetails`): the avatar and name large (not the room's own name: the facade keeps it for
matching links, not for display), the kind and the marks (read-only, archived, encrypted, broadcast) as chips, the member count, and the topic,
announcement and description under their headings, selectable, their addresses tappable through
`AppCore.tapLink`. A one-to-one DM shows its partner's card instead of the room's texts (`ui/People`).
The record is `Room.details()` on the room's handle, read when the screen opens and again for each
new `RoomHeader.details_digest` (`RoomDetailsModel`); a failed read says why, with Retry. The
details keep their place (the model's `position`): Back from an entry returns to them as they were.

Entries, as the desktop's: Video call (where the room's header has one; disabled with its reason
while the room takes none: Video calls), Members (not in a 1:1 DM), Pinned, Starred, Mentions (not in a direct
message, of two or more), Files, and Threads and Search where the top bar has them; a preview has
them too. Each opens over the details (a stack of kinds, `OpenPanels.kinds`); Back returns through
them. Opening the details from the title replaces what was left behind the room (a search's or a
list's hit shown), so that Back from a hit always returns to the screen it was opened from. Every
list over the details (the message lists, the files, the members) asks only once it is in front
(`PanelRules.frontKey`: one restored after a process death behind its room waits). Pinned, Starred and Mentions are one screen
(`MessageList`: `Room.message_list`, the kind in its title) that shares the search's rows and
paging (`Pager`, `ui/MessageSearch` `HitsList`): asked at once, paged by `next_offset` once per
reach, "Nothing here yet" (the desktop's per-kind sentences), Retry on a failure; a tap shows the
message as a search hit does, with the list behind the room and Back to it as it was. Files
(`RoomFiles`: `Room.files`): a name field (after the search's pause, at most 256 characters) and
type chips (All, Images, Videos, Audio, Texts, Other) that scroll sideways, both the first items of
the list, so that a large font or a landscape screen shows files, each replacing the
rows (the field is not in the saved state: after a process death it is empty, as the list). A row
has a thumbnail for a picture of at most 512 KiB (`FilesRules.MAX_THUMBNAIL_BYTES`: the facade
gives no smaller preview of a listed file, so the list loads the picture's own file, and a page of
large photos would cost tens of megabytes), else an icon by shape, its name, size, date and
uploader. A tap does what the same file's card does in the timeline (`FilesRules.tap`: the viewer,
the video's screen, open); a sound plays in the timeline's own player (its card: play, pause, the
position) on a sheet over the files, which stops it when it closes; leaving the files stops it too
(`MediaPlace.files`). While a file is downloaded a ring stands in its icon's place; why a download
failed stands under its row. A long press offers Save and Share; a row with an empty `url` is disabled:
an encrypted one not readable here (`FileRow.encrypted`, no name) is titled with the desktop's
"Encrypted file", any other (an encrypted one with its name included) says "This file cannot be
opened here". A readable encrypted row shows
its decrypted name with a quiet lock described "Encrypted file" (`FilesRules.encryptedMark`).

Actions, shown only as `RoomDetails.actions` (and, for encryption, `RoomHeader.encryption`) offers
them: "Favorites" as a switch row (on or off
as the record says, read out with its state, and as busy while it runs), Hide and Leave (in the
error colour), these two after a confirmation with the room's name in the desktop's sentences.
Each runs once per tap, and one at a time per room whichever screen started it
(`RoomActionGate`: busy while it runs; a second tap does nothing), and nothing is shown as done
before the facade answers: a favourite's switch follows the record read again, a hide or a leave
closes the room's screens and shows the list (or the room under it on the stack; one's own leave
is not said as "no longer available", in either order of the room's end and the answer, also from
the room list's sheet beside the open room, and a later removal is). An action runs in the app's scope: it ends and does what follows (the screens
closed, its sentence) also when the user left the screen meanwhile, but not once its account was
signed out. A refusal is said in a notice (the last owner, not allowed); a network, time-out,
server or rate-limit failure says the action may have happened and to look at the list. A long
press on a room-list row opens a sheet with the same actions but the encryption ones: it opens a handle of its own for
that room (`Account.open_room`, `SheetHandle`: asked again by Retry when it could not be opened)
and reads its `details()`, since a row cannot say whether leaving is allowed (the last owner, a
DM, an omnichannel room); the handle is detached when the sheet closes (once an action on it has
ended). The sheet covers the notices: an action's failure is a line in the sheet, above its
actions, while it is open, and a notice once it was closed. The texts, names and addresses
are never logged or saved. The room's administration (Edit, Archive or Unarchive, Delete) is on
the details only, not in the sheet: Room settings below.

The room's end-to-end encryption, on the details screen only (not in the room list's sheet), by
the timeline header's `RoomHeader.encryption` (`DetailsRules.encryptionActions`; none before the
header): "Enable encryption" or "Disable encryption" where `can_toggle` (by `encrypted`), and
"Reset encryption keys" where `can_reset_key`. Each first asks with the desktop's dialog: title,
body, and a button named for the action; Disable and the reset are in the error colour. The
Disable question also offers the reset where `can_reset_key` (the desktop's hint, its button
turning the question into the reset's). They run through `RoomActionGate` as the actions above
(the row busy from the tap to the answer; a second tap does nothing). The answer says the
desktop's sentence and the details are read again. A refusal says its line: `ENCRYPTION_NOT_WAITING`
on the reset is "not ready on this device", `ENCRYPTION_ROOM_NO_KEY` "no key yet", `NOT_ALLOWED`
"not allowed". A question restored after a process death shows only while its action is still
offered.

The members (`app/People` `Members`, a `Pager` of `Room.members`; `ui/People` `MembersScreen`), over
the details, one list that scrolls whole: a search field (after the search's pause, at most 256
characters), an "Online only" chip, "Add users" and "Invite link" where offered while the field is
empty, then the members; the field and the chip each replace the rows (a newer query cancels the call under way; an answer is only shown
under the text and filter it was asked for), the total in the title ("Members (128)", the server's
count of the members that match), and rows with the avatar and its presence mark, the name,
`@username` and the room's roles as small chips; paged by `next_offset` once per reach;
`NotAllowed` says "You cannot see the members of this room". The list is asked only while it is
in front (`PanelRules.frontKey`: one restored behind a search waits); its own line shows the
loading (a pull shows no second indicator). It is a snapshot of the
moment: presence and roles are what the facade answered when it was asked, nothing is polled; a
pull on the list asks it again (as does opening it anew).

A user's card (`UserCardModel`, `CardRules`; `ui/People` `UserCardHost`): `Account.user_card`,
asked by id from a member's row, a message's author (a tap on the avatar or the name, in the room
and in a thread, a 48 dp target; the long press stays the message's menu) and a person's row of
the directory or of the room list's search (a long press; a tap still opens the direct message), by user name from a tapped `@user` mention and
a direct room's partner, with the room's id when opened from a room (for the user's roles there).
It shows as a bottom sheet over the screen it was opened from, without a half state (the first
Back closes it, also after a drag up to the member's actions), and any change of the navigation closes it, its call cancelled; it is
not kept across a process death. A one-to-one DM's details show the partner's card in place of
the room's texts (`AppCore.partnerCard`, kept while the details are on the navigation). The card:
progress, then the avatar with presence, the name, `@username`, the presence with the status text,
the roles as chips (the room's first: owner, moderator, leader, then the server's: admin, bot, a
custom role by its id), "Local time 14:05" from `utc_offset_min`, computed by the app
(`CardRules.localTime`, the device's 12 or 24 hours) and moved on each minute while it is shown,
and the bio. "Message" where `can_message` and not one's own card (`CardAction`): the user's
direct room (`direct_rid`, also a hidden one) or a new one by user name through `open_target`,
opened over what is on screen, so that Back returns to the members or the details as they were (the
direct room on screen itself shows in front of its details). A failure says why with Retry
(after a rate limit's wait); `UnknownUser` says "This user does not exist or is deactivated"
without Retry. A card is a snapshot too: reopen it for the current presence. No name, bio, status
text or search text is logged or saved.

"Report user" where the card's `can_report` says (any card but one's own, with or without a room)
closes the card's sheet (the card on a direct message's details stays) and opens the report sheet
(Reports and blocks below).

## Room notifications

"Notifications" is the last of the details' entries where `RoomDetails.notifications` says so (not
in a preview), with what is set now in a word (`NotifyRules.word`: "Off", "All messages",
"Mentions", "Nothing", of the default what it means now where that is known). It opens a page
(`PanelKind.NOTIFICATIONS`; `app/RoomNotify`, `ui/RoomNotify`) with the switch "Notifications in
this room", the choice "On phones" (Default, with what it means now, All messages, Mentions,
Nothing) and the desktop's "Mute @all and @here mentions", "Show unread counter" and "Show mention
badges". The settings for computers and e-mail are the desktop's; a save here never names them. A
value of the server that this version does not know has no choice marked.

The page has no model of its own: it shows the details' (`RoomDetailsModel.notify`,
`DetailsState.notifications`), so a change made elsewhere arrives with the next
`details_digest`. There is no Save: each tap is a change of one field, shown at once and sent by
itself. The changes of a room go through one `NotifyGate`, whichever screen made them: one at a
time, in the order made, without the fields a later one sets again; each on a handle opened for it
alone, in the app's scope, so that none is lost when the page, the sheet or the room is closed. Once
saved, the details read after it take its place; one that failed is taken back and said in a notice
("Not connected to the server: nothing was changed.", a refusal's sentence, or that it is not known
whether it was saved). Without a connection the page shows what is known, disabled, with the reason
above.

The room list's sheet (Room details, above) has the switch as "Mute" or "Unmute", after the
favourite; the row's muted mark follows the facade's list. A failure is the sheet's own line, as an
action's. A notification of the room that is shown already stays until the room is read.

## Discussions and a team's rooms

The details have "Discussions" where `RoomDetails.discussions` says so and, of a team's main room,
"Team channels" (`team_channels`); a discussion's own details name its parent room above the
entries, and a tap leads there. Both lists (`PanelKind.DISCUSSIONS`, `CHANNELS`;
`app/Discussions`, `ui/Discussions`) are a `Pager` as the room's files: the search field, 25 rows a
page, a pull to ask again, a failure with "Retry". A discussion's row says how many messages it has
and when the last came, a team's room whether it is private and its members, both "not joined"
where the user is not in it. A tap opens the room over the list as a link does
(`AppCore.openFrom`): one the user is not in as the preview they may join. The same tap is under
the message that announces a discussion (`DiscussionStubLine`) and brings back a room that is
already under the one on screen.

"Start a discussion" stands at the top of the list where `start_discussion` allows it and in a
message's menu (`MessageAction.StartDiscussion`). The form (`PanelKind.START_DISCUSSION`,
`DiscussionForm`) is a panel over the list, or alone over the room for a message, whose id is
`OpenPanels.about`, part of the panel's key: Back returns to where it was opened. The name comes
from `discussion_draft`; people are added with the picker; the first message's field gives way to
the reason where none may be sent (an encrypted parent: its discussion is encrypted too, and the
form says that its name is not). "Create" takes one tap, runs in the app's scope and, once the
facade answered, closes the form and opens the discussion over what was under it; a form left
meanwhile opens nothing, and its failure is a notice. After an answer that did not arrive the
sentence says that the discussion may be there and that the same name finds it from this form
(docs/mobile.md, `create_discussion`; from then on the form's calls say that they ask again); the
notice of a form left says to look in the room list first. Of a discussion that was there
already, or whose first message the server refused, the words it does not have come into its
composer, behind what is typed there (`Composer.add`), and a notice names who was not added. For a
form left a notice says where the words are, and the core keeps them as the room's draft at once. The
fields survive a rotation and a process death, after which the form waits until its account is
loaded and is then filled in by itself (`SavedNav.discussion`; no
first message where none may be sent).

What a person wrote there is not lost (the settings form's edits neither): Back, the arrow and a
tap in the list beside the form ask "Unsaved changes" (`FormModel.holdLeave`). What cannot ask
(a notification, a link, a share) leaves a form with words behind its
room when that room is the one asked for, so that Back leads to it, and what becomes of a call that
runs is then said by a notice; otherwise the core keeps
its fields under its `PanelKey` (`KeptForms`: in memory, at most ten, gone with the sign-out,
with "Discard" and once the discussion is there), and the next form with that key starts with
them. The saved state has the fields of the form over the room on screen and those of forms
over the rooms under it, the last of these always, the others while they fit together
(`KeptForms.fitting`); they come back only to the person who wrote them, as the drafts do
(`SavedNav.user`, for the form of a new room `SavedNav.formUser`), and go when somebody else
signs in.

Not there yet: adding a room to a team or taking one out.

## Managing a room's people

What a room's owner or moderator does with its members, by the facade's word only
(`UserCard.member` on a card, `RoomDetails.actions.invite` and `invite_link`; `app/Admin`,
`ui/Admin`). Every write is the user's own tap, sent once and never repeated by the app; it runs
on the room's handle as it is at the tap (`AppCore.liveHandle`) in the app's scope, so closing
its screen does not stop it, and a result that comes after its screen is gone is said by the
room's screen (`AppCore.postFor`: a failure or an outcome not known; a success of "Add users" as
a count). Said on another screen than the room's (the room list, another room, another account),
such a notice begins with the room's name as the app shows it ("general: …"; without it when the
app holds no name for the room).

A member's card opened from a room (the members, a message's author; not from the directory or
the room list's search, which have no room) lists what `member` offers in the desktop's order
(`MemberRules.offered`): the three roles ("Set as owner" / "Remove as owner", moderator, leader),
"Mute" or "Unmute" (both for `Either`), "Remove from room" ("from team" in a team's main room, in
the error colour), "Ignore" or "Unignore", then "Block" (in the error colour) or "Unblock" where
`UserCard.block` offers it (the partner of the one-to-one direct room the card was opened from,
once the room's record lists its members; a block the card would not offer is refused `NotAllowed`;
`Room.member_action` with `Block`/`Unblock` on that room's handle; a direct message's details show
the partner's card with this row only). On any other card, also one of the directory or a
search, which has no other action, `UserCard.blocking`
decides and `Account.block_person` carries it out: it also ignores the person in that room, and
makes the direct message when there is none (docs/mobile.md, Blocking a person from a card opened
in any room). Muting and removing ask first, naming the person and the
room; blocking asks with the desktop's question naming the person, unblocking does not (as the
desktop); the question's text scrolls (`DialogText`). One action at a time on a card: its row shows a busy mark (read out as busy), the others are
read out as disabled, and no row takes a tap until the card has been read again after it (a second tap
in between would send the action twice). When the call returns the card is read again and shows
the change; the outcome is a line inside the sheet (a notice would be drawn under it), right above
the member's actions and brought into view (in landscape or at a large font the card scrolls): the
desktop's "done" sentence (after "Remove from room" the actions go: the facade's `member` does not
look at membership), a refusal's (`NotInRoom` and `UnknownRoom`: the actions go, the card stays;
`LastOwner`: "Name another owner first"),
"Not connected to the server: nothing was changed.", "This may have been done. Check the
member's state." where the facade says that it may have happened (`WriteRules.mayHaveHappened`),
or the error's own sentence (a rate limit with its wait). A block from a room that found no
connection says only "Not connected to the server.": a direct message made for it may stay.

"Add users" over the members (`PanelKind.ADD_PEOPLE`, `AddPeopleModel`): the people picker of a
new room (`PeoplePicker`: the find screen's pause and stale-answer rules, at most 50 people as
chips; people already in the room are not hidden, the server answers for them as added) and Add,
sent once; "Adding… It goes on even if you leave this screen." while it runs (Back leaves without
a question). The outcome (`InviteReport`) comes into view: one sentence (`InviteRules.summary`),
then who was added; each name not added with its refusal's
sentence; when the call stopped, why, the name that "may have been added" and the names not tried
with "Try again" (exactly those, once, enabled only after a rate limit's wait, counted down).
During that wait Add is disabled too, and an outcome that comes while names not tried are shown
keeps those it did not send under "Not added yet": a name the user chose is always sent, a chip,
or shown as not added yet. A notice of a call left before its end counts a name whose outcome is
not known as one that may have been added. The
members list is asked again after an outcome that added or may have added someone. Restored idle
after a process death, the picker empty.

"Invite link" (`InviteLinkModel`, a sheet like the card): `Room.invite_link` on a tap, then the
link with its expiry and the uses left, Copy (the clip marked sensitive, so the system's preview
does not show it) and Share (the system's share sheet, plain text). The link is a secret that lets
anyone join: it lives only in the sheet's model (`ShownLink`, whose `toString` omits it), never in
a saved state, a log line or an exception text; any change of the navigation closes the sheet and
drops it, and after a process death the sheet is not there. The link is not selectable (it leaves
the sheet only through Copy and Share), and the sheet is a secure window
(`SecureFlagPolicy.SecureOn`): it cannot be captured by a screenshot or a screen recording, and the
system's Recents thumbnail does not keep the link. A second tap on "Invite link" while the sheet is
open or asking does nothing.

## Reports and blocks

What a person does about others' content and about other people (docs/mobile.md, "Reports and
blocks"; `app/Moderation`, `ui/ReportSheet`). The report sheet (`ReportModel`, one per account
on `AccountEntry`, in memory only) is opened only by the message menu's "Report" and "Report user"
and by the card's "Report user" (`AppCore.openReport`, `reportFromCard`), over the screen on
display; a change of the navigation closes it, and so do the account's sign-out and its removal (the
text goes with it). It shows the desktop's title and explanation
("Report message" and "Tell the moderators what is wrong with this message."; "Report bob" (the account's user name, from the menu and the card alike; "Report user" without one) and
"Tell the workspace's moderators what this user did. …"), a field of several lines, "Report" and
Cancel. The field never holds more than the facade's bound (`report_max_chars`, 2000 characters
counted as code points, as the facade counts: an emoji is one; a paste is cut where it was put
in) and says "Characters left: N" from 100 left. "Report" takes a tap when the text, trimmed as
Rust trims it (`ReportRules.trimmed`), is not empty. The call (`Room.report_message`,
`Room.report_author` on the handle of the timeline the row was shown in, `Account.report_user`)
is sent once per tap in the app's scope; meanwhile the sheet says "Sending the report…", takes no
tap and does not close (a drag and Back are refused; a change of the navigation still closes it,
the report goes on). Over a typed text a drag and a tap outside do nothing
(`ReportRules.closesByGesture`): "Cancel" and Back close the sheet, and the text goes. The dismiss
action of the sheet's handle does nothing then either: Material gives it the same callback as the tap
outside. A refusal that comes while Material already moves the sheet can leave it off the screen but
open: `keepShown` shows it again, in every sheet that may refuse to close (`SheetStays` in `ui/Sheets.kt`),
once no finger holds it. Sent: the sheet closes and a notice says the desktop's "Report sent" (a
message) or "Report sent to the moderators" (a user). A refusal (`NotAllowed`, `MessageGone`,
`UnknownUser`, `NotSignedIn`, the cleartext rule, a room no longer open, a rate limit) keeps the
sheet and the text and says the desktop's "Couldn't send the report" or "Couldn't report the
user" with the reason; `NotConnected` says that nothing was sent and the text is kept; a report of
the same target still being sent (after a sheet closed under it) says so. Where the facade says
that it may have happened (`WriteRules.mayHaveHappened`): "No answer came: the report may have been sent. Sending it again may report
it twice.", the sheet kept with "Report" enabled: the person decides. A sheet closed while its
report runs says how it ended by a notice (`ReportRules.notice`), which never says the text is
kept: not connected is "the report was not sent". Every line is announced (a polite live region).

The description is what a person writes about another person: it lives only in the model's state
while the sheet is open (a rotation keeps it there) and in the call while it runs; it goes when
the sheet closes, and it is never logged, never in a notice or an error text, never in the
activity's saved state or on disk (`ReportsTest` guards the sources). Who is reported (a name, an
id) is not written out either.

Blocking is a row of the card (Managing a room's people): "Block" asks with the desktop's question
("Block Bob? Neither of you can send messages in this direct message, and their messages are
hidden from you."), "Unblock" does not; the outcome is the card's line ("Bob is blocked", "Bob is
unblocked", or a refusal's), and the card read again offers the other one. The room's composer
says the blocked line it already has (`RoomHeader.send` `YouBlocked`), and the partner's messages
are collapsed (Showing a message).

From another room (`MemberRules.blockQuestion`, `blockOutcome`) the question says what it does
there: you can no longer write to each other directly, and their messages in this room are
collapsed (the latter only where the block ignores them too). So does the line after it: "Bob is
blocked, and their messages in this room are collapsed.", that they could not be collapsed (Bob
left the room), or that they are collapsed and the blocking did not finish, with the reason; when no
answer came, that the card shows whether Bob is blocked. The card read again then offers "Block" for
the rest, or, where it shows the change after all, says that it is done. With the card closed the
room's screen says a failure, an unknown end and that the messages could not be collapsed.
"Unblock" leaves the ignoring to "Stop ignoring".

## Video calls

What a call is, its states and its errors are the facade's (`docs/mobile.md`, "Video calls"); the
app adds no rule of its own to them. `app/Calls` (`CallRules`, `CallsModel`), `ui/Calls`.

**The card.** A call's row is a system row, "... started a video conference", with the card under it
(`MessageRow.call`, `CallRules.card`): ongoing with "3 joined" and Join, calling, ended (missed,
with "Call again" or "Call back"), not available, loading (without a connection only "Video call").
The number counts those who joined among the call's newest 1,000 members and is left out at zero;
the faces are the first people of it. The head (title, second line) has the same height in every
state, so a card that loads or changes moves nothing above it; a button adds a footer, where the
faces give way before the button's text is cut. A thread draws the card too; a search's or a list's
row does not. The card is loaded by `message_shown`, as any row on screen reports itself.

**Join** asks for the address with the microphone on and the camera off; a call started here is
joined with the switches of its sheet. Once per call at a time (`CallsModel.joining`), two different
calls side by side. A second tap while the address is asked for sends nothing but counts as the
newest tap (Opening, below); a start's tap newer than the Join on its call's card counts for that
Join too. Once the address was handed over the button stays busy for three seconds, until the
browser covers the app, and a tap does nothing, unless another call was tapped since: then the
address is asked for again. An address that was dropped for a newer tap frees the button at once. A
failure is a notice.

**Starting a call.** "Video call" is the first action of the room's top bar where the header offers
it (`RoomHeader.video_call`) and the bar has the room (`LayoutRules.callInBar`: the name keeps 96
dp, more at a larger font; the pane's width counts, not the window's), and, wherever the header has
an offer, the first entry of the room's details, also while the room takes no call, disabled with
the reason. Both, and a card's "Call again" and "Call back", open a sheet: what will happen,
"Microphone" and "Camera" where the provider takes them, "Start call"; nothing is started before
that button. The switches are kept for the next sheet in memory only. The start is sent once, and
never again by itself: when it is not known whether the call was started, the sheet says so. After a
start that failed "Start call" takes a tap again only a second later (`ConfirmGate`; each touch on the
buttons' row meanwhile starts the wait again), so that quick taps do not start a call each before
that line can be read; after "Retry", whose place it takes, it waits too.
Started: the call is joined with the sheet's switches, and the sheet stays, busy, until that has
ended. It cannot be dismissed before the start was answered; while it says "Opening the call…" it
can (Back, a drag, a tap outside; `CallRules.canLeave`), and "Cancel" stays disabled, since it would
not cancel the call. A sheet that the navigation closed before the start's answer (a notification's
tap) lets the start end, joins nothing and says that the call was started (not when Join was tapped
on its card meanwhile), and its tap stops counting at once (Opening, below); closed or dismissed
later, the join goes on and opens. Opened again for that room meanwhile, the sheet shows the running
start and its end.

**Opening.** The address may let whoever has it into the call as the user. It lives in memory
(`CallOpen`, at most one, `AppCore.callOpen`), never in a log line, a notice, a `toString` or saved
state, and waits for the activity to be resumed: a start from the background would be blocked in
silence. The activity takes it once (`AppCore.takeCall`); a sign-out drops it. The call tapped last
opens, where a tap counts until it ended without its call being opened (`CallTaps`): when the newest
tap fails, the newest join still running opens; one that was answered and dropped before does not
come back. An address opens only within 60 seconds of its own tap (`CallTap`; two minutes for one
started here), so that a call never begins when the person returns much later; one that is too old
is dropped with a sentence, one that lost to a newer tap without. It is opened as a web address
(`ACTION_VIEW`, `BROWSABLE`, only `http` and `https`): the browser, or the call's own app where it
is installed. Not a Custom Tab, unlike links: the tab would lie in the app's task, `MainActivity` is
`singleTask`, and a tap on one of the app's notifications would end the call; hence also
`FLAG_ACTIVITY_NEW_TASK`. A call on the server's own page may ask for a sign-in in the browser; the
sheet says so, and a system toast once per run (a notice of the app would be under the browser).

Not there: ringing, a notification with "Answer" or "Decline", "Join" on a call's push
notification (its tap opens the room, where the card is), a call inside the app. The app therefore asks for neither the camera
nor the microphone (`CallsTest` guards the manifest).

## Room settings

"Edit" on the details where `RoomDetails.actions.edit` (`PanelKind.EDIT`; `app/Settings`
`RoomSettingsForm`, `SettingsRules`; `ui/Settings`) opens the room's settings form, the desktop's
settings panel: the name, the topic, the announcement and the description as text fields, then
"Private", "Read-only", "Allow reactions when read-only" (only while read-only is on) and "Hide
system messages" as switches, each with the desktop's label. It is filled from `Room.settings()`
(no request; a progress, then the form, or the failure with Retry). A locked field
(`SettingLocks`) is shown with a lock mark, disabled and read out as not editable; the record does
not say why, so no reason is shown. A text goes into its field exactly as the record gives it and
goes out exactly as the user left it: the fields are multi-line (no single-line field for a text
that may hold line breaks), nothing on the way trims, collapses or changes a line ending
(`SettingsRules.changes`; a description with tabs, indentation, blank lines and a trailing space is
sent as typed). The facade's limits are 300 characters for the name and 2,000 for a text, counted
in code points: an edit that would pass a limit takes only what fits of what it put in, where it
was typed or pasted, never inside a surrogate pair, and the rest of the text is never cut
(`TextLimits.fit`; the new-room form does the same). The field itself holds that text, so it never
shows more than Save sends.

Save is enabled only while something differs from the record, and sends only the fields that
differ (`SettingsRules.edits`, compared exactly), once per tap. A change of the room's type asks
first ("Make this room private?" / "public?", with what it means, the button named for it). The
save runs on the room's handle in the app's scope; meanwhile the form is busy ("Saving…") and Back
keeps it. Afterwards the record is read again and the form rebuilt from it by one rule
(`SettingsRules.rebuild`): `Ok` takes the record, the form closes and "Room settings saved" is a
notice on the details; after a refusal, `NotConnected` or an outcome not known each field the user
had changed keeps the user's value and the others show what the room holds now (a refused save of
several fields may have saved some), and "differs" is computed against the new record. A refusal of
the name (`NameTaken`, `NameInvalid`, the facade's `InvalidArgument` for a name) is said under the
name field and above Save (`SettingsRules.aboveSave`), other sentences above Save: a refusal's, "Not connected to the server: nothing was
changed.", or "The changes may have been saved…" after a rate limit, the network, a time-out, the
server's or an internal error; never a retry by the app. A refusal after which the record read
again shows that a field the user had changed no longer differs (the server saved the fields
before the one it refused) adds "Some of your changes were saved." (`SettingsRules.partlySaved`).
A form left while it saves (a link, a notification) does not stop the save; its outcome is then a
notice, and after `Ok` the form leaves the navigation wherever it is (under another of the room's
screens or under another room).

Back with unsaved edits asks "Discard changes?" (Discard, Keep editing), also on a restored form
whose record has not come back yet. A rotation keeps the form
(its model lives in `AppCore`); after a process death the form comes back with the user's edits
(`SavedNav.settings`: only the fields that differ, the form's own field texts, nothing else of the
room's) over the record read again; a save in flight when the process died is not made again, the
form comes back idle. No text of the room is logged or written out by a `toString`.

Archive or Unarchive (by `actions.archive`) and Delete room (when `actions.delete`) are rows of the
details beside Favorites, Hide and Leave (not in the room list's sheet), each after a confirmation
naming the room and saying what happens: archiving stops everyone writing and takes the room out
of the room lists, unarchiving lets the members write again, deleting removes the room and all its
messages for everyone and cannot be undone (its button is "Delete", in the error colour). Each is
an action of the room's gate (busy mark, one at a time, once per tap) with the outcomes of the other
actions: "Room archived", "Room unarchived", "Room deleted"; a refusal's sentence; "Not connected to
the server: nothing was changed."; after a rate limit, the network, a time-out, the server's or an
internal error, or an exception that is not the facade's, that it may have happened. The details are read again after an archiving. A delete
marks the room as the user's own ending (`AppCore.roomAction`, the mark that Leave and a slash
command's `/leave` use): after `Ok` the facade has ended the room's handles (`Gone`) and its screens
close quietly, as after a leave; after an outcome not known the room may end a moment later, and an
end within `RoomSession.COMMAND_END_MS` is taken as the delete's own as well; a room that did not
end stays, and a later end is said as ever.

## The picture process

Pictures of messages, avatars and custom emoji are files members made. `PictureLoader` downloads them in
the app, `Downloads` the one opened full screen; those of the send sheet are the app's copies of picked
files. The system's decoders see them in a process of their own (`decoder/PictureService`, `:pictures`,
`android:isolatedProcess`), which has no permission, no network and no file of the app. `PictureDecoder`
hands bytes held in memory over through a pipe, and a file on the disk (the viewer's, the send sheet's)
opened for reading, which the process reads itself (`PictureSource`); it gets the finished pixels back
through another pipe; a reply holds a few numbers, each checked (`Wire`) before a bitmap is made for
them, which is the app's own. `RustketApp.onCreate` returns at once there: no core, no native library,
no push.

- Started when the download of a message's picture begins, let go 60 s after the last picture (20 s
  on a phone the system calls low on memory) and always when the app's screens are hidden: what runs
  then has 2 s, and so has the viewer's picture once the viewer has left it (others that ran beside it run
  again). Letting go ends the process, also in the middle of a decode, and blames nobody.
- Three pictures at once, one large one among them (`DecoderPolicy`); on Android 8.0 and 8.1 one. The
  viewer's goes before the others that wait.
- The finished pixels are in sRGB, the viewer's of a Display P3 photo (a phone's) in Display P3 (`Wire.CONFIG_P3`,
  a protocol error for any other picture). An HDR photo's gain map is taken off after the decode: nothing
  is shown brighter for it, and Android 14 draws a bitmap that has one from the wrong place.
- Limits: 5 s for the bytes, 5 s for the size, 3 to 10 s for the pixels, the viewer's up to 30 s
  (`Wire.decodeMs`). Its memory is watched in the process itself: what it held at its start and, for
  each open picture, what the header check allows one decode, the file (one on the disk with at most 64
  MiB), the finished picture at eight bytes a pixel and 64 MiB. Over that it leaves a mark in a pipe and
  ends itself.
- A picture it ended over runs once more, alone, after everything else that waits; the second time
  it is a file card, an avatar its letter, until the app's process ends. When nothing says why it
  ended (the system short of memory, or a crash the system has no record of), nobody is blamed: the
  picture runs again 5 s later, and after a second such end it is a place to tap for ten minutes
  (`PictureFailure.RESTING`; an avatar its letter). A tap runs it once more. What is known of a file
  is kept by the hash of all its bytes, the last 256 files, in memory.
- Another file may have harmed the process before. So a picture that runs again gets a new process, and
  one is given up (the file card, the place to tap) only over the end of a process that had no other file.
  Android 8.0 and 8.1 are the exception: there the first end that nothing explains makes a picture a
  place to tap whatever the process had before, until it is tapped; an avatar keeps its letter until the
  app is started anew or the same file is shown elsewhere.
- Android 10 and older do not say why the process ended, so there a picture the decoder dies on stays a
  place to tap instead of a file card. Android 8.0 and 8.1 show the window "Rustket has stopped" for
  every crash (later versions only for one that repeats), which the system learns from the program that a
  crashing process starts: there the process may gain no privileges (`PR_SET_NO_NEW_PRIVS`), starts none
  and ends without the window.
- After four such ends within a minute pictures are decoded one by one for five minutes, after ten
  none for 30 s. While no process is to be had (also when it does not start: tried again after
  1, 5 and 30 s, on return to the app and at a tap; or when two in a row died before their first
  picture: after five minutes, or one try at a return or a tap) a message's picture is a place to tap and an
  avatar its letter; what is on the screen loads by itself once it is there again
  (`PictureLoader.decoderChanged`). Three calls that do not come back from a process let go close the way
  until one does. The app never decodes such a picture itself instead.
- The viewer (`ViewerFileDecoder`) then keeps the timeline's small picture and says "Pictures can't be
  shown right now." with "Retry" (`ViewedPicture.putOff`), also for a picture that rests; it asks again
  by itself once the process can be had. After an end that nothing explains it asks for its picture at
  half the size, unless others ran in the process then. One that is given up is "This file cannot be shown here." with the file's actions. The
  send sheet shows the mark of the file's kind until its small picture comes (`smallPicture`), and sends
  without it.

What moves in the viewer, a GIF or a WebP by its type and by what its header says
(`PictureHeader.moving`), plays from Android 9 on in a second such process (`MovingPictureService`,
`:moving`), so that it neither holds up the other pictures nor is blamed for them; before that its first
frame is shown.

- The app asks for one frame after the other (`Wire.PLAY`, `Wire.FRAME`; `decoder/Player`). The process draws
  each, at most 1280 px on its longer side, into one piece of memory that the app made and mapped
  before it handed it over, and says how long it is to be seen (kept between 10 ms and 10 s; none given is
  not the end). The app copies it into one of two bitmaps of its own, the one that nobody draws any more:
  a frame the screen did not draw is not written over, and no more are asked for. A late one is followed
  by the next, never by several at once.
- One picture plays at a time, and the process goes with it: at once when the person goes on to another
  picture, leaves the viewer or the app, and after a minute of pause. Back again, or at a tap, it plays from its first
  frame, the last one staying until then; one that was paused waits for the tap. With "Remove animations" only the first
  frame is asked for until a tap.
- 5 s for a frame. When the process ends over it, it plays once more from the start; the second time its last frame
  stays, or the still picture from `:pictures`, without a word and without a play button. After an end that nothing
  explains, or without a process, the button is there: a tap tries again. Its still picture is judged by
  itself. An end during a pause is no matter.
- One that repeats never comes to an end that would clear its file. An end that nothing explains and a limit of
  time, which may be the phone's doing, pass from it once it has played for a minute, pauses not counted, and ten
  minutes went by since that end or since the rest after it (`DecoderPolicy.played`). A crash, a mark and an answer
  that is not true stay for as long as the app runs. So one that plays for a while and then ends its process, again
  and again, gets no more than one end in ten minutes, as often as a rest lets it run at a tap; but in a viewer
  left open it does so without a tap.
- A file that does not move after all ("cannot" from the process) is shown as a still picture.
- `Animated` hands its callback to the drawable at every draw: the drawable holds it weakly, and in
  a release build R8 drops a field nobody reads. Without it no frame has a time. The tests on a device run a
  debug build, so play a GIF in the release package after a change there.

What a decoder that was taken over could still do: draw a wrong picture, also in place of a later one,
until the process is let go; use the processor until its time is up; see the pictures that come
after, of other rooms and accounts too, and the path and name of a file that was handed over opened (the
viewer's, the send sheet's; the descriptor names it). It has no network and reaches no other app, but it can write
what it sees to the system log, which a bug report or a program with `READ_LOGS` reads.

Still decoded in the app itself, under the header check (App structure, `PictureHeader`): HEIC and AVIF
(`HeifHere`, by the platform's own test of the first box and its brands, `Wire.isHeif`: a file that only
resembles one goes to the process; the system reads them in its media services, which an isolated
process cannot reach; one at a time, given up after 30 s; while one is stuck the others are the file they
are, in the viewer "not now" with "Retry"), also those of the viewer and the send sheet. Nothing else:
`DecoderGuardTest` holds that only `decoder/PlatformWork` names a decoder of the system.

The camera app writes its picture straight into the app's outgoing directory and may keep that file open:
it can change the file after the header check, also while the process reads it, and before it is sent.

## Pictures and files

Files come through `Account.download` (`docs/mobile.md`, Downloads): the facade writes them into
`<cacheDir>/rustket/downloads/…` and answers the path and the server's `content_type`; the app
never writes there, never keeps a path (it asks again; the same call answers from the disk), and
hands a file to another app only through its `FileProvider` (authority `<applicationId>.files`,
not exported, paths limited to `rustket/downloads` and `rustket/outgoing` in
`res/xml/file_paths.xml`): a `content://` address with a read grant for the one receiver, never a
`file://` address or a write grant.

- `app/Downloads` (one per account, owned by `AppCore`, so it outlives a rotation): one download
  per address whoever asks, its state as a flow (idle, running with `done`/`total`, done with the
  file, failed with the error's sentence: `DownloadErrors`), cancel, a failure tried again only
  on a tap; everything dropped at sign-out and when the account is removed. The facade's progress
  calls arrive on its callback thread and only set the flow's value, and only for the download
  that is current. `ui/Files` (`rememberFileActor`) runs a file's action once its download is
  done (kept across a rotation). In the viewer the action stays with its picture when the person goes
  on to another one (`AppCore.viewerFile`, a `WaitingFile`, served by `ServeWaitingFile`): it is carried
  out when that file is there, as long as the viewer is open; a newer one takes its place, and a download
  that fails or is cancelled ends it with the sentence of a failed download, which names the file once another one
  is shown (`FileNotices`, as the sentence of a file that could not be saved does). It is in no saved state.
- A message's picture: a tap (also while it loads) opens the viewer (`Screen.Viewer`,
  `NavState.media` over the room or thread; `ui/ViewerScreen`); a failed one is tried again on a
  tap; a picture shown as a file in its place (an SVG, a type the app does not decode) acts as a
  file card: a tap downloads it and opens it with another app, its three-dot button has Save to
  phone, Share and "Open with" (`PictureTap.FILE`, `FileMenu`); it is never decoded by the app.
  The viewer shows the timeline's thumbnail at once and replaces it with the original once
  `download(full_url, name, 64 MiB)` is done and decoded, with progress meanwhile and a failure
  with a retry; its Save, Share and "Open with" download the original without that cap
  (`ViewerRules.cap`: the cap is for decoding only). Decoding (`ViewerRules.decode`) goes by the
  download's `content_type` with `PictureRoutes`' rules (SVG and non-images are never decoded:
  the file's actions instead), then by what the file's header says of the memory a decode holds
  (`PictureFrames`, below) and the bounds the picture process reads after it, sampled down by powers of two so that
  neither side passes 4096 px. The decoding runs in that process (The picture process), and a GIF or WebP that moves
  plays in one of its own from API 28 (`decoder/Player`, `FramePainter`), still below. A photo stands as it was taken in the
  row, the viewer, the send sheet and as an avatar: `PlatformWork` turns the finished picture by its
  EXIF tag (all eight values), which `ExifTurn` reads: the one entry in the first directory of the first
  block of a JPEG, PNG or WebP, never with the platform's `ExifInterface` (it reads the whole file and
  every directory). A HEIC or AVIF is turned by its own
  rotation box alone, never by a tag beside it (`BitmapFactory` applies neither). Without the memory for
  the turned copy it is shown as its pixels lie. Save and Share give the file as it is, tag included.
  Three things stay: the mirror box (`imir`) of a HEIC or AVIF is not applied, as the platform's
  `MediaMetadataRetriever` tells the rotation only; on Android 8 no HEIC is turned; a server
  with `FileUpload_RotateImages` off makes its thumbnail without the tag, so the photo lies in its row and
  stands in the viewer.
  The send sheet's small picture also says the sides as they are shown (`StagedCopy.sides`): a file for an
  encrypted room carries them, so that the others keep the right place for it; one sent before its small
  picture was made carries none, and stands in the place of a picture of unknown size.
  A decode that runs out of memory (here, in the send sheet's small pictures and in the
  timeline's loader) never ends the app; the app opens the file itself,
  so a file that went is the app's own sentence with a new download, never a platform
  log line with its path; a decode that ends after its screen was left is recycled
  (`Decoding.keepOrFree`). Pinch zoom up to 8×, pan inside the edges, a double tap between
  fitted and 2.5× (`ZoomRules`); a tap hides and shows the bar (name, pause of an animation, Save, Share, "Open with");
  the status-bar and navigation-bar icons are light over the black screen (the video's too) and
  given back as they were on leaving, and the light look's ground behind the navigation bar is dark
  meanwhile (`LightBarIcons`, through `MainActivity.applyBars`, the one place that sets the bars: from
  Android 15 on the ground is a view of `enableEdgeToEdge` and the window's colour is ignored; the
  activity sets its own look in a `DisposableEffect`, before it). At each change of the configuration
  the activity lives through (half a turn) `enableEdgeToEdge` sets the bars as its first call had them;
  `MainActivity.keepBars` sets them as they are, after it.
  Back closes it; a still picture's bitmap (up to 64 MB) is freed when the viewer is left and while its
  screen is stopped, and decoded again on return: the thumbnail is drawn in its size meanwhile by the
  same painter, so the zoom and the focus stay, also when that decode fails (`ViewedPicture`).
- The viewer goes on to the pictures around the one it shows (`app/PictureRow`): `PictureRows` is the one
  rule of what is among them (the loaded messages of the room or thread, or the files list it was opened
  from; none of a collapsed row, none inside a quote, which opens alone, no SVG), `PictureWalk` of the
  place while messages come and go, `PictureTurner` (held by `AppCore`, so it survives a rotation) asks
  for the next older page once the oldest is reached. A swipe over a picture that is not zoomed, the left
  and right arrows and a screen reader's "Previous picture" and "Next picture" turn (`SwipeRules`); the
  older one is on the left in a right-to-left language too, and the system's back gesture at the edge
  stays the system's. A step that waits for an older page is forgotten once the person zooms or moves the
  picture or asks for a file action (`PictureWalk.stay`). The bar shows "3 of 12" once the whole number is known. The next picture starts
  fitted. Only the shown one is decoded. The next on the way is downloaded beforehand when the shown one
  is there, it has at most 8 MiB and the network is not metered (`AheadRules`); what was gone away from
  is given up, unless it is being saved or opened too (`ViewerLoads`, `Downloads.giveUp`). A picture
  deleted meanwhile says so and can be passed. After a process death the same picture opens again over
  its room, thread or files: the saved state has its message's id, which picture of it and its time
  (`SavedPicture`), no address and no name; in the files only one of the list's first page. A video is
  not restored.
- A file card (`ui/FileCards`): a tap downloads it (a ring with the progress; a tap cancels) and
  opens it: `ACTION_VIEW` with the type `FileTypes.forOtherApp` gives (the download's
  `content_type`, else the extension's from `MimeTypeMap`, else `application/octet-stream`); the
  system picks or asks; with no app at all the app says so and offers Save. A second tap on a
  downloaded file opens it without a request. A long press is the message's, as anywhere else on
  the row (its menu: reply, react, delete), also for TalkBack; the file's own menu is on the
  three-dot button: "Save to phone" (the system's create-document picker, then a copy off the
  main thread; when there is nothing to copy into the document it made, after a process death or
  a download that went, or the copy fails, the document is deleted and the user told, as after a copy that worked ("File saved"); a file
  the user chose to overwrite that nothing was written into is left as it was, and an overwrite
  cuts the old file first: `SaveRules`; an answer that is no `content://` address of another app
  is neither written to nor deleted, and the user is told that the file could not be saved),
  "Share" (an `ACTION_SEND` chooser), "Open with" (a chooser); the viewer and the player have the
  same three. `TapRules` decides what a tap does.
- A sound (`FileMedia.Audio`): the card is a player (play and pause, a seek bar at least 48 dp
  high, position and length), of one size in every state: the seek row is drawn, disabled, before
  the sound is ready, and a failure takes its place. `app/Audio` (`AudioController`, behind `SoundEngine` and `AudioFocus`; the platform's
  `MediaPlayer` and `AudioManager` in `Sound.kt`): the first play downloads the file, then plays
  it from the disk; one sound at a time; the audio focus is asked for and given back, its loss
  (for good or for a while) pauses and gives the request back, a regain plays nothing by itself
  (the user taps), and a new request first gives back an older one; it stops when its room or thread screen is left for good (`MediaPlace.kept`), when the
  app goes to the background and at sign-out. A file the platform cannot play says so and keeps
  the file's menu.
- A video (`FileMedia.Video`): the card shows a play mark, the name and the size; a tap downloads
  it and opens `Screen.Video` (`ui/VideoScreen`: a `VideoView` with the platform's controls, the
  file's three actions in its bar, the position and a pause kept across a rotation, a pause also in the
  background; Back closes and stops
  it; the video fitted to the screen with its aspect kept, in both orientations). A file the
  platform cannot play says so and offers "Open with"; a file that went offers a new download.
  The player's surface is made just before a frame is drawn, and Compose lays the view out in one: the
  view asks for the next, or it stays black after a finger's tap, when nothing else on screen moves.

Sending (`app/Uploads`, `app/SendSheet`, `ui/SendFiles`):

- The attach button (left of the composer's field, in a room and a thread) shows only while the
  header's `upload` is `Allowed`, the user may write and no message is being edited
  (`AttachRules`). It opens a sheet: "Photos and videos" (the system's photo picker, at most 10),
  "Camera" (`TakePicture` into a new file of the outgoing directory through the provider; no
  camera permission is declared or asked), "Files" (`OpenMultipleDocuments`, any type, the first
  10 taken). The pickers are registered with the screen, so an answer after a rotation finds them.
- Staging (`Staging`): each picked item is copied off the main thread into
  `<cacheDir>/rustket/outgoing/<random>/<name>`. Only `content://` addresses of other apps are
  read (never `file://`, never the app's own provider, also not as `content://0@<authority>`:
  `PickedRules`, by host). What the provider says is not trusted: the
  name is its last part without control or direction characters, at most 200 bytes with its
  extension (a missing one comes from the type: "image.jpg"), checked to stay in its directory;
  the type is passed on only when well formed (else the facade goes by the extension). A size
  known to be over `RoomHeader.upload_max_bytes` is refused before the copy; the copy writes at
  most the limit (2 GiB without one) and is stopped and removed one byte past it, so a size that
  lies or a stream that never ends writes nothing more; both say the limit in the user's units.
  A provider that fails, a runtime exception included, fails only its item ("This file could not
  be read."). An item refused before or during its copy keeps its name in the sheet ("Preparing…"
  only while it is copied without one, a neutral "File" when none is known).
- The place where a photo or video was taken goes out of its copy before it is listed (`PhotoPlace`, over the
  copy's own bytes, its size unchanged): of what "Photos and videos", the camera, another app's share and
  "Choose a picture" of the profile bring. The system's photo picker does it by itself (seen on Android 16); the choice
  that stands in for it on an older Android (seen on 8) and the camera do not. A file chosen with "Files" goes out as
  it is (`PickedItem.asIs`; Android leaves the place in there too). JPEG with what stands behind its end, HEIC, AVIF, PNG
  with what stands behind its pixels, WebP (Exif and XMP), GIF (XMP), MP4 and MOV (`©xyz`, `loci`, Apple's
  `location.ISO6709`). Not looked for, as no phone's camera is known to write them: a place in words (a town's name in
  XMP), in a track of a film of its own.
- The "Send files" sheet (`SendSheet`, kept by the room's session, so a rotation keeps its files
  and text; full height): each file with a small picture (a raster image decoded sampled down in the
  picture process, under the header check of a message's picture, never an SVG) or its kind's mark,
  its name, size and remove button, and one message field, all in one scroll with "Cancel" and "Send" below it (in a low window with the keyboard up the two are the
  last thing in the scroll); the field's
  text goes with the first file the facade takes (there is no "Also send to channel" for
  files); Send calls `send_file` once per file, in order, one at a time. A refused file stays
  with its sentence and the others go; a refusal of the text (too long, a slash command) stops
  there with the text kept; the sheet closes once every file went. Not closed while a send is
  under way; over a typed message a drag and a tap outside do nothing, as in the report's sheet
  (`SheetRules.closesByGesture`), and "Cancel" and Back close it; after a process death it is gone (its copies are swept, below).
- The uploads strip above the composer and its bars (a bounded place that scrolls), also where the
  user may not write now: per `UploadRow` its name, a progress bar (turning while `Waiting`) and
  Cancel; a failed one its sentence with Retry and Discard (under the text from font scale 1.3 on,
  but not in a low window). It draws what `on_uploads` says and
  changes nothing before (`UploadStrip`). A failed file that may have been sent all the same says so
  behind its reason (`UploadRow.maybe_sent`); "Retry" looks for it first.
- The copies (`StagedFiles`, one per account in `AppCore`): a copy the facade took is deleted once
  its row has left the list of its room or thread (sent, cancelled, discarded, or gone with the
  room) and never before (a retry reads it again): a list from a handle opened after the send is
  complete, a copy sent through the open handle goes only after a list held it and a later one does
  not. All of an account's copies go at a sign-out and when it is removed, and with them every
  directory that an earlier process left, whatever its age, but those an upload lists: what
  was there when the core was made, whatever the clock says. One of this process stays (the camera or
  another account's sheet may hold it); a copy removed from the
  sheet, or left in it when its screen is left, at once. At start, once the accounts are restored,
  the outgoing directories no upload lists that are older than a day are removed (a file that
  finished while its room was not open stays until then, or until that room opens again).
- `AccountNotice.UploadFailed` (a file failed while its room was not open) shows "A file was not
  sent." with "Show", which opens the room (or the thread over it), where the failed row waits.
- Files that the end of an earlier process cut off are not sent again (their copies are swept as above): while
  the app is in front it asks `take_cut_uploads()` once per account at the start and at each
  `AccountNotice.UploadsCut`, and says them in one snackbar (`UploadTexts.cut`): the file's name when there is
  one file and the facade gives its name, else the number, with the names of up to three rooms.

Files sent after the app is left (Android 14 and later; below it a file goes on only for as long as the
system leaves the process alone):

- The core's uploads go on across `suspend`; what stops them is the process, frozen or ended. So while an
  account has unfinished uploads (`AccountSnapshot.uploads_active`) the app holds the process with one
  user-initiated data transfer job (`uploads/UploadJob`, the permission `RUN_USER_INITIATED_JOBS`, granted by
  itself). The job sends nothing and knows no transfer; the account stays suspended. There is no foreground
  service. The system holds the phone awake for it, also in Doze and with the battery saver.
- `app/UploadKeeper` (no Android class) decides: the job is asked for with the first upload, from Send or
  Retry, since the system allows it only from a visible app (one that was refused is asked for once more when
  the app is left), and ends a second after the last, so that a sheet's files share one. It reads
  `uploads_summary()` once a second for the numbers. It reads an account only until it is closed.
- After three seconds a quiet line (channel "Files being sent", low importance) shows how many files are sent, a bar
  and "Cancel"; a small file shows none. The bytes of a file that ended are kept, so the bar never goes
  back. "Cancel" is `cancel_uploads()` of every account, and it ends the loop in which a sheet hands over its
  files: one being checked at that moment is cancelled by its id once accepted (with its room closed by another
  `cancel_uploads()` of its account), the others stay in the sheet.
- Files that fail in the background are said in one line once nothing is sent any more, before the job
  ends: an app swiped from Recents loses its process right after. A tap opens the room of the last
  one as a push's tap does. The return to the app takes the line away when this process said it; one of an earlier
  process is the only trace of its files and stays until it is tapped or wiped away (`uploads/JobRun`).
  The room's failed row, and the notice "A file was not sent." where no handle of the room was open, say it there;
  the notice for the room a tap opens goes, so that it is not told twice.
- When the process dies the system starts the job again in a new one, which knows of no upload (the
  core tells once which were cut off, above, but continues none): the app says "A file may not have been sent", unless a line about files not
  sent stands already, and ends the job.
- The lines hold numbers only: no name of a file, a room or a person. Their ids are 1 and 2, push's is 0 and
  push clears only those.
- The job asks for a network, any with `NET_CAPABILITY_INTERNET`: not a checked Internet (a workspace in
  a local network) and no VPN refused. It gives no estimate of the size, which can keep it from starting. When the
  network goes, the system stops the job and starts it again later, but only while something is still being
  sent (`UploadKeeper.jobStopped`). Nothing keeps the process after such a stop: while it lives, a failure is said
  and the job taken back at once; an app swiped away may die before its upload has failed, and then nothing is
  said until the network is back and the job starts again ("A file may not have been sent"). An upload that broke
  is not repeated by itself (it could be posted twice).
- Known limits: after a kill the job may come back only when the app is next opened. A server's own limit on the
  time of a request (Node's default is five minutes) ends a slow upload, which is then said as a failure.

Not there yet: files that go on being sent on Android 13 and
earlier (it would take a foreground service), pictures of other hosts (link
previews, integration cards: not loaded, the owner's decision), recording a voice message. Audio and video are downloaded whole before they play, and
the app strips no EXIF (the server's setting does).

## Shared from other apps

Rustket stands in other apps' "Share" for a text and for files of any type (`ACTION_SEND`,
`ACTION_SEND_MULTIPLE`). The rules are in `app/ShareIn.kt`; nothing is ever sent by a share itself.

- **The way in** is `ShareActivity`, an activity of its own that shows nothing, not the main one: it
  runs in the task of the app that shares; the main activity's task, which Recents keeps and starts again,
  never gets the share's intent; and the one main activity keeps its room and its half-written text. It hands the
  content to `AppCore.takeShare` in memory, brings the app to the front as the launcher does and ends when the
  files are copied, since the permission to read them ends with it. If the person comes back to
  the other app before, it ends then: returning early ends the copying, and files not copied yet "could not be
  read". Its window takes no touch and no key, so that in a split window the app under it can be used
  meanwhile (seen on Android 8; Android 16 lets no touch through to another app's activity until the copying ends).
  An activity made again and an intent from Recents share nothing (`ShareRules.takes`). Where the app that shares
  runs in Rustket's own task (a viewer that a room's file was opened in) it starts itself once more in a task of its
  own, since the main activity's way to the front ends what stands over it (`Shared.within`). Rustket's own share
  menus leave it out.
- **The text**: styled text as plain; the subject in front as a line of its own unless the text holds it, at most
  1,000 characters of it; at most 32,000 characters in all (what a draft's saved state keeps). Whichever of the two
  loses its end, a sentence says so (`ShareRules.notices`). The server's own limit is said by
  the refusal of a send, as for a typed text. It comes behind the room's draft, after the core's was read
  (`RoomSession.draftRead`). Where it would be read as a slash command a character of no width
  (U+200B) stands before it, so that "Send" sends it as a message. Where a message is being edited an edit without
  a change ends; behind a changed one the text waits aside with the draft, which a sentence says.
- **The files**: only `content:` addresses of other apps, never one of a provider whose name is or begins with
  the app's own (`ShareRules.own`, `PickedRules`); at most 10, more are said. They are copied
  at once by the rules of a picked file (`Staging`), one after the other, together at most 2 GiB and never the
  last 256 MiB of the disk, into directories named `share-…`: these go when the page or the room is left, and
  after a process death at the next start whatever their age. The server's limit counts when the room is
  open. The "Send files" sheet takes the copies as picked items (`SharedFile`), also while they are made, with the
  text as its message; what may go into an encrypted room, and how, is that sheet's as for any file.
- **The page** is the one that picks where a forwarded message goes (`OpenPick.share`, `TargetRooms.WRITE`: encrypted
  rooms too, where this device can write), over whatever is on screen; the workspace is chosen on
  it when several are signed in, and named when it is the only one signed in of several. The page has a workspace of
  its own: the app's selection changes only when a room is picked. Another workspace chosen there keeps the page
  (`PickRules.page`: one for each share), with the keyboard's focus and a screen reader on the chooser, and what was
  typed in the field, which is searched for in the new workspace (`PickRules.kept`); the rooms, their search and what
  was said of them start anew, and nothing of the workspace left shows or can be picked (`pickerState`). How the
  search ended is said once for each text typed or kept (`RoomPicker.outcome`).
  With the keyboard's keys the page opens in the field, a second share's and after a rotation too (`fieldKeys`): on
  Back, Android's own choice, Enter would end the share. Without them no soft keyboard comes over the workspace and the rooms.
  Files that waited in the "Send files" sheet of a room in another workspace go then, as with any room opened there, and a sentence says so (`AppCore.sayFilesLeft`).
  The rooms are asked again when the account's list has others (`RoomPicker.start`), and until they are known once
  the page never shows "No matches" (`PickRules.known`; the page of a forwarded message too): while the connection is
  made or the rooms are loaded it says that the server is asked, after a try that failed why, with "Retry now"
  (`AppCore.reconnect`, which loads them again too) and under the sentence when the next try is due or that one runs;
  when it is due is the core's matter (2 s after the first failed load, doubled up to a minute). A try that ends
  within 0.3 s changes nothing on the page. Sentence and button keep their place from try to try, and with them the
  keyboard's focus and a screen reader (`PickRules.after`): from a button that goes, the focus jumps to Back, where
  a second Enter would end the share. Once the rooms are there it goes to the field, already in the
  composition that takes the button away (`FocusGoesAtOnce`), and a screen reader to the title, as early
  (`ReaderStop.takeAtOnce`): on Back a second double tap would end the share too. Under a long list the title has
  scrolled away: the reader goes to the field. "Retry" of a search the server did
  not answer goes the same way while it is asked again (`goesAtOnce`). A
  screen reader is told the first failure and once how each tap on "Retry now" ended (`RoomPicker.says`), not the
  tries in between; `ConnectionSay` says nothing of these taps.
  Back on it ends the share and leads to the other app (`AppCore.leaves`), or to what
  was under it where that app runs in Rustket's task. The
  room opens over the one that was on screen; a room that takes nothing any more leads back to the page. A newer
  share takes an older one's place. In memory only: no saved state, log line or `toString` has any of it; once in
  the composer the text is a draft like any other (an encrypted room's is not written to the disk).
- **Nothing is kept for later**: while the terms are pending, or with nobody signed in (also a sign-out under
  the page), the share is dropped and a sentence says to share again; the closed app (Age check) says why itself.
- Not there: direct targets in the share menu (sharing shortcuts).

## Input helpers

While the user types in a room's or a thread's field, a list above the composer offers people
after `@` (`@all` and `@here` with their hint), rooms after `#`, emoji after `:` and two
characters, and slash commands after a `/` at the start (`app/Suggest`: `Suggester`,
`SuggestRules`; `ui/Suggestions`). One `Suggester` per room or thread session, ended with it.
Every change of the field's text or cursor while it has the focus and nothing is selected asks
`Room.suggest(text, cursor, false)`, after the call before it was cancelled and ended (a held
key keeps one call in flight); an answer is shown only for the text and cursor it was asked
for, and the list on screen stays until a newer answer replaces it or says there is none. A
`pending` answer is shown at once with a small loading mark, and after `suggest_delay_ms()`
without a change `suggest(text, cursor, true)` replaces it; its `NotConnected`,
`CleartextNotAllowed` or any other failure keeps the first list (without the mark), `UnknownRoom`
and `NotSignedIn` end it; nothing is said for a failure. The app decides nothing about the text:
what a trigger is, what is replaced and what goes in are the facade's. A tap applies the item
with `apply_suggestion` on the text and range the list was answered for and puts the result
through the composer's `edit` (a list that is no longer the field's does nothing). On a hardware
keyboard Down and Up choose a row and Enter or Tab picks it (Accessibility). Back hides
the list until the text or the cursor changes. While a message is edited or the next send quotes
messages, no list of commands is shown. A command's hint and description sent as i18n keys show
the desktop's `room_composer.cmd.*` strings, or nothing for a key the app does not have. A tap
changes the field only when the composer took the edit (not while an edit is being saved). The
list is a window of its own (a non-focusable `Popup`) whose lower edge sits on the composer's
top: it moves nothing, takes no focus (the keyboard stays), leaves Back and taps outside it to the
screen, and may cover the top bar in a low window, never a system bar. Its height is at most five
rows and 40 % of the window above the keyboard, at least two rows, and never more than the space
from the composer's top up to the status bar or the cutout; where the title leaves no row there it is
left out, and when not even one row fits, no list is shown. It is never saved (asked again when the field has the focus after a
restore) and neither the text nor a row reaches a log line.

A send that `send` refuses with `CommandNotSent` and that quotes nothing runs the command with
`Room.run_command` in the same task (the app's scope: leaving the room does not stop it), once,
never retried; the field stays empty and the button busy until it answers. `Ok` ends the send and
the timeline goes to its end, as after a sent message. A refusal gives the text back with its
sentence ("There is no such command.", "This command cannot be run in this app yet.", "The command
did not accept these parameters…" for `InvalidArgument`, …); `NotConnected` gives it back with
"Not connected to the server: the command was not sent…"; a call that never started (`UnknownRoom`,
a released handle) gives it back as "Message not sent"; after `RateLimited`, `Network`, `Timeout`,
`Server`, `NotSignedIn` or `AccountStopped` the text comes back with "The command may have run.
Check before you send it again.". While a command runs, and up to two seconds after its `Ok`, the
room carries the mark the Leave action sets (`AppCore.leaving`): a room the command ended
(`/leave`) closes as after Leave, without "The room is no longer available"; a command that did
not run clears the mark, so a later end of the room is said as ever. A send with quotes says
"Commands cannot be sent with quotes. Remove the quotes to run it."; an edit, a retry and a
caption say "Commands cannot be sent as a message.". A command's text in flight is lost with the
process, as a message's in flight is, and never runs again by itself. Not there yet: mention
groups, canned responses, an emoji picker, the commands of apps (and their dialogs), the messages
a command shows only to the user, and a loading mark before the server's first answer when nothing
held on the device matched (the list then appears only with that answer).

## End-to-end encryption

The facade reads encrypted rooms (docs/mobile.md, "End-to-end encryption"); the app draws what
its snapshots say and decides nothing of it (`app/Encryption.kt`: `EncryptionRules`,
`EncryptionModel`, `LeaveGuard`; `ui/Encryption.kt`). It writes into them as the facade does
(send, retry, edit, quote, files: the facade encrypts); slash commands run only where a message
would go out unencrypted too.

- `Loading` (the keys not known yet: every suspension and session restart passes through it) is
  no change of state: "Later" and an open sheet or save screen hold through it.
- A banner above the room list, from `AccountSnapshot.encryption`: the passphrase needed, with
  "Enter password" and "Later" (hidden until the process ends or the state settles on anything
  but `PassphraseNeeded`), "Save your new E2E password" with "Show password" (never hidden), the
  keys' failure with one fixed sentence per `EncryptionFailure` and Retry (off while the facade
  or a retry of ours runs), "disabled by the administrator" for `ReadOnly`; nothing otherwise.
  It is one row (`EncryptionBannerView`; `EncryptionBannerScreenTest` measures it): the words are the
  button that opens the sheet or the save screen, a cross at the end is "Later", and Retry stands at
  the end too, under the words where they would have too little width beside it (`LargeFont.retryUnder`).
  The account screen has the row "End-to-end encryption" with the state in words; a tap opens
  the sheet or the save screen where the state has one.
- The account screen's own keys (`app/EncryptionKeys.kt`: `KeyRules`, `KeysModel`; under the
  encryption row, where the account's state already is): "Change E2E password" where
  `KeyRules.section` offers it (signed in, the state `Ready` or `PassphraseToSave`, as the facade
  takes a change), and while the passphrase is needed the desktop's line that it must be entered
  first. The change's sheet: a secure window, the new passphrase and its confirmation in fields as
  the passphrase sheet's (hidden, no autofill, at most 1,024 UTF-16 units), the facade's six rules
  (`encryption_passphrase_rules`, asked for every edit of the first field; each line read out as
  met or not), the desktop's mismatch line once the confirmation differs, and "Change password"
  only when the facade says every rule is met and both fields are the same (and the state is not
  `Loading`). One `encryption_change_passphrase` per tap, in the app's scope; success closes the
  sheet with the desktop's "E2E password changed"; `NotConnected`, `Network`, `Server`,
  `NotSignedIn` or `AccountStopped` say that the change may have been applied (try the new
  passphrase, or change it again) and the screens follow the state from there (a state that
  closes the sheet keeps that line as a notice); a refusal says its sentence. Closed meanwhile,
  the answer is a notice. The values live only in the model, in memory: emptied when the app goes to the
  background (the sheet and a change under way stay), dropped when the sheet closes, when the
  state settles where no change is taken, at a sign-out and when the account's screen is left.
- The own keys' reset (`encryption_reset_keys`): "Reset E2E password" under the same row, and
  "Forgot your E2E password?" on the passphrase sheet (which closes), each where
  `KeyRules.section` offers the reset (signed in, any state but `Off`, `ReadOnly` and `Loading`).
  Either opens the profile screen with the desktop's warning over it (`KeysModel.resetAsk`, in
  memory only: never back after a process death): older encrypted messages stay unreadable until
  members share the rooms' keys again, signed out, on every device, not undoable. Only its
  confirmation (`AppCore.confirmKeyReset`, while the reset is still offered; off while the state is
  `Loading`, and a tap the model takes in `Loading` keeps the warning) opens the credentials' sheet for the reset (`CredentialKind.ENCRYPTION_RESET`; `AppCore.openCredentials` refuses that kind): the
  same second factor's turn as a password change (the factor from the profile read, the current
  password, an authenticator code or an e-mailed code on the person's tap, the same refusals and
  sentences, a refusal with no field of the reset's own said in its sheet), its own title and the
  warning's last sentence, and a "Reset E2E password" button in the error colour; for the `None`
  factor that button is the one tap after the warning. A wrong code empties the code and keeps the
  turn; too many wrong e-mailed codes hide the code's field until a new code is sent, and say so
  under the code's button meanwhile (`CredentialRules.codeStepError`, in the password and e-mail
  sheets too); a second factor wanted reads the profile again;
  encryption off or a reset under way says the desktop's "not ready"; a lost answer says the keys
  may have been reset. Success (the facade answers once the account is signed out, with or without
  the server's reason) shows no notice: the login screen of the account says the desktop's "E2E
  password reset. Log in again to create new encryption keys." in place of any sign-out reason,
  until the account signs in again. The warning and the sheet stay through a trip to the
  background, and a change under way goes on; what was typed into the sheet's secret fields is
  emptied and their "show" toggles go back to hidden (`CredentialModel.background`, from
  `AppCore.appHidden`), as in the password and e-mail sheets: the current password, the code (an
  authenticator's or an e-mailed one), a new password and its confirmation; a new e-mail address
  stays.
- The passphrase sheet (`encryption_unlock`): a secure window, one secure field (hidden, a show
  toggle whose description follows it, no autocorrect, Done submits, at most 1,024 UTF-16 units,
  an autofill hint that is no credential's, so nothing is filled or offered to save), "Enable
  encryption" off while the field is empty, the call runs or the state is `Loading`, one call per
  tap; the buttons stay under the scrolling texts, above the keyboard. A wrong passphrase empties
  the field and says so (also when the state says `last_wrong`), with a line on what to do when
  it is lost: where the sheet offers "Forgot your E2E password?" under it, "Lost this password? The
  only way back is to reset your encryption keys. …", naming no other app; where it does not (the
  account's state does not take the reset now), the reset "in the web or desktop app"
  (`EncryptionRules.lostHint`); another failure keeps the value with "could not be unlocked" and the error's
  sentence; `NotConnected` and `NotSignedIn` keep it and say so; success closes the sheet, and a
  notice says "End-to-end encryption enabled". The insecure-server line when `insecure`.
- What a hidden secret field gives accessibility: the sign-in password (and the password as
  second factor, `SecretField` in `ui/LoginScreen.kt`), the passphrase fields (`PassphraseField`
  in `ui/Encryption.kt`: the passphrase sheet, the change's new passphrase and its confirmation)
  and the secure fields of the credentials sheet (`Input` in `ui/CredentialSheet.kt`: new
  password, confirmation, current password) and of the account's deletion (`ConfirmField` in
  `ui/DeleteAccountSheet.kt`) all go through `Modifier.secretText`
  (`ui/SecretText.kt`). While a field is hidden its accessibility text (Compose's `EditableText`)
  is one bullet (U+2022) per character, as a platform password `EditText` gives; shown with its
  toggle, it is the text (the sign-in field has no toggle). Autofill reads other properties of
  the same node (the value from `FillableData`, its changes from `InputText`), which the modifier
  leaves alone: a password manager still saves and fills the sign-in password, and the passphrase
  fields still offer it nothing (`ContentDataType.None`). `SecretTextTest` checks the masking and
  that every `OutlinedSecureTextField` in `src/main` goes through the modifier, with its toggle
  where it has one.
- The save screen: a full-screen, secure dialog (no screenshot, no picture in Recents) with the
  desktop's title and body, the passphrase in a monospace block that cannot be selected, "Copy"
  (the one way to the clipboard: the clip marked `EXTRA_IS_SENSITIVE`, by its value on every
  version; "Copied" said by the app below Android 13), "I saved my password" behind a question
  ("the app will not show it again"), "Later" and Back leave it (not for the first 10 s of the
  "saved" call). The passphrase is asked when the screen opens and again once the app is in front
  and the state is `PassphraseToSave` (a progress meanwhile), and a failed read or save says so
  with Retry; the state settling elsewhere closes it. While the secrets are in memory only
  (`AppCore.secrets`: read at the start, on every return to the front and when this screen opens) a line
  over the passphrase says that it is kept until the app is closed.
- A typed or generated passphrase lives only in `EncryptionModel` (wrapped in `Secret`, whose
  `toString` says nothing), in memory: never in a saved state, a navigation argument or a log
  line; dropped when its screen closes, when the state leaves and when the app goes to the
  background (the field empties, the generated one is asked again). A rotation keeps both (the
  model outlives the activity). Both show over the account on screen only.
- Rooms: the key mark in an encrypted room's header ("Encrypted"; the details list "Encrypted"
  as before); the desktop's body for `RoomHeader.encryption.body`, in the middle when there are
  no rows, or as one strip (title, line, action) above the rows the facade sends; under it locked
  and waiting rows are one short "Encrypted message" line. A decrypted row carries a lock by its
  time (a grouped row: at the end of its text) and, for `DECRYPTED_PLAINTEXT_EDITED`, the
  desktop's note; its "Copy text" is marked sensitive, and so is a copy from its "Select text…" page. An `Encrypted` body shows the desktop's
  placeholder for its reason (`TOO_LARGE`: "Encrypted message"; a locked one names the password only
  while it is needed, a waiting one its key only once the room's handshake ended, else the same short
  line: `EncryptionRules.hiddenWords`), and a locked one opens the sheet
  while the passphrase is needed. The thread list, the message lists (their hits carry no mark)
  and the room list show what the facade sends.
- The question before unencrypted text goes into a room that was encrypted
  (`SendAvailability.AskUnencrypted`, `EncryptionRules.question`; `QuestionPanel`) stands in the
  composer's place, of a room and of a thread: the desktop's sentence, for a missing key also how it
  comes, "Write unencrypted", and under it what is typed (the first lines), which stays in
  `Composer` over a rotation, a trip away and the yes. A screen reader reads it in that order. The
  button takes a tap only after 800 ms in its window's focus (`QuestionArming`): a sheet, a dialog
  or another app over it starts the time anew, the keyboard does not. The call names the reason
  that was shown (`RoomSession.writeUnencrypted`); a refusal is a notice, and the panel shows what is
  asked now. An open send sheet shows the question over its files and "Send unencrypted" instead of
  "Send" (the same 800 ms; Ctrl+Enter does not press it): the yes, then the files. Meanwhile
  "Retry", an edit, a command and a file say "First decide in the room whether to write there
  unencrypted"; a file that only waits for the yes says so on its row; a message or file accepted
  encrypted says that it is never sent unencrypted, also after the yes. The header's key mark
  follows `RoomEncryption.marked`. A notification offers no reply in an encrypted room.
- A row with `MessageRow.openLock` carries an open lock where a decrypted one has its closed one, in
  the time's grey, described "Not encrypted" (`EncryptionRules.lock`).
- While the room's keys load (`EncryptionBlock.KEYS_LOADING`, `EncryptionRules.held`), as after each
  return to the app, the field of the room and of a thread stays with its text, cursor, keyboard and
  closed lock, and typing goes on. What sends rests in its place: the button, "Save" of an edit,
  Ctrl+Enter, "+", the suggestions, "Retry" and "Send now" of a row and "Retry" of a file.
  "Loading keys" stands over the field once this was in sight for a second (`HeldLine`).
  The first header that says something else ends it.
- A send, "Retry" and "Send now" say to the facade whether the closed lock was there at the tap
  (`EncryptionRules.sealed`, `only_encrypted`). A text that would now go out unencrypted comes back
  into the field, before what was typed since, with "Not sent: when you tapped, messages here were
  encrypted. …"; a row stays, and a notice says it. A slash command typed under the lock is not run.
- The composer of any other `EncryptionRequired` says the desktop's line for its block (with "Enter
  password" for `LOCKED` while the passphrase is needed); a refused or failed send without a block
  in the header says that encryption is not ready. Where `RoomHeader.send` allows it the composer
  works as in any room and says what happens to what is typed from `RoomEncryption.sending` alone
  (`EncryptionRules.sendingMark`): `ENCRYPTED` a quiet lock in the field described "Messages you
  send here are encrypted" (not over an edit: an edit keeps its message's form, a plain message
  stays plain); `NOT_ENCRYPTED` the desktop's "Messages are sent unencrypted until the room key is
  available" as a line over the field, before anything is typed and over an edit, the room's and
  the thread's composer alike (a failed row's Retry is on the same screen; the facade retries a row
  that went out encrypted only encrypted); `AGREED` the empty field's own words ("Not encrypted: message …",
  `EncryptionRules.fieldHint`, for `NOT_ENCRYPTED` too); `OFF` nothing. How a file would go is read from the
  header alone (`FileRoute.of`): refused where `upload` is not `ALLOWED` (no attach button, and
  with no sheet open nothing is said; for `ENCRYPTED` a file refused there, or an open send sheet,
  says the desktop's "Files cannot be sent unencrypted in an encrypted room"), encrypted where
  `RoomEncryption.filesEncrypted`, and plain in an encrypted room otherwise: then "Files and the
  message with them are sent unencrypted in this room" heads the attach sheet (before a file is
  picked) and stands under the name of each file a Send may still send (a staged copy or one being
  copied, also under a refusal's line: `FileRoute.lineWarning`), and "Send" says "Send unencrypted": it
  takes a tap after the question's 800 ms, counted anew when the route changes
  (`FileRoute.agreedBySend`), Ctrl+Enter does not press it, and only it sends with
  `FileOptions.readable` (not where it answers for a switched-off encryption, or that was answered
  before: `FileRoute.readableBySend`), without which the facade refuses such a file ("The encryption has just
  changed. Look at what the room says now."); an open send sheet whose room
  stopped taking files says the refusal over its files. The app takes no paste or drop of a file, and what
  another app shares comes through the send sheet, so these two sheets are every way in. A pending upload (or a
  Retry) refused `EncryptionRequired` says "Not sent: the file could no longer be encrypted", Retry and Discard
  still offered; a Retry the room refuses leaves its refusal as the row's line (`FilesMustBeEncrypted`:
  "Files cannot be sent unencrypted in an encrypted room"), not the earlier failure. A received encrypted file (`Attachment.encrypted`) is drawn as a plain one, with
  the facade's address and the same taps and menu, plus a quiet lock before its name described
  "Encrypted file"; a download refused `FILE_HASH_MISMATCH` or `FILE_KEY_MISSING` says the
  desktop's sentence where a download's failure shows; a picture whose preview is refused (also
  `IMAGE_TOO_LARGE`, which only the preview gives) says nothing by itself: it is drawn as its file,
  and the tap downloads it (a picture over 8 MiB opens that way). Pictures are kept in
  memory only (`PictureLoader`, dropped at sign-out); a decrypted file downloaded for opening sits
  in the core's download directory under the app's cache (removed at sign-out), and leaves the
  app only on the person's action: a tap that opens it in another app or "Open with" (a read grant
  to the app that opens it), Share (a read grant to the app the person picks) or Save (a place the
  person picks). A slash command refused there
  says that commands are not available in encrypted rooms (or, while the question is open, that it
  comes first), its text kept. The new refusals
  (`ENCRYPTED_TOO_LARGE`, `EDIT_*`) are said where a send's or an edit's refusal is, the text kept.
  A failed encrypted row is gone after a restart (the core writes nothing of an encrypted room's
  texts). The draft of an encrypted room is in memory and, for the room on screen, in the
  activity's saved state, never written to disk by the app.
- The yes of every question that deletes, leaves, resets, sends or discards something is a
  `QuestionYes` (`ui/Dialogs.kt`): a tap in its first 800 ms does nothing and the question stays, so the
  second of two quick taps answers none that came up under it. It is not drawn otherwise. A dialog
  that does not need it is listed with its reason in `QuestionYesTest`.
- Signing out and removing a server ask `encryption_pending_passphrase` and `unsent` first, both at
  once (`LeaveGuard`, at most five seconds, a progress naming the account meanwhile; a failed or slow
  ask counts as true; an answer for an account no longer on screen is dropped): when true, a warning naming the
  account ("Sign out anyway" / "Remove anyway", Cancel): the desktop's texts with "Show password"
  while the state is `PassphraseToSave`, a signed-out account's removal says to cancel and sign
  in to see it, otherwise a sentence that claims no more than the ask knows; the removal then
  shows its own confirmation, as before. Drafts, unsent messages or files that would go: a sign-out
  asks "Delete drafts and unsent files?" ("Sign out anyway", Cancel), naming only the kinds that are there
  (`UnsentKinds`; all three after a failed or slow ask), or says it in the password's
  warning when that shows; a removal says it in its confirmation. What is being typed in an open room
  or thread goes to the facade before the ask, and the drafts the app keeps after a session the
  server ended and a changed edit of a sent message, waiting in its room or thread, count too. Nothing to lose: the sign-out goes on at once.

## Push notifications

The client side of push over Firebase Cloud Messaging (FCM); the facade's part and the server's
route are in `docs/mobile.md`, Push notifications. Rustket's gateway sends **data-only**
messages; the app makes every notification itself.

**What a build needs.** Four values of a Firebase project, as Gradle properties
(`-PRUSTKET_FCM_APP_ID=…`) or environment variables of the same names, empty by default:
`RUSTKET_FCM_APP_ID` (the Android app's id, `1:<sender>:android:<hex>`), `RUSTKET_FCM_API_KEY`,
`RUSTKET_FCM_PROJECT_ID` and `RUSTKET_FCM_SENDER_ID` (the project number). They go into
`BuildConfig` (letters, digits, `:`, `.`, `_` and `-` only; anything else fails the build) and
never into the repository: no `google-services` plugin, no `google-services.json` (the release
workflow takes them from repository variables of the same names, docs/mobile.md, Releasing for
Android). With all four the app sets Firebase up itself (`FirebaseOptions`, the default app;
`push/FirebasePush.kt`) when a token is wanted or one is to be deleted; with any missing it never
touches Firebase, the switch is disabled and the settings say that this build cannot receive
notifications. The merged manifest removes Firebase's start-up provider (`FirebaseInitProvider`) and
turns messaging's automatic token off (`firebase_messaging_auto_init_enabled` false), so neither the
app's code nor Firebase talks to Google before a person is signed in with notifications on, except
to delete what an earlier version of the app got (but see the emoji font below).

**What goes to Google, and when.** In a build with a project, once the terms are accepted:

| The app | What is asked of Firebase |
|---|---|
| An account is signed in, the switch is on (the default) and the system allows notifications | The device token (`getToken`; Firebase makes an installation ID for it): at the start, at the first sign-in, when the restored accounts become known, when the switch is turned on or the permission given, at each return to the foreground, when Firebase reports a new one |
| The same, on a device without Google Play services (or with them disabled) | No token: no push could arrive. Nothing is deleted for it either |
| Another account signs in or out while one stays signed in | Nothing, unless the last request failed: then it is made again |
| Not known yet: the switch is on and notifications are allowed, no account is signed in and one is still being restored (`Restoring`, `WaitingForSecrets`) | Nothing, neither a token nor a delete, until one is signed in or every account has left these phases |
| An account signed out without its server's confirmation, or was removed, while another stays signed in | The token is deleted, then the installation ID, and a new token asked for |
| No token wanted (the last account signed out or was removed, the switch off, notifications blocked) and one may be held there | The token is deleted, then the installation ID; tried again at each check until both succeeded |
| No token wanted and none held | Nothing: Firebase is not even set up |

The messages' titles and texts pass through Firebase on their way from the gateway unless the
server is set to send ids only (`message-id-only`; the notification then says "New message").
A token that is no longer wanted is cleared in the core (`clearPushToken`), then deleted at Firebase
(`deleteToken`), then the installation is (`FirebaseInstallations.delete`), whatever this process
gave: an earlier process may have registered the same token. Three marks in the shared preferences
`push`, each stored before the step it covers, make that survive the end of the process:

- `may_hold_token`: this installation may hold a token at Firebase. Set before the first request
  and when Firebase reports a token, unset when both deletes succeeded. A missing mark counts as
  set, so an app updated from a version without it clears once when no token is wanted. A new
  installation unsets it at its first start (`RustketApp`: the core's `config` directory, which
  every version makes, is not there yet), so without a sign-in it never contacts Firebase.
- `clear_pending`: a clear was begun (for the switch already when it is turned off) and not both
  deletes succeeded. While it is set and no token is wanted, the start and each return to the
  foreground clear again (one try each), also in a later process; while it is set and a token is
  wanted, both deletes are made again before the token is asked (not for one asked because
  Firebase reported a new one). A token given unsets it.
- `renew_pending`: an account was signed out of without its server's confirmation, or removed (which
  does not wait for one), so that server may still send to the token. Set before the sign-out begins,
  unset when the server confirmed it or both deletes succeeded; until then the start, each return to
  the foreground and the sign-out's end delete the token and ask for a new one, which the accounts
  that are left register, and no notification offers a reply.

A switch turned off clears at once and a block at the next check, also while an account is not
restored yet; one signed-in account is enough for a token, whatever the others wait for. An account the core
stopped after an internal error (`Failed`) counts as not signed in. A token asked for after the
installation was deleted relies on Firebase making a new installation by itself; this was not seen
on a device (debug builds have no Firebase project).

Each Firebase call is waited for at most 30 s; one that runs out, fails or is cancelled ends only
its own event. A call given up still runs at Firebase, which neither stops nor orders its calls:
the next one waits for its end, at most 30 s more, and if that runs out too it is not made and
the marks stay. So a late delete cannot take a newer token's installation, and a clear never
overlooks a token still being made. A late answer is not used. Firebase's `onNewToken` is taken only
as a signal: the current token is asked for and given (Firebase answers from the phone unless it was
deleted meanwhile), or cleared at once when none is wanted. When the wait for an earlier call or a
repeated delete is over, the conditions are read again before a token is asked for.

What the app cannot delete, or not at once:

- Without a connection the deletion fails and is made again at the next start (a push that starts
  the process is one) or return to the foreground, not when the network comes back.
- Notifications blocked in Android's settings are noticed at the next start or return to the
  foreground.
- After an uninstall or "clear data" none of the app's code runs, and the next start counts as a
  new installation: the token and the ID stay at Google. Signing out of every account, or turning
  notifications off, before that deletes them.
- An installation ID whose registration reached Google while its answer did not reach the phone, or
  arrived only after the delete: Firebase sends a delete only for an installation it knows as
  registered. It stays when the person signs out before a later token request succeeded.

One contact with Google Play services is not push's and comes before any of this: AndroidX's emoji
support (`androidx.emoji2`, which Compose brings in; the merged manifest starts its
`EmojiCompatInitializer` from `androidx.startup.InitializationProvider`) asks the device's
emoji font provider for the current emoji font shortly after the first activity starts. Where
Google Play services are installed, that provider is theirs (`com.google.android.gms.fonts`).
It is a request inside the device to a system font provider, made by the AndroidX library in every
build, with none of the app's data in it. The app's own code and Firebase contact Google only as
described here.

**The pieces** (logic in `app/Push.kt` with JVM tests, Android in `push/`):

- `PushTokens`: the token is asked for when the core has started, the build is configured, the
  switch is on, an account is signed in (`PushAccounts`; `AppCore.watchState` reports each change),
  the system allows notifications (`areNotificationsEnabled`: the `POST_NOTIFICATIONS` permission
  from Android 13, the app's notifications not blocked before) and Google Play services are there
  (`PushPlatform.delivers`: the package is installed and enabled); at the start, at the first
  sign-in, when the restored accounts become known, when the switch is turned on or the permission
  given, at each return to the foreground and with Firebase's `onNewToken`; it goes to
  `setPushToken(FCM, token, <package name>)`. It is never logged, stored or kept in a state; every
  push log line has one of a few fixed forms (a counter, the note's kind, an exception's class, a
  notice's name), which the tests check.
- "Reply" and "Mark as read" (`app/NotificationActions.kt` with `NotificationActionsTest`; Android in
  `push/ActionIntents.kt` and `push/ActionReceiver.kt`, not exported): what the buttons act on
  (`PushAct`) stands in the notification's extras and belongs to all its lines. The receiver holds
  its broadcast (`goAsync`) for at most 9 s (`ActionRules.hold`; the process's start counts when it
  was for this press) and asks at the press, in
  one place, whether the phone is locked: a reply is refused then. Every press ends with one post
  (`PushPlatform.answer`) or with the notification's end; `PushCancels.acting` keeps a cancel back
  until then. `show` and `answer` take turns under one lock, and what was posted within the last
  second counts as listed (`JustPosted`). The notifications whose reply runs are noted as hashes (`replying` in the preferences
  `push`): the next start of the process ends their spinner. A text that went to the message field
  is put into a field that is open too (`Composer.append`, as the core puts it behind its draft). The rules: `docs/mobile.md`, Push
  notifications.
- The permission (Android 13 and later) is asked when the person turns the switch on, and once
  after a sign-in while the switch is on and it was never asked (`permission_asked` in the shared
  preferences `push`, set when an activity shows the system's dialog, so an ask made in a process
  with no activity waits for one). Refused, the settings say that
  notifications are blocked and offer the system's notification settings of the app.
- `PushService` (`FirebaseMessagingService`, not exported) hands a message's data to
  `AppCore.pushArrived`: it reads it at once with `pushNote`, which before the core's start answers
  from the config file; only when that throws, or the file names no account (`pushExpected`), it
  waits for the start and reads once more (until 15 s after the process began, one deadline for all
  its pushes, since Firebase hands over one at a time and gives each 20 s; not at all after a failed
  start). It shows it by `PushRules`: nothing for a room message while the app is in the foreground;
  one notification per room (tag `<account id>|<room id>`, id 0) and one per thread
  (`<account id>|<room id>|<thread id>`, its title the word and then the room's, "Thread · general", so a tap
  opens what every line is in; a reply whose thread id is not known stands with its room, as in the
  notifications an earlier version of the app left), whose messaging style keeps the
  last 8 lines, read back from the active notification, each dated with the time its message was
  sent (`RemoteMessage.sentTime`; now when it is 0 or in the future), in that order, and carrying
  the message's id in its extras, so that a push delivered twice adds no second line; the
  notification's own time is its newest line's, but at most 13 days back (`PushRules.shownTime`:
  Android 16 drops one older than 14 days without an error); title and text as plain text; an
  id-only push shows the account's name and "New message", an encrypted one without text "Encrypted
  message"; with more than one account that a push can be for (`PushCalls.several`, asked for each
  push from the same source as `pushNote`, so also before the core's start) the title begins with the
  account's name ("Work · general"), unless it is that name already (`PushRules.named`; a sub text
  would not be seen: Android 14 shows none for a messaging style, collapsed, opened or in the app's
  group). It stands before the name because Android cuts a title at its end and members choose the names of
  rooms and people (the word for a thread stands first for the same reason); it takes at most 16 characters, a longer one is cut in the middle, and an address
  (two accounts of one name) comes without its scheme and takes at most 20; each notification is marked
  private and carries a public version (the app's name and "New message"), which Android shows on a
  secured lock screen only when the person has chosen to
  hide sensitive content there in the system's notification settings (with the default, the lock
  screen shows the full title and text); channels "Messages" (high) and "Other" (default, for a
  plain note such as the server's test push), made when first needed. The app's log gets a counter
  and the note's kind (`push 2 shown (MESSAGE)`, written before the check for a message that has its
  line already) and a notice's name (`push notice MISSED shown`), never a title, text, name, id or
  token. The notification's tag holds these ids, and Android writes a notification's
  key, tag included, to its own events log when it is posted, tapped or cancelled; these ids are not
  secrets, and that log is not readable by other apps.
- The app posts no group and no summary: Android bundles them itself under the app's name, each with
  its title and last line ("Thread · general", "general"), Android 14 from the fourth on, Android 16
  already with three. The end of a long room name is
  cut, collapsed and in the bundle, where it also leaves no room for the message; the word for a
  thread stays (seen on both with a name of 62 letters). A tap on the closed bundle is Android's:
  on Android 16 it opened the app and took every notification in it away. Android shows at most 50 notifications of one app and drops
  further ones with a line in its own log only; threads count towards them.
- Two notices of the app's own (`PushNotice`, tags without an account, one of each kind at most):
  "New message" when the facade throws on reading a push, and "You may have missed messages" when
  Firebase dropped the messages it kept for the phone (`onDeletedMessages` →
  `AppCore.pushesDropped`). They hold nothing private and are shown whole on a locked phone. Both
  only with an account that a push can be for (`pushExpected`), the switch on, the terms accepted
  and the app in the background; a tap opens the app as it is, and coming to the foreground cancels
  them.
- A tap opens `MainActivity` with the action `io.github.sokolcloud.rustket.action.OPEN_PUSH` and
  the account, room and thread ids as extras (an immutable pending intent, request code 0; its
  data address `rustket-push:<SHA-256 of the tag in hex>` makes each room's and thread's intent its own,
  so two never share one, and names no id in Android's activity-start log). A tap is opened once: not again on a recreation or a restore, nor when
  Android replays it from Recents (`FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY`). `MainActivity` is
  exported, so `PushTap` checks the extras whoever sent them (each at most 255 bytes, no control
  characters, the account one of the app's, a thread only with its room); the room is opened by
  the list's normal path (`RoomRequest`, `listOnly`): a room the list lacks is not asked of the
  server. The tap waits for it at most 15 s (`AppCore.PUSH_ROOM_WAIT_MS`): the list is the one of
  before the app went away, and the first message of a new conversation names a room that only
  the resume's sync brings. Then the account's room list shows with "This room is not in your
  list".
- A room on screen (`RoomSession.visible`: resumed, focused, nothing over it, no thread either)
  cancels its notification and those of its threads; a thread on screen cancels its own alone, and
  the others go when Back shows the room. It counts once it has been there for half a second with no
  tapped notification on its way (`AppCore.onSeen`): the app comes back to the room it was left in
  before the tapped one opens. And only once the room shows what the server has (`AppCore.showsAll`:
  the account has caught up, the rows are no saved ones): without a connection the notification may be
  the only copy of its message. In two panes the room list stands beside a thread, never its room
  (`PushCancels`; also one posted a moment ago, which Android
  does not list yet); a room read elsewhere cancels the room's, never a thread's; an account's
  sign-out or removal cancels the account's; switching notifications off cancels all.
- A room read elsewhere cancels its notification (`app/ReadElsewhere.kt`, the rule and why in
  `docs/mobile.md`, Push notifications, Android; cases in `mobile/rules/read-elsewhere.json`):
  `AppCore` gives `PushCancels.readElsewhere` the rooms the list says were read, while the app is
  in the foreground and the account has caught up. When the newest push of a notification was sent
  stands in the notification's own extras (`PushRules.newest`), so a new process knows it; a call, a
  reply whose thread is not known and an id-only push have no such time and hold the notification. Showing
  and cancelling run one at a time, and `PushCancels` remembers what it just posted: Android's
  list of shown notifications lags a moment behind.
- A process started for a push opens no session: the core starts suspended
  (`Rustket.begin_suspended` before `start`) and the first activity's start resumes it
  (`ForegroundTracker` counts the process's first start as a move to the foreground).
- Settings, "Notifications": the switch (`AppSettings.notifications`, the config's
  `ui.desktop_notifications`), a line when the build cannot receive notifications, a line and a
  button when the system blocks them, and each signed-in account's `push` state in words; for
  `OFFICIAL_GATEWAY` the state's own line says that the server sends only to Rocket.Chat's
  official apps; in other states a separate note says it when `officialGateway` is true.

**Trying it on the emulator** (no Google services there): debug builds have
`push/PushFeedReceiver` (in `src/debug`, guarded by `android.permission.DUMP`, which only the
shell holds; it is not in the release build), which hands its string extras to the same path as
a delivered message. With the app signed in to the dev server and sent to the background:

```sh
adb shell "am broadcast -n io.github.sokolcloud.rustket/.push.PushFeedReceiver \
  --es ejson '{\"host\":\"http://10.0.2.2:3000\",\"rid\":\"<room id>\",\"type\":\"c\",\"messageId\":\"m1\",\"sender\":{\"_id\":\"u2\",\"username\":\"bob\",\"name\":\"Bob\"}}' \
  --es title general --es message 'Bob: hello'"
```

With `--el sent <ms>` it has the time Firebase would give it (Unix milliseconds; `$(date +%s000)`);
without one it never goes because its room was read elsewhere. Each message needs a `messageId` of its own: the same one again, while its line is shown, changes
nothing (which is how to try a push delivered twice).

A plain note (`--es title Test --es message Hello`, no `ejson`) is shown also in the
foreground. The `host` must be the server address of a signed-in account as the app stores it, or the
address that server names as its own (its `Site_Url`, once the account has synced; `docs/mobile.md`, The server's own
address).

**Not built:** fetching an id-only push's text, decrypting an encrypted room's push, per-account
switches, avatars in notifications, an app switch that hides the text in notifications (only the
system's lock-screen setting does).

## Terms of use

Google Play asks that a person accepts the app's terms before they can create content; the
desktop has done so since November. The terms' version and the public addresses live in the
core (`rustket_core::legal`, shared with the desktop); the facade says whether they are pending
and records the acceptance (`Rustket.terms_pending`, `accept_terms`, `legal_links`; docs/mobile.md,
Terms of use). The gate is the app's:

- **The screen.** `Screen.Terms` (`app/Navigation.kt`, `ScreenRules.decide`) comes after
  `Starting` and `StartFailed` and before every other screen, whatever the navigation or the
  accounts hold. `ui/TermsScreen.kt` draws it alone in the window (`TermsWindow`: its own
  `Scaffold` with the safe-drawing insets and the app's messages; no list, no bar with the
  workspaces, no account's sheet or dialog): the title (a heading), the introduction, four points
  with decorative icons, "Read the full terms of use" and "Privacy Policy" (the browser, at the
  facade's addresses), and "I agree" at the end of the form column (`ScreenColumn`, the form
  width, centred and scrolling). While the acceptance is saved the button is disabled and shows
  progress; a failed save shows a line and enables it again. No "Quit": Back leaves the app.
- **Suspended while pending.** `AppCore` reads `terms_pending()` when it is made (the facade's
  early read of the config, before the first decision about resuming) and again after an
  acceptance (`app/Terms.kt`, `TermsModel`). The core starts suspended (`begin_suspended`);
  `LifecycleDriver` resumes it at an activity's start only when `ResumeHold` allows (one hold
  for the terms and the age check, below)
  (`app/Lifecycle.kt`): while pending the start is held, the acceptance resumes it once if an
  activity is started, otherwise the next start does; every stop suspends as before. A
  signed-in account of an earlier version therefore neither connects nor shows the person online
  until they agree.
- **Nothing from outside.** The entries from outside the app are `MainActivity.takeLink` (a
  `VIEW` of a `rocketchat://` link) and `MainActivity.takeSignIn` (the link an Auth Tab ended
  with) → `AppCore.handleLink`, and `MainActivity.takePush` (a
  notification's tap) → `AppCore.openPush`, and `ShareActivity` → `AppCore.takeShare`. All ask
  `AppCore.fromOutside` first, which drops the entry while the terms are pending (the activity's
  intent is replaced either way, so nothing is kept: a link can carry a credential).
  `TermsGuardTest` names the entries and fails on a new intent filter, a new read of an intent's
  content or an entry that skips the check. Pushes that arrive keep showing: receiving is not
  gated, only the tap.
- **No Firebase and no permission prompt.** The push token's flow (`PushTokens.started`) starts
  only after the acceptance (`AppCore.launch`), so nothing asks Firebase for a token or deletes
  one before it; and the notification permission asked after a sign-in (`askAfterSignIn`, from an
  account's state turning signed in, a restored account of an earlier version included) waits for
  the acceptance too (`TermsPushTest`).
- **Strings.** The desktop's `legal.terms_*` where they fit the phone; the moderation, tools and
  privacy points and the save failure are `mobile.terms.*` (the app's own report labels, no
  hidden words, Firebase named).

The JVM tests run as a person who agreed: `HostLibrary.tempDirs()` writes an acceptance into the
config; the terms' own tests (`TermsCoreTest`, `TermsPushTest`) pass `acceptTerms = false`.

## Age check

Laws of some places (US states among them) make an app store share a person's age range with
apps, and make apps use it. Rustket is offered to people of 18 and over, so where Google Play must
share the range the app asks for it and stays closed for a person under 18. Google's Play Age
Signals library (`com.google.android.play:age-signals`) answers; `age/PlayAge.kt` is the only file
that names it, `app/Age.kt` holds the rules (`AgeModel`, no Android class).

- **Whom.** Only an installation from Google Play (the installing package is
  `com.android.vending`). The APK from GitHub or another store makes no call into the library.
  It is one build, without a flavour.
- **What is asked.** `getApplicableAgeFeatures` first, everywhere. Only when it names
  `MANDATORY_SHARING` the app goes on; elsewhere the app is open and nothing more is asked (Play
  would show the person a question). Then `requestAgeSignalsAccess`: "shared" leads to
  `checkAgeSignals`, "verification required" closes the app until the person has confirmed their
  age in Google Play, any other answer leaves it open. A range whose upper end is under 18
  (`ageUpper`) closes it; no upper end, or no range, leaves it open.
- **When.** When the app comes to the foreground for the first time in a process; at a later
  return when the app is closed, the last check failed or its answer is older than 24 hours; and
  with "Check again". One check runs at a time. A process without an activity (a push, the upload
  job) does not ask. Until the first answer the app works as always, except that the push token
  and the message about files cut off by the end of an earlier process wait for it, at most 10 s.
  If the app was ended before its token was deleted, a process without an activity (a push still
  arriving, which it may show) makes no new token: that waits for the next opening.
- **Failures** neither close nor open the app: the answer before stays. A call is waited for 15 s.
  Errors that Google calls retryable are tried again after 2 and 8 s, in the foreground only;
  others wait for the next return or "Check again".
- **Closed** means: `Screen.AgeClosed` (`ui/AgeScreen.kt`) is the only screen, before the terms
  too, with nothing over it; the core is suspended (`LifecycleDriver.closed`) until the app opens
  and, if they are pending, the terms are accepted; links and notification taps are dropped
  (`AppCore.fromOutside`); no upload job runs and an open sheet hands over no more files
  (`UploadKeeper.close`), while a file already accepted is not cancelled: it goes on as long as the
  system leaves the process alone, or waits in its room as failed, with Retry; one that the end of
  the process cut off is told of once the app is open; the device token is deleted and
  notifications go, as if the switch were off, which itself is not touched. Nobody is signed out;
  unsent messages, drafts, settings and what was open are there when the app opens again.
- **Not kept.** The answer is in memory only: not in preferences, the config, a saved state, the
  core, a log line or a `toString()`; so a new process asks again. The one log line says that the
  check failed and the name of Google's error constant.
- **Trying it out.** Google Play answers only an app it installed: use the internal test track or a
  licence tester's account. `AgeTest` and `AgeCoreTest` run the rules
  with answers of their own, `PlayAgeTest` the mapping with Google's `FakeAgeSignalsManager`,
  `AgeScreenTest` (instrumented) draws the two screens.
- **In Play Console** the app's age ranges stay at the defaults, which end one range at 17: with
  other ranges `ageUpper` could be 18 or more for a range that begins under 18, and the rule would
  not close the app. "Restrict Minor Access" is ticked there, so that Play itself does not offer
  the app to minors.

The library brings two activities of its own into the manifest (`AgeSharingConsentWrapperActivity`
and `PlayCoreDialogWrapperActivity`, neither exported) and no permission.

## Window sizes

The app runs upright on a phone, in landscape, in split-screen and on tablets and foldables.
What changes with the window is decided by `app/Layout.kt` (`LayoutRules`, pure, tested in
`LayoutTest`) from the window's size and the keyboard's height in dp, never from a size of the
content; the shell (`ui/AppShell`) measures the window once and hands it to the screens as
`LocalWindowLayout`. No screen reads the window itself (`containerSize`, the configuration's
screen size, `BoxWithConstraints` outside `ui/Common`, the keyboard's inset outside the shell
and the suggestions' popup: `LayoutTest` checks it); a bottom sheet, a window of its own, asks how far
it is from the window's sides (`sheetSides`).

- **The top bar in a short window** (`topBarShown`): while the keyboard is up and less than
  240 dp is left above it (a phone in landscape, a small split-screen window), a bar without a
  field gives way to the screen; the room list's search, the message search and search
  everywhere keep theirs (the field is the bar). Back closes the keyboard and the bar returns.
  The shell derives the answer as a Boolean, so the keyboard's animation recomposes the shell
  only when it flips.
- **The room's column** (`RoomColumn` in `ui/RoomScreen`, `roomColumn`): the composer may
  take the whole column, and inside it the field's row is served first, at its own height (it
  follows the font size; a long draft scrolls inside the field). Above the field the uploads
  keep their own bound and scroll inside it, and the bars (also send, quotes, the edit bar, the
  sending and error lines) scroll in what is left. The timeline gets what then remains only
  when that is at least a message row (48 dp), otherwise no height at all (never a sliver of a
  message); the connection strip, the unread bar and the typing slot show only while the
  timeline keeps a row beside them. So a very full composer hides the typing line and the
  unread bar, and under one row's height the messages too. In a phone in landscape with the
  keyboard up an edit or quote bar stays readable over the field and the messages return once
  it closes; a draft of several lines there takes the whole space above the keyboard, and the
  quote and edit bars are out of reach until the keyboard closes (the field is served first).
  In a tall window with room to spare this is the plain column it always was.
- **Two panes** (`twoPanes`, `listPaneDp`): a window at least 840 dp wide and 480 dp tall (a
  tablet in landscape, a large foldable or a desktop window at least 840 dp wide; not a tablet
  upright, not a phone in landscape)
  shows the room list on the start side, 36 % of the width between 320 and 400 dp, with its own
  bar and "+" button, a divider, and the screen on the other side, when the screen belongs
  beside the list: the list itself (then a quiet "Choose a conversation"), "Opening…" (a found
  row being opened), a room, a thread, the thread list, the room's search and the screens of
  its details (`besideList`). Every other screen (sign-in, add server, the account screens,
  search everywhere, the directory, "new", the viewer, the player, a message's text) takes the whole window. With
  a room beside the list, "Directory", "search messages in all rooms" and a kind of "new" open
  over the whole window and drop the room (`ScreenRules.fromList`); Back from them returns to
  two panes with the placeholder. The navigation does not change otherwise: Back from a room
  still closes it, and a rotation or a resize between one and two panes keeps the list's place
  (held by the shell) and the room's state (held by its session). The open room's row is marked
  in the list (`selectedRoom`); a tap on it does nothing while that room is the screen, and
  shows the room when a thread, its details or a search is over it (`rowTapOpens`). Whatever the
  list opens beside another screen (a row, a found row, "+", the directory, search everywhere,
  the account button) first asks that screen whether it may be left (`listOpensAsk`,
  `AppCore.holdsLeave`, the question Back asks: a changed message edit, unsaved room settings or
  profile, a new discussion with words) and opens nothing while it holds. After "Discard" the screen beside goes back as
  Back does and the tap has to be repeated; while a form saves, a tap in the list does nothing.
  The list pane's workspace switch asks the same when it picks another workspace, and a row or
  a found row, like "+", drops what was over the list (`ScreenRules.fromList`: the room and
  what is over it, and the directory, search everywhere or "new" form of that workspace it was
  opened over; another workspace's screens stay). "Add server" there asks too. Each pane takes
  its own side's system insets (the list consumes the end side, the screen the start side, so
  every bar inside pads only its own side); the keyboard pads both. The snackbar is the screen pane's (one host in both modes, so
  it never covers the list's "+") and stands above a room's composer or what is in its place (`ComposerEdge`,
  `SheetRules.noticeLift`); the sheets and the dialogs are the window's.
- **The list is visible** (`listVisible`): the list is on screen as the screen (one pane) or as
  the start pane (two). The list's "+" button and its sheets follow it: the preferences, "new",
  a room's long-press sheet and its Leave and Hide questions close whenever the list is not on
  screen (`listSheetsClose`), whatever took it away: the navigation, a window that became too
  narrow for two panes, an activity remade at another screen. The list's search bar takes Back
  only while nothing is over the list.
  `ScreenRules.listInFront` (the core asks the search's people and rooms again when the list
  comes back to the front) keeps meaning "nothing over the list".
- **"Video call" in the room's bar** (`callInBar`, `screenPaneDp`): shown where the room's name
  keeps 96 dp (times the font scale above 1.0) beside Back, the avatar and three actions (260 dp),
  in the width of the screen's own pane. Elsewhere the room's details have the entry.
- **Readable widths** (`Widths` in `ui/Common`, `sidePaddingDp`): forms 560 dp
  (`ScreenColumn`), lists 720 dp, the chat 840 dp, centred in their pane or window. A scrolling
  list is bounded by its content padding (`BoundedRows`), never by bounding the list itself, so
  a drag in the margin scrolls it; non-scrolling parts use `Modifier.boundedTo`. The room's
  timeline, composer, suggestions, typing line and unread bar use the chat width; the room list,
  the threads list, the details, members, files and message lists, the search results (in a
  room and everywhere) and the directory use the list width; the room's button to the newest
  message and its loading line sit in the chat's column. The room list ends with room for the
  "+" button while it is shown.
- **Form fields in a low window** (`Modifier.wholeInView` in `ui/Common`): a text field of a
  full-screen form keeps only its inner line in view by itself, which can leave an outlined
  field's label above the edge with the keyboard up; while it has the focus, this brings the
  whole field (label and supporting text) into view after the keyboard's travel, again when the
  keyboard opens or the window changes. On the server address, the sign-in fields (user name, password,
  two-factor code), the new room's name and topic and the room settings' text fields.

- **Android 8** (`OldAndroidRules`): the window's content takes the focus that the system would give the
  message field, with its keyboard, each time the window comes to the front; and while the keyboard is up with
  the three buttons at a side the bar is black, since the system then draws them white. From 9 on neither.
- **Bottom sheets** (`ui/Sheets`): the content of each has `sheetSides()` in place of
  `navigationBarsPadding()`. A sheet stands in the middle of the window, at most 640 dp wide: turned, it is
  clear of the three buttons and of the cut-out on a usual phone, and as wide as the window on a small one.
  Only what lies over the sheet is kept free (`SheetRules.side`); the bottom is Material's, and before Android 10 `sheetSides()` gives the
  three buttons there the sheet's colour as their ground. A sheet whose
  `confirmValueChange` may refuse to close has `SheetStays` for that time: under the back gesture Material
  draws the sheet smaller and does not take that back when the closing is refused. Its Back handler is on with the
  keyboard up too: Material's goes off while the sheet is dragged below its half, and the window's callback, made anew
  then, stood above the keyboard's, so that the Back meant for the keyboard closed the sheet with its text.
  So stay, over a typed text, the report's sheet, "Send files" and the four of secrets: the change of a password or
  an address and the encryption's reset, the account's deletion, the passphrase and its change
  (`SheetRules.closesByGesture`; what they are sending goes on without them, and then they close). Each has a button that closes it.
  The status sheet does not: nearly all in it is done with one tap, and a drag is how one leaves it.
- **What a screen saves** (`rememberSaveable`) goes by its place in the composition, and a `Scaffold`
  keeps its place's key as it was when it was made. The shell's frame is in a `key` of its own, so that
  this does not change with what stands above it (no account yet, then one): otherwise the first turn
  after a server was added would empty the user name typed at the sign-in.

A new screen: put its scrolling list in `BoundedRows(Widths.List)` (or its form in
`ScreenColumn`, its text fields with `wholeInView`), state no width of its own, read the window only through `LocalWindowLayout`,
and decide in `LayoutRules.besideList` whether it belongs beside the list (then `twoPanes`,
`listVisible`, `selectedRoom` and their tests cover it).

## Accessibility

For TalkBack, large fonts, a hardware keyboard and switches. The decisions are pure
(`app/Accessibility.kt`: `SpokenRules`, `FocusKeys`, `SubmitRules`; `AccessibilityTest`), what only
a composable shows is pinned by guards over the sources (`AccessibilityGuardTest`). The shared
helpers are in `ui/Common.kt`:

- One way per announcement, never both for the same thing. A text that is on screen and changes
  is a polite live region on the text itself (`ErrorLine`; its `spoken` is read in place of a line
  that does not say what it is about). What happens once and has no text of its own is said by
  `rememberSay()`, the only place that announces; `CredentialSheet.kt` and `Encryption.kt` may not
  use it. A screen reader whose own place goes starts again at the top of the screen and cuts off what is
  being said, so where the pressed control goes, or its answer stands elsewhere, the reader is sent on
  instead (`ReaderStop`, `readerAnswer`), and what it then reads is the announcement; one that stands there already is told the sentence (`takeOr`). It does nothing
  unless a reader explores by touch. Where what goes had the input focus, `takeSettled`: Android gives that
  focus to the screen's first control, and the reader would follow it there; it is held for a second, after a touch only
  against that (`SpokenRules.readerHeld`), so that a swipe or a touch of the next thing takes it on. A live region inside a merging node (a field's `supportingText`, a clickable) is silent:
  a field's error is the field's own (`Modifier.fieldError` on it, `FieldErrorLine` under it, one rule for
  every form: `SpokenRules.fieldError`). Found while the person types, it is said by the field
  ("Error: ..."), or announced where the phone speaks another language than the app (`sameVoice`). A refusal of what
  was sent is said by its line, in the app's language: the reader is sent to the line (`readerAnswer`), one swipe from
  the field, and the field itself is only marked invalid. The key of a `readerAnswer` is the try, not its text (`tries`):
  the same refusal again is read again. Nothing spoken is logged.
- TalkBack skips a live node that changes within about ten seconds of the last time it was said. A line that
  goes from "Searching…" to its result, or counts, is therefore not live but announced (`StatusBlock`, `SuggestBox`:
  the reader may stand on it), or another node for another text, `key(...)` around it (the call sheet's progress, the e-mailed code's line).
- What no node carries is read by the phone's own voice, whatever the app's language is: `rememberSay` gives its
  text a `LocaleSpan` (`inAppLanguage`). A pane's title is a plain string and cannot: the names of screens and
  sheets are read by the phone's voice, and a span on the event that tells them changes nothing (tried with TalkBack 14 and 16).
- The titles of the windows never change (the activity has the app's name, a sheet none): TalkBack 16 finds the
  reader's place again by the window's title and its pane's, and one that changed under a sheet lost the place. The name
  is the pane's alone (`namedPane`: a screen, a sheet, the terms). TalkBack forgets it with every change of the phone's
  windows, so it is told again when its window is back in front, and once the soft keyboard of the screen before has gone
  (the name was not said then; with TalkBack 14 it still is not, only "keyboard hidden"). Whether TalkBack finds the reader's place after a return depends on which of the two it hears
  first, some milliseconds apart: `ReaderReturn` keeps the place and puts the reader back there once, where TalkBack chose another
  (`SpokenRules.readerBack`), also the field that got its input focus back as a sheet closed over the soft keyboard. Not where a
  `ReaderStop` was asked for meanwhile, so what sends the reader to a field as a sheet closes must ask for one after the return
  (`takeReturned`: "Edit" in a message's menu, "Quote" pressed by a key), nor once a finger came to something in the window: TalkBack's own
  choice sends no hover event, an exploring finger does.
- A text field is named by its `label`; one that has only a placeholder gets
  `fieldHint(text, placeholder)`, which keeps the name once something is typed. Never a
  `contentDescription`: it would be read in place of the text.
- A field of several lines has `tabLeaves()`: Tab and Shift+Tab move the focus and never type a
  tab character. Ctrl+Tab is left to the field.
- `SubmitButton` keeps its place and the focus while its work runs: it stays enabled (Compose
  takes the focus from a disabled button), takes no tap, and says what runs.
- `keyScroll` scrolls a text with the arrow and page keys and lets the focus go on at the ends;
  `DialogText` has it, so every dialog's text can be read to its end by keyboard. It takes the
  keyboard's focus only, never a touch's, and only while there is something to scroll. Its ring, as
  the workspace title's, stands 4 dp outside of the text (`outset`), which moves nothing.
- Text that can be selected is a `Selectable`: no stop of the keyboard (it would show no ring), while
  a selection made by touch keeps the focus it took; the notices scroll with the keys then too.
- The keyboard's focus is drawn as a ring (`RustketTheme`). Material's never comes to a link, a mention
  or a hidden spoiler inside a text: each is styled by `focusedLink`, and `LinkedText` finds the one with
  the focus by that style and draws the ring around it, `onSurface` with a gap of `surface`, which is seen
  on every ground. A mention that opens something is underlined as a link is, and is not with the focus where it has a ground of its own.
  A hidden spoiler that is a link has no link's look (`runStyle`): the focus never changes its ground. No other place makes a `TextLinkStyles`. A chosen `FilterChip` shows a check
  (`chosenCheck`). `LoadingRing` and `LoadingBar` have words, for one that stands alone. The letter in an
  avatar is not read; the name beside it is, and the presence dot's words.
- A room's rows have a `zIndex` (`TimelineRules.rowOrder`): the list is laid out from the bottom, and
  in a tree with the newest row first TalkBack skips the rows after one with several stops inside. Any
  other `reverseLayout` list needs the same.
- A message's row is one stop (`MessageLine`): its description is the author, in a grouped row
  with the time (`SpokenRules.rowLabel`), then its texts are read. Stops of their own inside: the
  author's name, links, pictures, file cards, a quote that leads somewhere, "Show more", reaction chips, the
  thread's lines, Retry and Discard. The avatar is none: the name does the same. A collapsed row
  is not merged; its line is the stop. A block with a hidden spoiler is a button that says
  "Spoiler" in the spoiler's place and shows it; shown from there, it stays a stop with its text. The
  stops inside go from top to bottom (`isTraversalGroup`). "Quote" is said by a small node beside the text
  (`Barred`): a description on what holds a text is read in place of the text. Nothing inside a row may scroll for a screen
  reader, or its swipes never leave it: a wide code block is only its text (`clearAndSetSemantics`).
- The row takes the keyboard's focus in the keyboard's input mode only (`messageKeys`), so that a
  touch leaves the focus in the composer. Enter opens the message's menu while the row itself has
  the focus, the menu key also from a link inside (`MenuKeys`). Left and Right scroll a wide code
  block.
- What takes its own button away is said, and the keyboard goes on to the row: Retry, a hidden spoiler
  (what it hid is said), "Show message" and "Show more" (a screen reader goes to the message instead); after Discard to the composer, or to the next stop
  where there is none. A reaction given in the menu or the picker is said once the server took it.
- A card's download or sound that fails while it is on screen is said once (`SayFailure`,
  `FailureWatch`); an old failure that scrolls into view is not. Only for a try made on a card, and
  by that card alone when several show the file (`FailureVoices`: a message and its quote). What a
  tap does is `TapRules.label`; without an answer the card has no clickable: a disabled one still
  takes the press, and the row's long press would be lost. A sound's button stays while it
  downloads, with the ring in it, and when the sound cannot be played: it then says why and takes no
  press. Stopping what loads is said ("Cancelled."). The player's slider is one stop with semantics of its own
  (`clearAndSetSemantics`): with Material's thumb inside, its name is not read. They say where the keyboard's focus is, too.
- Every bottom sheet is named by `Modifier.sheetTitle(title)` on the sheet itself, where it takes the
  place of Material's "Bottom Sheet"; inside the sheet it would not be heard. The message's menu
  and the reaction picker open whole with a screen reader or the keyboard (`rememberWholeSheet`), half
  otherwise; every other sheet has no half.
- Every bottom sheet is an `AppSheet` (`Sheets.kt`), the one place that calls Material's: its height does not
  change while it is dragged (`SheetRules.fills`). One a little lower than the screen would otherwise grow under
  the status bar, and its animation would never end and take every tap.
- A list's search says how it ended (`OutcomeSay`: `SpokenRules.outcome`, `OutcomeWatch`): the
  screen's own "nothing found", how many were found, or that the first ones are shown; once for
  each text or filter the person changed, not when the list opens, for a further page or a pull.
  The room list's search, the directory and the thread list too (`OutcomeSayBy` where the rows are
  not always composed). The search of every room has its own status line instead, which also says when the lines
  under it are the previous search's.
- A field, a row or a button whose work runs is not disabled, or the keyboard loses its place: a
  button is a `SubmitButton`, a row takes no tap, a field is `readOnly` (or refuses the edit) and
  `fieldEnabled`: at a touch it is disabled, since a field that keeps the focus opens the soft
  keyboard again when the answer comes.
- TalkBack puts the app into the keyboard's input mode by itself, so that mode alone does not mean a keyboard. Under a
  reader a field is given the focus only as the answer to a press by a key of a real keyboard (`SubmitRules.fieldKeys`, `KeyPress`: Enter
  or Space within the last 15 seconds); `ComposerFocus` and `focusGoesOn(field = …)` send the reader itself there in any case. It
  is not read-only while its form is sent, only refuses the edit (`fieldReadOnly`): either would open
  the soft keyboard that was closed. A disabled field would send the reader to the top of the screen.
- Where a pressed button must go or be turned off, `focusGoesOn` on what stays around it gives the
  keyboard its next place: the composer's field after cancelling an edit or a quote, an upload's
  Retry, Discard or Cancel, "Mark as read" (a room without a field has no such place: there the focus
  is lost); the message field of "Send files" after a file taken out; the first field of the profile
  after "Discard changes"; the first of a room's actions when the one done is no longer offered; the
  emptied password, code or passphrase after a refusal. After a join it is the composer's field, at the
  sign-in's second step the code's. A screen reader puts the app into the keyboard's input mode too, and a
  text field given the focus unasked would open the soft keyboard: under a reader a field gets it only after
  a press by a key (`SubmitRules.fieldKeys`, `rememberFieldKeys`). The reader itself is sent to the field, or after a
  refusal to the line that says why (`focusGoesOn`'s `field`). "Marked as read" is said first.
- For a frame before `focusGoesOn` acts the focus stands on the screen's or the sheet's first control: Back, or the
  sheet's handle, which closes it. Where a second Enter there would lose something the person chose or typed, the
  focus goes at once: a file taken out of "Send files", the refused change of the password or the e-mail address (`FocusGoesAtOnce`).
- An upload refused at once on "Retry" is read, each time (`RoomSession.uploadTries`: it looks as before); one that was seen to run
  (after 0.15 s) and then fails, be it half a second later, is a live line, and the reader keeps its place: the field; one refused
  by a key within that 0.15 s, but not at once, is often not heard (the field's focus takes the reader);
  after a Retry that works and after Discard the reader is on the composer's field.
- Rows with buttons that can go (uploads, files to send, quotes) have a `key`: without it the next row
  moves under the focus, and a second Enter on Discard would discard it too.
- The buttons of "Send files" scroll with the rest in a low window while the keyboard's keys are in use,
  whether its bar is up or not: moving them would take the focus from the button Tab just came to.
- An action's row keeps its key when the opposite action takes its place (`DetailsRules.rowKey`).
- What a tap further down answers comes into view (`intoViewWhen`): the outcome of "Add users" (a
  screen reader is sent to it), a failure in a room's sheet. A refused room name stands under its field and
  above Save (`SettingsRules.aboveSave`), the line that is said.
- What a long press offers is also among the row's actions for a screen reader (a file's Save and
  Share).
- Tab in a room's timeline goes to the composer's field (where there is none, on past the list),
  Shift+Tab to what stands above the list (`timelineKeys`, `FocusGap`): from message to message
  the end would never come, since each edge loads older ones. Up and Down go between messages,
  Right into a message's parts and on, Left back. Up on the oldest message loaded asks for older ones
  and stays on it (`LoadMoreRules.upAsks`), in a thread on the oldest reply (`TimelineView.oldestLoaded`),
  not on its parent; at the start, or where the top holds "Retry" or "Load older
  messages", it goes on. These two put the focus on the oldest message before they go.
- Up, Down, Page Up and Page Down in the list stop a jump that still loads, as a finger does. "Jump to
  first unread" by a key goes into the list at once and is on the message when it comes there, as every
  jump that starts in the list, also where it ends at the oldest one (a screen reader is only sent to where
  it ends); "Jump to latest" goes on to the newest message, and a screen reader reads it (`called`).
- Ctrl+Enter sends from the composer and from the "Send files" sheet, and saves an edit
  (`ctrlEnter`); Enter alone is a new line. A press of the composer's button or its key does nothing for
  0.8 s after an edit began or ended or a failure was shown, nor ever for what stood there before
  (`ButtonRules`): a second tap on "Save" does not send the draft. After a send or a save by the button's key the field
  has the focus (`ComposerFocus`). A screen reader goes to the field too, also from "Cancel the edit" and
  "Remove the quote"; the soft keyboard stays closed.
- With suggestions on screen Down and Up choose a row (`SuggestRules.move`), Enter or Tab picks it;
  without a chosen row both keep their meaning. The list never takes the focus, nor
  does a row of it wear a ring but the chosen one. Its title is read with the number of rows once the list
  stood still for a second, also where the window has no room for the title (`SuggestRules.height`).
- What happens in an open room is said (`rememberSay`): how many messages arrived, never whose or
  what, at most every five seconds (`ArrivalsSaid`, kept by `ListMemory`); a message that was not
  sent, with the reason, or how many (`FailedSaid`, kept by the session; one that fails while the
  room is not visible is said on return); that older messages are
  loaded for a jump that takes over a second; the row a jump went to, where a screen reader cannot be sent to it; "Quote
  of …" when the menu's Quote closed; "Marked as read" when the bar goes after that tap.
- `FailedSaid` counts what is failed and not known as failed, since a send that fails offline may
  never be seen on its way. A retry that fails at once has the same content as before: the
  timeline's version at the retry's answer tells the new failure from the old.
- Every screen has a name, said when it opens: `paneTitle` on the pane (`Modifier.pane` in the
  shell, the terms' own window), from one table, `SpokenRules.paneTitle`. It is what the bar shows,
  or the screen's own sentence where the bar shows only the workspace (sign-in, account, restoring,
  failed). Two screens that can follow each other must not have the same one, or the second is silent; a
  name not known yet sets none. An error that is the title is not live too (`ErrorLine(live =
  false)`). The bars' titles are headings.
- Two panes are read one after the other (`isTraversalGroup`), and "New" before the room list, whose
  rows load without end (`traversalIndex`). Tab still comes to "New" after the rows: Shift+Tab from
  the first room goes round to it. A screen that takes another's place beside the list sends a screen
  reader whose place went to its Back (`BackButton`), not to the list; a row tapped in the list keeps it.
- The connection has one voice, `ConnectionSay` in the shell: "Connecting…", "Connection lost", a
  failure's sentence, and "Connected" only after one of them; each once it held as long as the strip
  waits (`ListRules.stripDelayMs`), never an attempt or a second. What was said is kept with the
  account (`ConnectionSaid`): a rotation, the background and automatic attempts repeat nothing. "Retry
  now" (`RetryButton`) says "Connecting…" at once, nothing while that try runs, and how it stands two
  seconds after its end, also when the state never changed. A loss is not said before its first repeat
  begins, whose begin starts the wait: most heal in it. The strip and the account screen have no live region.
- Back from a room by a key returns the focus to the room's row (`LastRoom`, `backRow`): one pane,
  the keyboard's input mode, a row on screen, once. Back from the viewer or the player returns a screen
  reader and the keyboard to the card that opened it (`LastMedia`, `readerBackFrom`), not to a quote that shows the
  same picture; from a picture gone on to, to its card, or where that is not on screen to the one it was opened from.
- A folded section's number and dot say how much is unread and what the colour means
  (`RowRules.badgeKindText`); a section says whether it is expanded.
- `Progress` is silent; `live` only where it takes the place of the button just tapped and no title
  says it (opening a room again). A live region over several texts
  merges them (`mergeDescendants`), or what are stops of their own inside it is not said. "Sign out" keeps its place and says "Signing out…".
- A notice with an action stays until it is dismissed for a screen reader or the keyboard's input mode
  (`SheetRules.noticeStays`).
- Sign-in: why a try failed stands directly above the button of the form it is about and comes into view
  (`LoginRules.errorAt`); the emptied password or code field has it too when it was what the server
  refused (`refusesField`). The browser panel sets a pane title; a screen reader goes to
  the two-factor one's, and to the form's when "Retry" brought the options. Each field has its
  autofill hint; a code is a one-time code, never a password (`codeHint`). The keyboard's Done and Go say what
  starts, since the focus is not on the button. "Add server": a screen reader goes to the site's name when it is found, or to the line that says it is there already.
- A secret's show button is a plain button whose name says what a tap does. When the background emptied
  secret fields, a line above the first one says so until the next letter (`ClearedLine`, where a screen reader goes on return; `cleared` in the three states).
  A new password with an e-mailed code asks for the code first (`CredentialRules.codeFirst`), so that
  fetching it from the mail app empties nothing typed. Only the last field's keyboard says Done; where
  the button is off for a rule not met, Done says so at the field.
- The status sheet says how a write ended under the control it was about (`StatusRules.saidAt`), above everything only
  when that is not on screen. Its date and time are Material's pickers (`PickerRules`): upright the
  calendar and the clock; in a window under 640 dp of height, which holds neither, the typed forms alone;
  with a keyboard (a screen reader is none), or from font scale 1.3 on, the time is typed at first, with
  Material's switch to the
  clock. A figure that is no time stays refused over a rotation (`PickedTime`). After them the keyboard and a screen reader are
  on the chip that opened them. A text that was set closes the sheet, and is then said
  (`OwnStatusModel.textSet`). A
  custom status shows its presence in words. "End-to-end encryption enabled" is a notice.
- A call's card is one stop: the state, how many joined and the names of the faces
  (`SpokenRules.callCard`). Its button is another and says which call, by who started it and when
  ("Join, Alice, 12:30"); the menu key on it opens the row's menu, and when it goes the keyboard goes to
  the row. The sheet that starts a call says "Loading…" only after "Retry", each step of a start once,
  and why there is no call as one text; "Start call" keeps the focus while it runs and in the second after a
  start that failed.
- The deletion's sheet: the texts above the field are one stop for the arrow keys (`keyScroll`). The
  last owner's warning is said once, whole. The keyboard goes from the field to these texts when they
  scroll, else to "Cancel", never to "Delete anyway", and back to the field. "Delete anyway" is read as
  disabled for its second, and its waking is not said. A screen reader's exploring is no touch; a
  double tap in the wait may arrive as one and starts the second again, once. While
  the sheet is open only the sheet says "Deleting your account…"; once it is closed the profile's
  line comes, is said and brought into view with its button (`intoViewWhen(settled = true)`: after the
  window has the focus back, which moves the screen).
- Two buttons side by side at the end of a form are `TwoButtons` (halves at scale 1, wrapped above) or a `FlowRow`.
- The viewer's picture says its zoom and has actions for the zoom and for each side with more of the
  picture (`ZoomRules.move`); with a keyboard + and − zoom, the arrows move a zoomed picture (otherwise
  left and right go to the picture before and after it, which actions do for a screen reader), Enter shows and hides the bar. The original replaces the thumbnail in the same node, which
  keeps the focus. After "Retry" a screen reader goes to the next failure. An animation starts by itself only while the system's
  animations are on, and the bar has a pause button for it. The video says the file's name.
- At a font scale above 1 names get two lines (`nameLines`) and a line's parts wrap
  (`WrappingLine`); at 1 nothing moves (`LargeFont`). From 1.5 on a room's name has two lines in the
  list and its time stands beside the preview; the strip's button goes under its sentence. A small sign beside a text is sized in sp
  (`fontDp`). No text has the `outline` colour.

## App structure

- `RustketApp` calls `NativeBridge.initTls(applicationContext)` (plain JNI, needed by
  rustls-platform-verifier before any TLS), routes Rust logs to logcat (`AndroidLogSink`:
  Debug in debug builds, Warn in release), and creates the process-wide `Rustket` with
  `KeystoreSecretStore` and the directories `files/config`, `files/data` and `cache/rustket`
  (the system's cache: it may clear it, Settings counts it as cache, and the file provider
  serves the downloads and the copies of files being sent, `rustket/outgoing`, from it; the
  `no_backup/cache` of earlier builds is removed at start).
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
  browser logins, and draws `ui/AppShell`. A browser login opens in an Auth Tab
  (`AuthTabIntent`, redirect scheme `rocketchat`) of the user's default browser when that one says
  it has them (`CustomTabsClient.isAuthTabSupported`; the default browser is asked for with a full
  address, not with `CustomTabsClient.getPackageName`, whose `http://` other apps can answer too):
  the browser hands the return to the activity alone, as the tab's result, and its link goes to
  `handleUrl` like any other. A tab the user closes ends nothing: the login waits, and "Open
  browser again" stays. A double tap opens one tab. In another browser, and on Android 8 to 11 also
  when another app opens every web address,
  the login opens in a Custom Tab and returns as an intent, which another app that takes
  `rocketchat://` links can receive (`docs/mobile.md`, Open items). Only `http` and `https`
  addresses are opened. The activity has an empty `taskAffinity`, so that no other app's screen is
  placed in its task; the system then no longer replaces the card of an ended task in Recents, so
  `onCreate` removes the app's other tasks, and an activity another app started for a result goes on
  in the app's own task. The screen follows from the state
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
  section open; before the first load, with no saved rooms, it shows the progress bar and not that
  nothing matches (`ListRules.knowsRooms`); folded sections per account and user for the life of the process; the room-list
  settings in a bottom sheet (`set_room_list_prefs`). Avatars and message pictures come through
  `Account.fetch_asset` only (one `PictureLoader` in `app/Pictures.kt`:
  per-account memory cache bounded in bytes (an eighth of the heap, at most 64 MiB), one download
  per image, cancelled when nothing waits, dropped at sign-out; an avatar's failure is paused, a
  message picture's is tried again only on a tap or when the account reconnects; while the app's
  screens are hidden only avatars stay, at most 8 MiB for all accounts, so that a list has its faces at
  once afterwards and no message picture, an encrypted room's least of all, waits in the cache; what is on
  the screen its view holds; the cache is emptied when the system asks for memory, `onTrimMemory`). The answer's
  `content_type` decides the decoder (`PictureRoutes`): SVG is never decoded, an unknown type only by
  the raster decoder; Android decodes PNG, JPEG, GIF, WebP, HEIF, AVIF and BMP, sampled down to the size
  drawn. Anything else (a raw photo, an icon) is the file it is, an avatar its letter, and no decoder sees it.
  Before the system's decoder sees a picture, be it only for its size, its header is read
  (`PictureHeader`, by the bytes): a picture the system
  reads a few rows at a time is shown up to 100 million pixels (a plain PNG, a WebP with loss and
  without transparency: every pixel is unpacked) or 400 million (a plain
  JPEG, shrunk while it is read); one that needs its whole frame in memory (a GIF, an interlaced
  PNG, a progressive JPEG, any other WebP, a HEIF, an AVIF, a BMP) only when that fits the
  heap the system gives the app, at least 64 and at most 256 MiB (`PictureFrames.limit`), else it is
  the file it is. The texts and the colour profile of a PNG, and those of the picture inside it, count
  besides, at the most they can unpack to, wherever in the file they stand: the system's library keeps them
  unpacked from the reading of the header on. Nor is a PNG decoded with a chunk over 2 MiB that is not
  pixels (4 MiB for its gain map), which that library collects in time that grows with the square of its length.
  A picture inside the picture counts as well, for the system opens it: the gain map of an HDR photo or
  screenshot (a JPEG's from Android 14 on; from 16 on a PNG's `gdAT` chunk, a HEIF's and an AVIF's too). The system shrinks it
  only by as much as the outer one, so one with more pixels than that counts four bytes a pixel; an honest one
  is never larger. One of a 16-bit PNG counts eight, as such a PNG itself does in the cache; the viewer keeps its
  bitmap under the 100 MiB the system draws. The XMP texts of a JPEG, which the system reads into a tree from Android 14 on,
  count 256 bytes for each element and attribute (each `<` and `=`) and twice the length a longer text claims, all of it twice when the file has a
  list of pictures. For a HEIF or AVIF the sizes in its boxes are read, those of composed pictures included, and what its
  lists take: each item, for each whose bytes are in the `idat` box a copy of that box, and for each byte that says who has
  which property a copy of the longest properties (Android 16). A picture whose frame fills the limit may take 8 MiB more for its lists. What the
  header check cannot follow is refused: a JPEG whose gain map is cut into `HDR_GAIN_MAP` segments, one that claims a
  longer text than the file, has a text with a declaration (`<!`) or lists more than 16 pictures, a HEIF or AVIF with more than 10,000 items in a list, a
  composed picture whose size is not in one piece. Large ones are decoded one at a time (`heavy`) and no other
  picture waits for them. At most 12 pictures (one of up to 256 KiB does not count) with 32 MiB, two large ones among them, keep their bytes while they are decoded
  or wait for it (`PictureQueue`); the others are downloaded again at their turn. A letter waits for none of them.
  The decoding itself runs in the process `:pictures` (`decoder/`, The picture process).
  Rocket.Chat's default letter avatars are read for their colour and letter, `LetterAvatars`, and
  drawn by the app; an empty avatar address draws the placeholder without a download. A
  `rocketchat://room` link opens its room by id, or by the path's room name against the rows'
  `room_name`, only those of the path's kind and never by their shown name, as the desktop does; once the facade says the list is
  loaded (`RoomListSnapshot.loaded`, which also tells "loading" from "no rooms") a room it lacks
  is opened through `open_target` (Finding and starting conversations). A folded section's header shows the facade's mark (`RoomSection.folded`).
- The room (`ui/RoomScreen`, `ui/MessageRow`): one `RoomSession` per room screen in `AppCore`
  (`app/RoomSession`: the `Room` handle opened once the account's list knows the room and
  detached when the screen is left for good, so a rotation keeps it), its timeline turned into
  list lines off the main thread (`app/Timeline`: grouping as the desktop, day separators, the
  unread divider, the top line), rich text to styled runs (`app/Rich`), each row's body and
  attachments to a model with bounded texts (`app/Attachments`: `MessageModels`, kept per row
  revision; `TextBudget` counts characters, blocks, line breaks and what is tapped or formatted in a text: about
  300 lines, or 300 links, of a body). A
  text cut there ends with "Show more" (`RoomSession.showMore`, forgotten with the timeline), which
  draws up to four times as much and goes on from where the text was cut (`CutPlace`: the list keeps a
  row's lower edge); what is still left out is said under the same text, as the core's cut is. The bars of quotes, cards and previews are painted behind the text
  (`Modifier.bars`), never measured: no `IntrinsicSize` in a row (`RowTextsTest`). Attachments (`ui/Attachments`): a picture in a place reserved from its claimed size
  (`ImageBox`, as the desktop's `fit_size`), so nothing moves when it arrives; an SVG, a non-image
  answer or one Android cannot decode (or runs out of memory) shows as a file in that place, a failed download says so and
  a tap retries (an answer that cannot be shown, too large for the facade or not a picture, shows
  the file there instead, without a retry), and a tap on a picture opens the viewer (Pictures and
  files); a file card with its kind's mark, name, size in the user's units and extension; a
  quote with author, time, text and its own attachments, tappable when it names a message (shown
  where it lives: Showing a message); an integration's card and a link preview with their link through the safe path; a
  removed file as one quiet line. The top bar's search opens the room's message search (Searching
  a room), beside it "Video call" where there is one (Video calls; a joined call's address is held
  by `AppCore.callOpen` until the resumed activity takes it), its title the room's details (Room details: `app/RoomDetails`, `app/Panels`,
  `app/People`; `ui/RoomDetails`, `ui/People`; its administration: `app/Admin`, `app/Settings`,
  `ui/Admin`, `ui/Settings`), and a tap on a message's author or a `@user`
  mention the person's card. Reactions show custom emoji as pictures (an empty place of the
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
  from layouts made while visible and while the list rests or has gone slowly under a finger for
  0.15 s (`VisibleRows`, `ShownReporter`, `SettledRule`, which judges each frame); where the list
  passed messages that nobody saw, a room begins a new viewing first (`ReportGap`), so that the facade
  does not take them for seen, and while the facade asks the server nothing is reported until it
  has the answer. Each is reported with the `viewing` of the snapshot the list was drawn from; when the view
  drawn has another one (shown again, a reconnect, a new first unread message, the first page in place of saved
  rows), all rows on screen are reported again, and nothing else asks for that; a jump to the bottom (the button, an own message sent while scrolled up) starts a
  new viewing, so the rows it passed over are never counted as seen; reaching the top loads older
  messages once per reach (`PagingTrigger`); the unread bar (`UnreadBarRules`) shows under the
  facade's `OlderMessages`, and under `FirstUnread` while the row of `first_unread_id` is neither on
  screen nor below the view (the button to the bottom counts it), never while the first page loads;
  under `CatchingUp` and `AskingServer` a bar not on screen yet shows after a second, or four while
  the facade asks the server, so that an incoming message does not flash it, and a bar on screen
  stays (a reconnect makes the room catch up). Its inputs travel inside the published `TimelineView`
  (`waitedLong`, `firstBelow`, `firstShown`), so that no frame mixes two states. It is one quiet row
  (`UnreadBarLine`; `UnreadBarScreenTest` measures it): its words, the count or "Jump to first unread",
  are the button that jumps (to the facade's `first_unread_id`, paging back while the state is
  `OlderMessages`; no button where it cannot), and two ticks at the end mark the room read (without
  threads, as the desktop's bar). The composer
  (`app/Composer`): the field empties when a send starts and stays editable, one send at a time, a
  refused send puts its text back with the reason (kept until the text changes or the next send;
  each `Refusal` has its own sentence; a slash command runs with `run_command`, Input helpers
  above), with the suggestions above it (`app/Suggest`, `ui/Suggestions`). Acting
  on a message (`app/Actions`: `MessageActions`, `MenuRules`, `QuickRules`; `ui/MessageActions`): a
  long press opens the message's menu as a sheet, at once, and fills it with what
  `Room.message_actions` lists, asked again each time, in the facade's order (the desktop's) plus
  "Copy text" where the desktop's menu has it and "Select text…" right after it; nothing in it takes a tap until the answer is in and a
  moment has passed, and `MessageGone` closes it with its sentence. A row the facade lists nothing
  for (on its way, failed, only on this device, a system or removed message) has only those
  two (or no menu, without a text). When `React` is listed the sheet starts with Rocket.Chat's mobile app's six default
  reactions (a given one is marked and its tap removes it, by its key) and "Add reaction", a small
  picker of about a hundred common emoji in the desktop's groups. A reaction chip (48 dp to touch)
  sets or removes the user's reaction where `RoomHeader.can_react` allows it, by the chip's key; it
  shows busy until the call answers and takes no second tap meanwhile, and nothing changes before the
  timeline does. A long press on a chip, the "+N" after them and "Who reacted" open a read-only sheet
  of `who_reacted` (a copy taken when it opens). "Edit" puts the message's `edit_source` into the
  composer under an "Editing message" bar with cancel, and the field takes the focus; by touch the soft
  keyboard comes up, also when it was put away while the field kept the focus, and for "Edit" on the
  message being edited already, whose typed text stays (`Editing.begun`; asked for once the menu's
  window is gone; not with keys, nor under a screen reader); the draft and a reply being composed wait
  aside and come back when the edit is saved or cancelled (the room list's draft is never the edited
  text); the send button saves (`edit`), the field is read-only while it saves, a refusal keeps the
  text with its sentence, and an emptied text asks whether to delete the message instead. A save names
  the text the edit began with: changed elsewhere since, it says so, and the next save replaces that
  text. The edit is kept across a rotation, the background and a process death (whole, or not at all
  when it is longer than the saved state carries; the text it began with where both fit: without it a
  changed edit says "changed elsewhere" at once when it is back, since its save replaces whatever is there); back drops
  it, asking first when the text was changed (not while it
  saves, and the bar's cancel waits for the save too); a changed edit left another way (a link, a
  notification) waits in the room until it is opened again.
  "Delete" asks with the desktop's words and shows busy until the answer; a refusal stays in the
  dialog. "Pin", "Star" and their opposites call `pin_message` and `star_message`: nothing shows
  before the server took it (the rows have no such mark: the menu's entry turns), a refusal is said.
  "Mark unread" sends `mark_unread` and goes back to the room list at once (beside the list, the room
  closes: `ScreenRules.markedUnread`); a failure is said on the screen shown by then, with the action's
  and the room's name. "Forward" opens a
  page over the room or thread (`Screen.Pick`, `app/PickRoom`, `ui/PickRoom`) once `forward_message`
  took the message: the search field on top with the keyboard open, the user's rooms before anything is
  typed, then those that match and the people under their title (`Account.forward_targets`; without a
  connection the rooms known here, and "Could not ask the server" with Retry). The room picked opens over
  the message's own, to which Back returns, through `open_target_for`, so that one that takes nothing any
  more says so; its composer then holds the message as a quote with its room (`QuoteDraft.rid`), beside
  what was typed there, and sends it with words or without. The page takes the rooms it offers from its
  caller (`OpenPick.rooms`). Neither it nor a forwarded message in a composer is in the saved state: the
  core forgets with the process what was chosen. It forgets it with the session, too: when one ends, also by
  the server, the forwarded messages leave the composers (`Composer.dropForwarded`), the words typed stay. "Report" and "Report user" (the facade's `Report`, `ReportUser`, after following and
  before "Delete") open the report sheet for the message or its author, on the handle of the
  timeline the row was shown in (the room's or the thread's; Reports and blocks below). "Copy link" copies `message_link`, "Copy text" the row's whole text; below Android 13 the
  app confirms a copy, from 13 on the system does. "Select text…" opens the same text (`CopyRules.text`) on
  a page of its own over the room or thread (`Screen.SelectText`, `app/SelectText`, `ui/SelectTextScreen`),
  with "This message is too long…" under it, not selectable, where the core cut it. It is the platform's
  `TextView` with `setTextIsSelectable`, not Compose's `SelectionContainer`: Compose's bar has no "Share"
  (other apps' entries, "Translate", need the manifest's query for `PROCESS_TEXT`).
  Nothing in it can be tapped; the bar's "Copy" is the page's own, so that a decrypted message's is
  marked sensitive. A copy the system's clipboard refuses (more than it takes) is said, there and by "Copy
  text" (`ClipboardRules.refused`). The view gets the text as it is, on the main thread: with a
  `PrecomputedText` Android 16 selects another word than the one pressed (`SelectTextScreenTest`, which also
  measures a page of 256 KiB). A text of over 10,000 lines, with a run of over 20,000 characters without a
  space, or with over 30,000 to shape (emoji, symbols, the scripts Roboto has no letters for; a change of
  the font, a tab and a direction mark count three each, an ideograph nothing else), ends there with the
  same line under it (`SelectRules`: the platform would lay it out or draw it for seconds on the main
  thread, or run out of memory). The page keeps the text it was opened with (`OpenText`) when the
  message changes, and goes with the message (`TextWatch`: gone from the rows it stood among, or from a
  first page that reaches back past it), the room, the thread and the sign-in. It takes the room's place
  on screen, so nothing of the room is reported as seen; a rotation
  keeps the page and its place, a process death brings the room back (only the place is ever saved).
  Arrows and Page Up/Down scroll it, and Back returns a screen reader or the keyboard to the message. Every action runs in the room's session: an answer
  after the room was left says nothing. "Quote" (the facade's `Quote`): the composer shows each quote's author and the start of its text with a
  cancel button (at most 20 per reply, the bars scroll in a bounded place), the quotes go with the
  next send (`SendOptions.quoting`; a quote of a message above the loaded pages first loads older
  pages, since the facade quotes only rows of its timeline, while the composer says that it waits),
  come back when it is refused, and are
  kept as the text is,
  the text kept per room and user while the process lives and for the room on screen in the
  activity's saved state; the core's draft follows the field (`Room.set_draft`, the room list's
  draft mark, in whose place "Not sent" or "Waiting to be sent" stands while
  `RoomRow.unsent` says so: `RowRules.typedMark`) when typing pauses (half a second), when the room is hidden or left and at once when
  the field empties, and fills an empty field when the room opens. What is unsent outlives the
  process (`Rustket.setKeepUnsent` with everything, in `RustketApp`, before the start; `docs/mobile.md`, What
  is unsent): a message that waited comes back waiting and goes out by itself, one that had failed as a
  failed row with its retry and "Delete" ("may have been sent"
  where `MessageRow.maybe_sent` says so), a draft from the core. Between the core's draft and the
  saved state's (`Composer.kept`): what was typed since wins, then the core's when it had been told
  of the saved text and holds it whole, else the saved text (being told is not being on the disk).
  A message that is sent by itself (`Delivery.Waiting`; `docs/mobile.md`, Sent by itself) says what it
  waits for in grey with a clock, with "Send now" and "Discard" (`RowTexts.failed`, `sendButton`), and in an
  encrypted room that it is lost when the app is closed (`MessageRow.lost_with_app`); a screen
  reader hears of it once (`FailedSaid`), and again when it failed for good.
  A command is told to the core before it is sent; its draft ends when the command starts, not with
  its answer, and one that fails is the draft again (the facade, also once the room is left). The saved state names the user, and comes back only to
  that one. A draft's quotes and a text over 32,000 characters are in the saved state only (the
  text cut there), so for the room on screen only. When the server ends a session, the sign-in
  screen says how many unsent messages and drafts went with it (`LoginRules.lost`), without the
  drafts this process still holds for the same user. The account screen shows the
  user (the own avatar with its presence dot, name, `@username`, the status and its text,
  "Clears …"; the room list's top bar shows the same avatar), "Edit profile" (below), "Settings" (below) and "Set a status", which opens the
  status sheet (`ui/StatusSheet`, `app/OwnStatus`: `StatusRules`, `OwnStatusModel`; docs/mobile.md,
  "Own status"): the presences and custom statuses the facade offers, the text with the recent
  ones, "Clear after" where the server clears statuses, "Keep this status" while there is an
  expiry; one write at a time, each a tap of the user, never repeated by the app, and an answer
  not known kept on screen as "may have been set" (the sheet stays open after a status pick and
  closes after a text was set; it lives in memory only, a process death brings it back closed);
  then the server's version (`AccountInfo.server_version`), the connection, sign-out and removing
  the workspace (both after the encryption ask: End-to-end encryption, above), and the row of the
  account's end-to-end encryption. "Edit profile" opens the own profile (`ui/ProfileScreen`, `app/Profile`:
  `ProfileRules`, `ProfileModel`; docs/mobile.md, "Own profile"), a screen over the account
  screen (`NavState.profile`, saved over a process death without the edits, which live in memory
  only): the avatar with "Choose a picture" (the system's photo picker; the picture is copied
  into `outgoing/avatar-<random>` never past `avatar.max_bytes`, sent as picked but for its place, and its copy
  deleted when the call answered, or at the next start after a process death) and "Use default";
  name, nickname and bio as the facade gives them (an input, disabled when locked, read-only when
  cut), the facade's `check_profile` under each field as the user types; the user name and the
  e-mail shown; Save (one `save_profile` with the touched fields) and Discard; Back with changes
  asks first. One write at a time, never repeated by the app; an answer after leaving is a
  snackbar. Where the password cannot be changed the screen says why: switched off on the server,
  or, for a person without a password on the server (another service, LDAP), that it keeps none
  (`CredentialRules.lockedText`).
- Deleting the own account (docs/mobile.md, "Deleting the own account"; Google Play asks for it in
  the app): the last part of the profile screen, "Delete my account". Where the server does not
  allow it (`OwnProfile.deletion.allowed`) the part stays, without a button, and says to ask the
  workspace's administrators. "Delete my account…" opens a sheet (`ui/DeleteAccountSheet`,
  `app/DeleteAccount`: `DeleteRules`, `DeleteModel`) by the credentials sheet's rules for a secret: a secure window, the
  typed text in the model only (kept over a rotation, gone with the sheet or the process), a
  password emptied (a line says so) and hidden again in the background. One field: the current password, or the
  user name of a person without a password; only the buttons delete, the keyboard's "Done" closes
  the keyboard. One call per tap, in the profile screen's one write slot
  (`ProfileWrite.DELETE`), never repeated by the app. Under its title the sheet names the server
  and the user, in every state. The last owner of rooms reads which rooms another member takes
  over and which are removed, each list with its own "and 5 more" (a room without a name to show
  is counted; when the server named no room at all, a line says that each gets another owner or is
  deleted), in place of the field. "Delete anyway" is a button of its own, off for the first
  second (`ConfirmGate`, as "Sign in as …?"), so that a second tap on "Delete account" never
  agrees to a warning not yet read (`DeleteModel.submit` also refuses a tap that does not fit the
  sheet), and not where "Delete account" was, for a person who goes on tapping; a touch there
  while it is off starts its wait again, and the sheet scrolls back to its start with the warning
  (at a large font it is longer than the screen, and the two buttons can meet); it sends the same
  text again with `relinquish`, "Cancel" goes back to the emptied field.
  After a trip to the background the warning goes and the server is asked again; a password is
  typed again. A wrong password
  (emptied) or user name (kept; one that differs only in letter case or by spaces around it is
  sent as the server spells it) is said at the field and the profile read again; when the profile
  names the other text (the user's own record arrived under the open sheet), the field changes to
  it, empty; an outcome that is not known (`Network`,
  `Timeout`, `Server`, `Internal`, `Tls`, also `Unauthorized`) says so, and that the person is
  signed out shortly if the account was deleted; a server that stopped allowing it says so and the profile is read
  again. Closing the sheet does not stop the call: a failure is then a notice, which
  names the workspace (another may be on screen), and the profile screen says "Deleting your
  account…" above its button meanwhile, in view, and the button takes no tap. After a deletion the
  account is signed out, its screens and drafts are gone, the server stays in the list, and its
  login screen says "Your account was deleted" in place of any sign-out reason until somebody
  signs in (`AccountEntry.deleted`); a notice says it only where that screen is not in front. While
  the deletion's answer is awaited that screen says "Deleting your account…" instead of a sign-out
  reason. When the outcome is not known and the server ends the session, before or after it, the
  screen says both in one line (`AccountEntry.deletionUnsure`, until a sign-in or a confirmed
  deletion: a later wrong password or last-owner answer does not end it, since the server removes
  the user last, after the rooms' files; a resume is no sign-in, and a call that ends after a later
  sign-in leaves no doubt on that session). When an outcome that is not known comes after the
  sign-out (the person's own, or the server's with another workspace on screen), a notice says that
  the account was deleted if signing in no longer works. "The room was closed because you were
  signed out" is not said beside any of these.
- The app's settings (`ui/AppSettingsScreen`, `app/AppSettings`: `ThemeRules`,
  `LanguageRules`, `ClockRules`, `AppSettingsModel`; docs/mobile.md, "App settings") are one
  screen over the account screen (`NavState.appSettings`, saved over a process death; Back
  returns to the account screen), shared by every account: Appearance (mode, language, time
  format), the room list's choices (the view sheet's, one composable `RoomListChoices` in both
  places), the rule for marking rooms read (`mark_read_on_open`, shared by every account and the
  desktop), and About (the privacy policy, opened through the safe path, the third-party
  notices, the diagnostics in debug builds, the build line). Theme, language and clock live only
  in the core's config: `AppCore` reads `app_settings()` once at application start, before
  `start` has answered, and keeps them in one flow; a change shows at once and is written with
  `set_app_settings` once the core has started (a change made before is written then). The theme
  follows `ThemeRules.dark` (mode against the system's), with the system bars' icons and the
  window's background set to match (`MainActivity.applyLook`, again on a change). A language
  other than "System" is put over the system's in `MainActivity.attachBaseContext` (the
  activity's configuration, so strings, plurals, the text resolver and the date formats follow);
  a change makes the activity again (`recreate`, the navigation is the core's); no
  `AppCompatDelegate` locales and no per-app language page of the system (a second store), and
  app bundles keep every language (`bundle.language.enableSplit = false`). The clock is one
  `CompositionLocal`, `LocalIs24` (`ui/Theme.kt`, `ProvideClock`): `ClockRules.is24` of the
  setting and the device's switch, which is watched while the app runs; every time on screen
  takes it (the room's and the list's formats, the user card's local time, the login code's
  expiry, the invite link's date, the status sheet's time picker). The accent is the brand blue, a shade darker so that it reads as text (`#1059CB`; `#ADC6FF`
  on `#002E69` in the dark scheme). A room archived while open stays
  on screen with its composer's line.
- Saved data (`docs/mobile.md`, Offline cache): the facade shows the room list and a room's
  recent messages from the device before the server answers; the app only shows it. The strip
  (`ui/ConnectionStrip`, rules in `ListRules.strip` and `SavedText`) is drawn above the room list
  and, only while it has a saved line, above a room or thread: with `AccountSnapshot.saved_data`
  set (or a timeline's `saved_rows` while the account is not online), "Showing saved data while
  connecting…" replaces the connecting line (also online while the first load runs, after the
  same two-second pause as a connection being made, so that a cold start with a network does not
  flash it), and under a reconnect, no network, a failure or a suspension "Showing saved data"
  goes below the connection's line (the time it was saved: time of day today, else date and
  time; none when the facade gives none). A lost connection's detail has the room of the longest
  countdown (`StatusLine.detailRoom`) and its sentence, at the first attempt, that of the one
  with the reason (`StatusLine.textRoom`), so the strip has one height from try to try; the shorter sentence stands in the
  middle of that room together with its detail, since an empty line between the two looks like a hole. While `saved_rows` is set the room shows the saved rows
  instead of the first page's spinner (`TimelineRules.loadingFirst`; the top line loads, then
  fails with retry offline) and no unread bar; the first page comes with another `viewing`, so the
  rows on screen are reported again (the facade ignored the reports meanwhile). Nothing
  is sent, marked or retried because data is saved: every write stays a tap and fails as usual
  while the server cannot be reached.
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
