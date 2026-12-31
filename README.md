# Rustket

[![CI](https://github.com/sokolcloud/rustket/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/sokolcloud/rustket/actions/workflows/ci.yml)
[![Release](https://github.com/sokolcloud/rustket/actions/workflows/release.yml/badge.svg)](https://github.com/sokolcloud/rustket/actions/workflows/release.yml)
[![Latest release](https://img.shields.io/github/v/release/sokolcloud/rustket)](https://github.com/sokolcloud/rustket/releases/latest)
[![Android app on Google Play](https://img.shields.io/badge/Google%20Play-Android%20app-3ddc84)](https://play.google.com/store/apps/details?id=io.github.sokolcloud.rustket)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

A native Rocket.Chat desktop client in Rust ([iced](https://iced.rs) 0.14). There is
no Electron and no embedded web view: rooms, threads, end-to-end encryption, apps
(UIKit), omnichannel, teams and administration are rendered natively. Browser
sign-in (OAuth, OpenID, SAML, CAS) and video calls open in the default browser
and come back through `rocketchat://` links.

Tested against Rocket.Chat 8.9. Linux is the primary platform.

Rustket for Android, a native app on the same Rust core, is on
[Google Play](https://play.google.com/store/apps/details?id=io.github.sokolcloud.rustket).

## Screenshots

| Light | Dark |
|---|---|
| [![Rustket, light theme](docs/screenshots/main-light.png)](docs/screenshots/main-light.png) | [![Rustket, dark theme](docs/screenshots/main-dark.png)](docs/screenshots/main-dark.png) |
| [![Condensed sidebar, light theme](docs/screenshots/compact-light.png)](docs/screenshots/compact-light.png) | [![Condensed sidebar, dark theme](docs/screenshots/compact-dark.png)](docs/screenshots/compact-dark.png) |

Top: a channel with a code block, reactions, a thread and a mention. In the
sidebar, colored flags group rooms and threads into your own sections
("On call", "This sprint", "Follow up"), and unread badges go from loud to
quiet: mentions (red), `@all`/`@here` (orange), new messages (muted blue),
replies in threads only (slate), muted rooms (grey). Bottom: the condensed
sidebar with collapsed sections, each showing a dot for its most important
unread item.

The screenshots come from a demo workspace on the local dev server
(`dev/seed-demo.sh`, then `dev/screenshots.sh`).

## Build and test status

CI runs formatting, clippy and the tests on Linux, Windows x64, Windows ARM64
and macOS for every push and pull request; the release workflow builds and publishes the packages
of every tag (badges above).

Results for 0.7.0 on Linux (x86_64), on the release commit:

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | no warnings |
| `cargo test --workspace` (unit, fixture, mock-server and packaging tests) | 8000 passed, 0 failed, 36 ignored |
| Live tests against Rocket.Chat 8.9.3 in Docker (`dev/`; `RUSTKET_TEST_SERVER=… cargo test -p rocketchat -- --test-threads=1`, then `-p rustket-core`) | 74 live tests passed, 0 failed (2699 tests of the two crates in that run) |
| `cargo build --release -p rustket` | builds, `rustket --version` prints `rustket 0.7.0` |
| Release packages (deb, rpm, AppImage, Windows x64/ARM64 installer and zip, macOS universal dmg) | built by the release workflow, see the [release page](https://github.com/sokolcloud/rustket/releases/latest) |

## Install

Packages for every release are on the
[releases page](https://github.com/sokolcloud/rustket/releases), with a
`SHA256SUMS` file. The macOS builds are signed and
notarized; the Windows builds are not code-signed yet.

### Debian / Ubuntu (.deb)

```sh
sudo apt install ./rustket_0.7.0-1_amd64.deb
```

The package installs `/usr/bin/rustket`, the desktop entry
`/usr/share/applications/rustket.desktop` (it handles `rocketchat://` links), icons
under `/usr/share/icons/hicolor/` and AppStream metadata. The binary links only
glibc and libgcc_s; X11 (also used through XWayland), xkbcommon, Wayland,
Vulkan/EGL and D-Bus are loaded at runtime and pulled in as
dependencies/recommendations. File dialogs need an XDG desktop portal or
`zenity`; notification sounds need `pw-play`, `paplay` or `canberra-gtk-play`.
Third-party licenses: `/usr/share/doc/rustket/THIRD-PARTY-NOTICES.gz`.

### Fedora / openSUSE (.rpm)

```sh
sudo dnf install ./rustket-0.7.0-1.x86_64.rpm       # Fedora
sudo zypper install ./rustket-0.7.0-1.x86_64.rpm    # openSUSE
```

Same layout and runtime dependencies as the .deb (libraries are required by
soname, so both distributions resolve them); the license file is in
`/usr/share/licenses/rustket/`, the third-party notices in
`/usr/share/doc/rustket/THIRD-PARTY-NOTICES`. The packages are built on Ubuntu
22.04 and need glibc 2.35 or newer.

### AppImage

```sh
chmod +x Rustket-0.7.0-x86_64.AppImage
./Rustket-0.7.0-x86_64.AppImage
```

To make `rocketchat://` links open the AppImage, use the "Open rocketchat:// links
with Rustket" action in the app (it registers the AppImage file itself, so keep
it at a stable path). Third-party licenses are in
`usr/share/doc/rustket/THIRD-PARTY-NOTICES` inside the image.

While Rustket runs, the AppImage's own mount process keeps the arguments it was
started with, a sign-in link included, and every user of the computer can read
them. The deb, the rpm and the plain program take the link out of theirs: prefer
them on a computer with several users.

The AppImage uses the glibc of the system it runs on and needs at least the
version it was built against: 2.35 for the release builds (Ubuntu 22.04). When
building it yourself, build on the oldest distribution you want to support.

### Windows

Two downloads for x64 and ARM64 (Windows 10 or 11):

- `Rustket-0.7.0-x64-setup.exe` / `Rustket-0.7.0-arm64-setup.exe`: installer.
  It installs for the current user without administrator rights (the first page
  offers an all-users install), adds a Start menu shortcut, optionally a
  desktop icon, and registers `rocketchat://` links (a checked option, since it takes them over from the official Rocket.Chat app). Uninstall from Settings →
  Apps.
- `rustket-0.7.0-windows-x64.zip` / `rustket-0.7.0-windows-arm64.zip`: portable.
  Extract it into a folder that only you can change and run `rustket.exe`; use the "Open rocketchat:// links with
  Rustket" action in the app to register the links for that copy.

The builds are unsigned, so SmartScreen may warn "Windows protected your PC":
click **More info → Run anyway**. Third-party licenses:
`THIRD-PARTY-NOTICES.txt` next to `rustket.exe`.

### macOS

`Rustket-0.7.0-macos-universal.dmg` runs natively on Apple Silicon and Intel
Macs with macOS 11 or newer. Open it and drag Rustket to Applications.

Releases after 0.2.10 are signed with a Developer ID certificate and notarized
by Apple, so Gatekeeper does not block them; macOS only asks once to confirm
opening an app downloaded from the Internet.

0.2.10 and older are not notarized, so Gatekeeper blocks their first start.
Either right-click (Control-click) Rustket in Applications and choose **Open**,
then **Open** again; or try to open it once, then use **System Settings →
Privacy & Security → Open Anyway**. Alternatively remove the quarantine flag:

```sh
xattr -dr com.apple.quarantine /Applications/Rustket.app
```

Third-party licenses are in `Rustket.app/Contents/Resources/THIRD-PARTY-NOTICES.txt`.

### Android

Rustket for Android 8.0 or newer is on
[Google Play](https://play.google.com/store/apps/details?id=io.github.sokolcloud.rustket).
The same version is on the
[releases page](https://github.com/sokolcloud/rustket/releases) as
`Rustket-<version>-<build>-android.apk`, marked as a pre-release; both are signed with
the same key, so one updates the other.

### Behind a proxy

The desktop app connects through the proxy that is set on the computer, with
its exceptions: from the variables `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and
`NO_PROXY`, else from the settings of Windows, macOS, GNOME (and the desktops
that keep them in the same place) or KDE. **Settings → General → Proxy** shows
what is in use and sets another one by hand, with exceptions, a user name and a
password, or none at all. The same settings open from **Proxy…** where you add a
workspace. HTTP, HTTPS and SOCKS5 proxies work, with a user name and a password
(Basic) or without. Configuration scripts (PAC) and Windows sign-in at the proxy
(NTLM, Kerberos) do not: the [administrator guide](docs/enterprise.md#8-behind-a-proxy)
says what to do instead.

### For administrators

Rustket 0.4.0 and later read enterprise policy from Group Policy and other Windows
management tools, macOS configuration profiles and root-owned files on Linux. The
[administrator guide](docs/enterprise.md) covers silent installation, the
templates (`Rustket-<version>-policy-templates.zip` on the releases page) and
diagnostics, including what has been verified on real systems so far (its section 9);
[docs/policies.md](docs/policies.md) is the reference of every key.

Push notifications of the mobile app: a Rocket.Chat server delivers them through
Rustket's own small gateway, which keeps the official apps' notifications working
on the same server. [docs/push-setup.md](docs/push-setup.md) is the step-by-step
guide for server administrators (deb, rpm, a static binary or a container image);
[docs/push-gateway.md](docs/push-gateway.md) is the reference.

### Build from source

Rust 1.90 or newer (rustup). No system `-dev` packages are needed (TLS is rustls,
D-Bus is pure Rust); a C compiler is used for bundled sources.

```sh
cargo build --release              # target/release/rustket, fast daily build
cargo build --profile dist -p rustket   # smaller/faster binary for distribution (thin LTO)
```

Debug builds and tests carry line tables only: a panic and a backtrace name file and
line, a debugger shows no variables. `CARGO_PROFILE_DEV_DEBUG=full cargo build` (or
`cargo test`) brings them back for one build; it compiles every dependency anew, and
a test program of the app grows from about 440 MB to 1.25 GB.

Packages are built from the `dist` profile with scripts that need only tools
from the distribution:

```sh
packaging/deb/build.sh         # packaging/out/rustket_<version>-1_<arch>.deb (dpkg-deb)
LINT=1 packaging/deb/build.sh  # ... and run lintian
packaging/rpm/build.sh         # packaging/out/rustket-<version>-1.<arch>.rpm (rpmbuild)
packaging/appimage/build.sh    # packaging/out/Rustket.AppDir, and the .AppImage
                               # when appimagetool is on PATH
packaging/test.sh              # builds the .deb and AppDir and checks their contents
python3 -I packaging/notices.py >THIRD-PARTY-NOTICES   # license notices only
packaging/macos/build.sh       # macOS: universal Rustket.app and .dmg
pwsh packaging/windows/build.ps1 -Arch x64   # Windows: setup.exe (Inno Setup 6.3+) and .zip
```

Releases are built by `.github/workflows/release.yml` on a `v<version>` tag
(pushing the `release-dry-run` branch builds the same packages without
publishing). Release packages are built with `--features self-update`
(`RUSTKET_CARGO_FEATURES=self-update` for the packaging scripts), which adds the
in-app updater; the default build has none. Every user-visible change adds an
entry under `## [Unreleased]` in `CHANGELOG.md`. To release X.Y.Z:

1. Move the `[Unreleased]` entries under a new `## [X.Y.Z] - YYYY-MM-DD`
   heading, point the `[Unreleased]` link at `compare/vX.Y.Z...HEAD` and add an
   `[X.Y.Z]: …/compare/v<previous>...vX.Y.Z` link.
2. Bump `version` in `[workspace.package]` of the root `Cargo.toml`, the
   versions of the path dependencies (`rocketchat`, `rustket-core`,
   `rustket-ui`), the `<release>` in `packaging/linux/rustket.metainfo.xml`
   and `MARKETING_VERSION` in `mobile/ios/project.yml` (the iOS workflow
   fails when it differs; the iPhone app itself is released by `ios-release.yml`, see
   `docs/mobile.md`).
3. Run `cargo test --workspace`: the packaging tests fail when `CHANGELOG.md`
   has no section for the new version. `packaging/release-notes.sh X.Y.Z`
   prints the notes the release will get.
4. Commit "Release X.Y.Z" and push it to `main`. Wait until CI is green for this very
   commit: a tag starts no tests of its own. `gh run list --commit <full hash>` shows
   its runs, `CI` among them, and `Mobile` and `iOS` when the commit touches their
   paths. Where a newer push has cancelled the run, start it again with
   `gh run rerun <run id>` once the newer one has ended (it would be cancelled in turn).
   Where the commit has no run at all (it was pushed together with a later one), push it
   to a branch of its own, `git push origin <full hash>:refs/heads/check-X.Y.Z`, and
   delete the branch when its run is green. A run started by hand tests only the newest
   commit of a branch.
5. Push the tag `vX.Y.Z`. The release notes are the changelog section followed by
   GitHub's generated list.

Every workflow builds with the exact Rust version in `.github/rust-version`;
local builds use whatever is installed. To move it, change the file in a commit
of its own and wait for green CI on that commit; never do it on the day of a
release.

The macOS job signs, notarizes and staples the dmg with the secrets of the
`macos-signing` environment; a tag build fails without them. Secrets, certificate and key
rotation: [docs/release-signing.md](docs/release-signing.md).

`SKIP_BUILD=1` reuses an existing `target/dist/rustket`. The scripts need
`python3` for the third-party notices. cargo-deb users can run
`python3 -I packaging/notices.py >packaging/out/THIRD-PARTY-NOTICES` and then
`cargo deb -p rustket --profile dist --no-strip` instead (metadata in
`crates/rustket/Cargo.toml`, kept in sync but not exercised; the scripts are
the maintained path).

To run a binary from the source tree without installing, register it as the
`rocketchat://` handler from inside the app. When the packaged desktop file is
installed and starts the same executable, the app makes `rustket.desktop` the
default handler instead of writing its own `rustket-url-handler.desktop`.
If an older registration still points at another executable (for example a
source build registered before the package was installed), the app shows the
register action again; using it switches to the packaged entry.

## Usage

```
rustket [--help] [--version] [LINK...]
```

Only one instance runs per user; `rocketchat://` and `https://go.rocket.chat/`
links on the command line are forwarded to the running instance. Options go
before links: nothing after a link is read as an option.

### Window title bar

By default Rustket draws its own title bar: the workspaces (servers), the "add
server" and settings buttons and the minimize/maximize/close buttons share one
row at the top. Drag the empty part of the bar to move the window, double-click
it to maximize, right-click the title for a window menu, and drag the window
borders to resize. Dialogs cover only the area below the bar, so the window can
still be moved and closed with one open.

If you prefer your window manager's decorations, turn on **Settings → Appearance
→ Use system window title bar**: the window gets the system title bar right
away and the workspaces move back to a column on the left.

### Indicators, notifications and sounds

**Settings → Appearance → Unread indicators** picks one of two schemes. Both
read the server's unread counters, and notifications and sounds are the same
in both.

- **Rocket.Chat** (the default) looks like the Rocket.Chat web client and
  desktop app: red for mentions of you, blue for unread threads, orange for
  `@all`/`@here`, grey for everything else counted, with full numbers and no
  dots (a message the server does not count only highlights the room's name).
  As in Rocket.Chat, a room's notification settings leave its badge alone,
  except that with **Show unread counter** off the room shows a counter only
  for mentions (none at all if **Show mention badges** is off too). All
  unreads and Activity keep Rustket's rules: they leave out muted rooms'
  plain unread and thread replies, and they leave out muted `@all` and the
  mentions of rooms with hidden mention badges. Mentions in messages are
  coloured text and highlight words are white on red. The window title
  (`Rustket (N)`), the Dock and the menu bar count unread messages; the tray
  and the window icon get a red badge (1–9, `+9`, or `•` when nothing is
  counted; the window icon only on X11 and Windows: Wayland ignores window
  icons, and macOS uses the Dock); the workspace icon has a grey badge.
- **Rustket** is quieter: mentions and direct messages (red), `@all`/`@here`
  (orange), new messages (muted blue), thread replies only (slate), rooms
  with notifications turned off (grey); a room's "Show mention badges" and
  "Mute @all and @here mentions" settings apply in every view. The
  workspace icon and the window title (`Rustket (N)`, or `Rustket •` when
  there is unread but no mention) count mentions only, and the tray icon's
  dot is red only for them. On macOS the menu bar icon is a template glyph
  that follows the menu bar's colours: a dot for mentions and `@all`, a ring
  for other unread; the Dock badge shows the number of mentions.

The tray icon's logo is dimmed, and its tooltip and menu say **No connection**
(with the servers' names when you are signed in to several), once an account
has been without a connection for a minute. Its dot or counter stays as it is.

**Settings → Help** explains every signal of the selected scheme with a
short code and samples computed from your current settings.

As in Rocket.Chat, opening a room does not mark it read while its first unread
message is above the screen or not loaded yet: a bar at the top of the
timeline shows the unread count with **Jump to first unread** and **Mark as
read**. Once you have seen the first unread message, the room is marked read
when you reach the bottom (Escape marks it read at once). **Settings → General
→ Messages → Mark rooms as read on open** brings back marking on open.

Message sounds are Rocket.Chat's own: the room's sound, otherwise the account's
New message sound, at the account's volume. **Play a sound** (Settings →
Notifications) also works with desktop notifications off. When the system shows
the notification it plays the sound, so its Do Not Disturb applies (GNOME,
macOS app, Windows, where the toast uses the Windows notification sound); when
Rustket plays a sound itself, KDE Plasma's and GNOME's Do Not Disturb silence
it, and on other desktops, Windows and macOS pausing notifications does.

### Hardware acceleration

Rendering uses the GPU (wgpu: Vulkan or OpenGL/EGL) by default. If the window is
blank, flickers or the GPU driver misbehaves, turn off **Settings → Appearance →
Hardware acceleration (GPU)** (it takes effect after a restart: the next start
uses the CPU renderer), or start it once with:

```sh
ICED_BACKEND=tiny-skia rustket
```

### Keyboard

- Tab / Shift+Tab move through every button, row and field; the focused one
  gets a focus ring and Enter or Space activates it. The title bar comes first.
- F6 / Shift+F6 jump between the main regions: sidebar search, timeline,
  composer and the right panel (the thread composer when a thread is open).
  The title bar is not one of them.
- Escape closes the innermost thing: a menu or dialog, then a field's focus,
  then a message selection, then the right panel or the open
  settings/account/directory/administration page. With nothing left to close
  it marks the open room as read, threads included, like Slack (**Settings →
  General → Keyboard** turns that off).
- In the upload dialog Enter uploads the file shown, from any of its fields
  or with none focused; a held Enter uploads one file only. With a button
  focused, Enter activates that button.
- Shift+Escape marks every room of the current server as read, threads
  included, after a confirmation.
- Alt+Up / Alt+Down open the previous / next room; Alt+Shift+Up /
  Alt+Shift+Down the previous / next unread room.
- Ctrl+K jumps to a room or person, Ctrl+, opens the preferences and Ctrl+/
  shows every shortcut.
- Ctrl+Shift+\ reacts to the last message (in a thread: its last reply).
- Ctrl+Shift+A opens All unreads (in Catch up: Enter marks the room read and
  goes on, → skips, ← goes back) and Ctrl+Shift+M opens Activity; the same
  shortcut closes them again.
- Ctrl+Shift+S opens Later (↑/↓ select, Enter opens, E marks done).
- In the picture viewer ← and → go to the previous and the next picture.
- Ctrl+Shift+D opens Drafts & scheduled and Ctrl+Shift+F the search across
  rooms.
- In the message field: Ctrl+B bold, Ctrl+I italic, Ctrl+Shift+X
  strikethrough, Ctrl+Shift+C inline code, Ctrl+Alt+Shift+C code block,
  Ctrl+Shift+U link, Ctrl+Shift+9 quote; Ctrl+Shift+Enter schedules the
  message instead of sending it.
- On macOS Cmd takes the place of Ctrl and Option the place of Alt.
- With macOS **Full Keyboard Access** on (System Settings → Accessibility →
  Keyboard), Space presses a control instead of being typed, unless macOS
  knows of a text field that has the focus. Rustket then shows its window to
  macOS as one text area, always empty, until it quits; it looks for the
  setting whenever its window gets the focus. A program that writes through
  accessibility (a text expander, Voice Control) writes nothing into it. While
  VoiceOver runs the window is left as it is. Tab stays with the setting and
  does not reach Rustket.
- Message text can be selected with the mouse (double-click: word,
  triple-click: paragraph); Ctrl+A selects the whole message last clicked and
  Ctrl+C copies the selection. While a text field has the focus, these keys
  belong to the field.

## Where data lives

| What | Where |
|---|---|
| Servers and preferences | `~/.config/rustket/config.toml` (`$XDG_CONFIG_HOME`) |
| Offline cache: rooms, settings and the newest messages per room, plus messages not sent yet and drafts | `~/.local/share/rustket/<server id>/cache.sqlite` (`$XDG_DATA_HOME`), private to the user; one per server, deleted when you log out of or remove that server (what could not be deleted then goes at a later start). **Settings → Privacy & storage → Offline cache → Clear** empties it but keeps unsent messages and drafts. An opened room or thread shows its messages from here at once, until the server's are there; nothing is marked as read before that, except with "Mark rooms as read on open", which marks a room at the click. Encrypted rooms are stored as ciphertext only and their unsent messages and drafts are not kept. A file that is damaged, or was written by a newer Rustket, is put aside as `cache.sqlite.broken` and a new one is started with the unsent messages, scheduled messages and drafts that can still be read; the old one is deleted about a week later, after a check of the new file, often sooner when these are written again, by **Clear**, and when you log out |
| Rooms that were encrypted, and where you agreed to write unencrypted | `~/.config/rustket/encrypted-rooms/<server id>.json`, private to the user: room ids and answers by account id, no names and no text; written only once an encrypted room was seen, kept when you log out, deleted when you remove that server. If the file is lost, every room asks once before it takes unencrypted text |
| Which installation this is | `~/.local/share/rustket/installation`: a random id, never sent. `config.toml` notes with it what is true of this computer only (who signed out here, which sign-outs are still to be told, what is still to be deleted), so that a settings folder shared by several computers ends no session on another one. Each save takes the notes of the other computers from the file as it is at that moment; everything else in the file is as the computer that saved last has it |
| Downloaded images | `~/.cache/rustket/images/` (`$XDG_CACHE_HOME`); the oldest files are removed past the limit in **Settings → Privacy & storage** (500 MB by default); safe to delete while the app is closed |
| Notification sounds decoded at your volume | `~/.cache/rustket/sounds/`; on macOS the app also keeps copies named `rustket-*` in `~/Library/Sounds` so notifications can play them (unused ones are removed) |
| Media opened in another app (video, audio, files) | `~/.cache/rustket/media/`, removed after 24 hours |
| Decrypted E2E attachments opened in another app | `~/.cache/rustket/media/e2e/`, private to the user, removed after 24 hours |
| Diagnostic log (only with **Settings → Privacy & storage → Keep a diagnostic log file**, off by default) | `~/.local/state/rustket/logs/rustket.log` (`$XDG_STATE_HOME`), private to the user; renamed to `rustket.1.log` (replacing the previous one) at 2 MiB. No passwords, tokens or message text |
| Crash notes (always; the file appears with the first crash) | `crash.log` in the same folder, private to the user; one line per crash with the time, the version, the system, the thread and the place in the code. The error's own text only when it is a fixed one from the source code, never one that could quote a message. Renamed to `crash.1.log` (replacing the previous one) at 256 KiB. Nothing is sent anywhere |
| Auth tokens and E2E keys | the desktop keyring (Secret Service: GNOME Keyring, KWallet, KeePassXC) |
| The proxy's password, if you enter one | the same keyring, together with the address and the user name it belongs to; only the address, the exceptions and the user name are in `config.toml` |
| Fallback without a keyring | `~/.local/share/rustket/secrets.json`: **not encrypted** (mode 0600 on Linux/macOS); the app warns about it at startup. With **Settings → Privacy & storage → Never store secrets in a file** on, nothing is written: tokens, E2E keys and the proxy's password stay in memory until you quit, so you sign in and enter the passwords after every restart |
| Start on login | `~/.config/autostart/rustket.desktop` |
| Link handler (source builds) | `~/.local/share/applications/rustket-url-handler.desktop` |

End-to-end encryption keys (the decrypted private key, and a generated E2E
password until you confirm you saved it) go through the same secret store as
the tokens. Turning "Never store secrets in a file" on deletes an existing
`secrets.json` (and any `secrets.json.broken-*` copies) right away; you stay
signed in for the current session. When the keyring works again, secrets left
in the file are moved into it and the file is deleted.

If the keyring is locked or not there yet when Rustket starts, the accounts whose
sign-in is saved in it wait instead of asking for the password. Rustket looks by
itself whether it was unlocked (on Linux and the BSDs this shows no unlock prompt;
on macOS it cannot look without one) and then signs in. If nothing happens after
you unlocked it, press **Try again**: macOS always needs that, and KWallet may.

When you sign out and the server cannot be told at once (it is away, or you quit
meanwhile), the token stays in the same secret store under a key of its own until
the server confirms the sign-out, for at most 30 days; if it never does, Rustket
tells you. With secrets in memory only nothing is kept after you quit.

Do not delete `cache.sqlite` by hand while it may hold drafts, or messages
written offline that were not sent yet (those are sent from there once the
connection is back).
Use the Clear button instead, or log out to remove everything of a server.

## Reporting crashes

A crash leaves a line in `crash.log` in the log folder
(**Settings → Privacy & storage → Show log folder**), whether or not the
diagnostic log is on: attach it. One without a line there ran out of memory or
of stack space, or was ended by the system.

For more detail run Rustket from a terminal with a backtrace, then attach the
output. At the default log level it never contains passwords, tokens or message
text; check before posting anyway:

```sh
RUST_BACKTRACE=1 rustket > rustket.log 2>&1
```

The log goes to standard output and a crash backtrace to standard error, so
the command captures both. On Windows, and for a macOS app started from the
Finder, the way to get a log is **Settings → Privacy & storage → Keep a
diagnostic log file**: turn it on, restart Rustket and attach `rustket.log`
from **Show log folder**.

If more detail is needed, use
`RUST_LOG=info,rustket=debug,rustket_core=debug`. Debug logs can contain message
contents, room names, user names and e-mail addresses (the DDP protocol frames),
so review and redact them before posting them anywhere public.

Each entry is one line: line ends, terminal control characters and text direction
marks inside a logged value are written as text (`\n`, `\x1b`, `\u{202e}`).

Include `rustket --version`, the distribution, the desktop session (X11 or
Wayland) and whether hardware acceleration is on.

## Development

See `CLAUDE.md` (toolchain, dev server, tests), `docs/PLAN.md` and
`crates/rustket/COMPONENTS.md`.

The README screenshots are made on the dev server: `dev/seed-demo.sh` creates
the demo team (rerunnable), `dev/screenshots.sh [binary] [out dir]` runs the app
from a throwaway profile with the CPU renderer and captures the light and dark
views into `docs/screenshots/` (X11 with `wmctrl`, `xwd` and Python PIL).

## License

Rustket is licensed under the MIT License; see `LICENSE`. The bundled
third-party crates, fonts, icons, sounds and data tables keep their own licenses
(collected in `THIRD-PARTY-NOTICES` in the packages, generated by
`packaging/notices.py`).
