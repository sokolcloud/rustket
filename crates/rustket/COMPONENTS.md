# Rustket components

The app crate is split into components with their own state, `Message`,
`update`, `view`, `subscription` and locale file. Several agents work on them
in parallel, so ownership matters.

## Ownership and rules

| Owner | Modules | Locale files |
|---|---|---|
| timeline agent | `src/room/timeline.rs` (+ `room/timeline/…`), `src/room/render/` (shared message rendering) | `room_timeline.yml`, `room_render.yml` |
| composer agent | `src/room/composer.rs` (+ `room/composer/…`) | `room_composer.yml` |
| panel agent | `src/room/panel.rs` (+ `room/panel/…`), `src/room/header.rs` | `room_panel.yml`, `room_header.yml` |
| desktop agent | `src/screens/settings.rs`, `src/desktop/` (notifications, tray, dock, idle, sound, autostart), `src/workspace/status_menu.rs` | `settings.yml`, `desktop.yml`, `status_menu.yml` |
| account agent | `src/screens/account.rs`, `src/screens/directory.rs`, `src/dialogs/create_room.rs`, `src/dialogs/quick_switcher.rs` | `account.yml`, `directory.yml`, `create_room.yml`, `quick_switcher.yml` |
| teams agent | `src/teams/` (team info / channels / members / discussions panel bodies, leave / delete / convert / remove-member dialogs), `src/videoconf/` (call layer: header call button, `video_conf` blocks, popups, call dialogs, call notifications) | `teams.yml`, `videoconf.yml` |
| omnichannel agent | `src/omnichannel/` (controller, sidebar groups, room callouts/quick actions/dialogs, panels, contact center; see `docs/omnichannel.md` §22.3a) | `omnichannel.yml` |
| uikit agent | `src/uikit/` (block renderer, mrkdwn parser, modal, contextual bar, banners, app buttons, slash-command triggers), `src/app/uikit.rs` (glue) | `uikit.yml` |
| e2e agent | `src/e2e/`, `src/screens/account/e2e.rs` | `e2e.yml` |
| title bar agent | `src/workspace/titlebar.rs` (custom title bar: workspaces, gear, window controls, drag/maximize/resize logic; workspace clicks go out as `rail::Message`), `rustket-ui` `widget/window_chrome.rs`; `UiPrefs::system_title_bar` switches back to the left rail live (`App::sync_decorations`) | `titlebar.yml` |
| cache agent | `src/cache/` (offline cache glue, offline strip, Settings → Storage row), `rustket-core/src/cache/` (SQLite store, worker) | `cache.yml` |
| shell (shared) | `src/app.rs`, `src/app/*.rs`, `src/message.rs`, `src/room/mod.rs`, `src/component.rs`, `src/session.rs`, `src/workspace/{mod,sidebar,rail}.rs`, `src/screens/{login,add_server,page}.rs` | `app.yml`, `sidebar.yml`, … |
| policy agent | `src/policy/` (loading, the Windows and macOS readers, refresh, server standing, the Policies page model), `src/app/policy_state.rs` and `src/app/server_policy.rs` (glue), `src/screens/policy_block.rs`, `src/screens/policy_notice.rs`, `src/screens/settings/policies.rs`, `src/logging.rs`, `rustket-core/src/policy/` (registry, resolution, overlay); see `docs/policy.md` | `policy.yml` |

Rules:
- Edit only your modules and your locale files. Submodules under your module
  (`room/timeline/…`, `desktop/…`) are yours too.
- If you must touch a shared file (`app.rs`, `app/components.rs`,
  `message.rs`, `room/mod.rs`, `component.rs`), keep the change minimal and
  additive: new enum variants and new match arms only, no reformatting or
  renaming, so parallel branches merge cleanly.
- Every user-visible string goes through `rust_i18n::t!` with a key from your
  own file (`_version: 2`, flat dotted keys, `en` and `ru` for each key; the
  i18n test fails on a missing translation or an undefined key).
- No blocking work in `update`/`view`: use `Task`s; files and secrets in
  `spawn_blocking`.
- Tests: unit tests next to the code; app-level flows in `tests/app_flows.rs`
  (drive `App::update`); the headless screenshot example `examples/snapshot.rs`
  renders the real app against the dev server.

## Enterprise policy lifecycle

In the order it happens (docs/policy.md sections 7 and 8):

1. `main` resolves the policy at its top (`crate::policy::load_with_sources`),
   after the command line and before the software-renderer restart and
   logging. Resolution has no side effects.
2. The policy and its source snapshots reach the app in `Flags` (`policy`,
   `policy_sources`); tests inject a policy the same way. `App::new` applies
   it to the user's preferences and adds missing managed servers.
3. At refresh (`Message::PolicyPoll`, then `PolicyRead` through the
   debounce) a policy that differs replaces the old one in `App::set_policy`,
   which returns the follow-up task of every side effect.
4. After every `update`, `App::reconcile_prefs` keeps `config.ui` the
   effective copy: a write to a free field is adopted into the user's copy,
   a write to a forced field is undone. A save writes `App::user_view`, so a
   forced value is never saved.
5. A server's standing (allowed, managed, suspended and why) is decided in
   one place, `crate::policy::servers::standing`; everything else asks it.
6. A session of a server that stays allowed is never restarted by a policy
   change: the certificate rule applies when its next session starts, the
   sign-in keys at its next sign-in.

## Keyboard and focus (`src/focus.rs`)

iced 0.14 can only focus text inputs and editors. Buttons and rows become
keyboard-focusable through `rustket_ui::widget::focus_ring(button, on_press)`
(Tab reaches it, a focus ring is drawn, Enter/Space publish `on_press`; pass
`None` for a disabled button, the tree shape stays the same). The
`rustket-ui` builders (`action_button`/`primary_button`…, `icon_button`,
`room_list_item`, `section_header`, rail items, reaction pills,
thread/discussion summaries, title-bar workspaces, buttons and window
controls) already wrap themselves; wrap your own
`iced::widget::button`s the same way. `focus_within(content)` draws the ring
around a styled box whose inner (borderless) input has the focus. Custom
menus use `menu_nav(column, actions)` for Up/Down/Enter (the status menu
does). Hover toolbars (`hover_box`) show while one of their buttons has the
focus, or while pinned (`.pinned()`, set by `MessageRowProps::actions_menu_open`
while a toolbar menu is open; any popover inside a hover layer needs it: over
the popover the row gets no cursor and is not hovered). Tab and F6 scroll the focused widget into view; `side_panel` hides
the room column's focusables while a panel covers it. Regions for F6 are
containers with the ids in `crate::focus` (sidebar, timeline, composer,
panel); the custom title bar is not a region (Tab reaches it first). Escape
that no widget took closes the right panel or the open page
(`Message::Escape`). A widget that handles Escape itself must capture it.

## App-level components (`src/component.rs`)

Screens (full page next to the rail), dialogs (modals) and the status menu
follow one pattern:

```rust
pub struct X { /* state */ }
#[derive(Debug, Clone)] pub enum Message { /* … */ }
impl X {
    pub fn new(..) -> Self;
    pub fn update(&mut self, msg: Message, ctx: &mut component::Ctx<'_>) -> component::Action<Message>;
    pub fn subscription(&self) -> Subscription<Message>;
    pub fn view<'a>(&'a self, ctx: &component::ViewCtx<'a>) -> Element<'a, Message>;
}
```

`screens/settings.rs` is not per server: it gets `SettingsCtx { config,
ui_state, policy }` in `update` and `SettingsView { config,
handler_registered, secret_backend, … }` in `view`. `config.ui` is the
effective copy (the user's preferences with the values the enterprise policy
forces, docs/policy.md section 7); the handler of every field the policy can
force (`LockedPref`) goes through the lock check (`Settings::locked_pref`, or
`policy.locks(..)` for handlers with side effects) and changes nothing while
the field is forced. `SettingsView::policy` is the policy in force: a forced
switch is built with `widgets::switch_with(.., v.managed(field))`, which
disables it and adds the visible "Managed by …" line; every tab starts with
the managed notice while the policy sets a key; the Policies tab
(`settings/policies.rs`, model in `crate::policy::page`) is offered only when
the policy has something to report (`Tab::offered`).

Server keys of the policy (docs/policy.md sections 9.1, 9.2): the standing of
a configured server (allowed, managed, suspended with its reason) is decided
only by `crate::policy::servers::standing`; the app asks it through
`App::standing_of` / `is_suspended`, and `may_add_servers` /
`may_remove_server` for the add and remove actions (`app/server_policy.rs`). A
suspended server keeps its `ServerState` in `servers` (listed, marked
`RailEntry::suspended`) but never gets credentials, a session, a login screen
or an open cache; `server_view` shows `screens/policy_notice.rs` for it.
`App::fallback_screen` replaces the add-server screen with `Screen::NoServers`
while the user may not add servers. Every entry that adds a server (Submit,
offer dialog, `Go::AddServer`) or removes one (status menu, confirmation,
`remove_server`) checks the policy itself. `ServerState::stored_pins` are the
config's pins; `pins`/`tls` are what is in effect (none while certificate
exceptions are forbidden, and for a managed server). They are decided while a
server has no credentials (its login screen gets the new TLS configuration at
once, as does the session a token read in flight starts) and when a session is
about to start (`from_entry` at start-up, `reset` before a sign-in,
`sync_pins` at Retry after a failed start or an ended session; the refresh
that resumes a suspended server has already applied the rule in
`set_pins_allowed`, because a suspended server has no credentials); a session
that exists or is starting with credentials keeps the pins it started with
(`ServerState::set_pins_allowed`). A refresh restarts nothing: when it takes
the pins of signed-in servers out of effect, `App::apply_server_policy` only
shows one warning toast naming all of them (`policy.pins_later`; not for a
server whose start failed or whose session ended, where Retry applies the
rule). A suspension (`App::suspend_server`) closes the offline cache without
deleting it (without the interrupted-uploads list: the cancelled uploads are
named at once in a `policy.uploads_suspended` toast), aborts its queued sends
and drops the server's queued image requests (a download already running may
finish); the suspended screen offers removal while `may_remove_server` allows
it.

Blocking state, sign-in keys and `LaunchAtLogin` (docs/policy.md sections 6,
9.4, 9.6, 9.7; `app/policy_state.rs`): a blocked policy suspends every server
in `standing` (`Suspension::Blocked`), so start-up, refresh, tear-down and
restart take the paths above. `App::accounts_live` (terms accepted and not
blocked) gates what the terms gate covered: title, tray and unread, desktop
notifications and requests, shortcuts, file drops, the macOS menu, and the
queued `rocketchat://` links (`handle_queued_links`, run again by
`set_policy` when the block ends); `navigate_to` opens nothing while blocked.
Entering a block at runtime (`enter_blocked`) clears dialogs and toast buttons
that lead behind it, closes "Details" and shows a window hidden to the tray
again, since the tray falls silent. When a block that was in force at start
ends, `policy_block_ended` chooses the server to show again by the start rule
(`initial_active`). `screens/policy_block.rs` replaces the whole window after
the terms; it uses only the policy (the sources list and the dump hint come
from `settings/policies.rs`), and its "Check for updates" is offered and runs
the updater's manual check exactly when the effective update mode is `prompt`
(`App::update_mode`). `login::SignInRules` (from the policy) is set on every
login screen when it is created and by `set_policy`; `Login` refuses the
messages of a method that is off and shows one notice line. `LaunchAtLogin`
is applied by `apply_launch_at_login`: one attempt at start, one per change of
the key, and one after a click on the switch that was still running ended
against the forced value (`recheck_launch_at_login`); applied only once the
terms are accepted and no block is in force (a start or a change during a
block is applied when it ends), through `App::autostart` (the system location
only with real desktop integration); the settings switch is locked while the
key is set.

Updater under the policy (docs/policy.md 9.3; `self-update` only):
`updater::mode::effective` is the one place that computes the effective mode
from `UpdateMode` and the install kind (the key; else `notify` for an Inno
Setup installation for all users and the reserved kinds `Msi` and `MacPkg`;
else `prompt`), applied to the app by `updater::app::mode`. It gates every
entry: the start-up check and the hourly tick (not in `off`), the manual check
(refused in `off`, where About shows who manages updates instead of "Check
now"), and download, install and the file fallback (only in `prompt`; the card
and About offer the release page in `notify`). `updater::app::mode_changed`
runs at `set_policy` and after the kind is detected (`Updater::withdraw`):
leaving `prompt` cancels a download; in `notify` an offer, a downloaded file
or a failed install becomes the report of its release; `off` drops them, a
check under way and its status; a failure left by an earlier run (known only
by its version) is dropped outside `prompt`. A running install continues and
shows its outcome, and the change itself requests nothing.

- `component::Ctx`: `server_id`, `server`, `workspace: &mut Workspace`,
  `session: Option<&SessionHandle>`, `images`, `config`; helpers `rest()`,
  `rest_task(..)`, `session_task(..)` (results are `Res<T>`).
  The app marks everything an update's task brings with the session it was
  asked in (`App::answers`, `Message::Answer`) and drops it once that account
  is signed out. A new app-level `Message` names its tie to the session in
  `Message::tie`; one that is a server's answer is not taken without the mark.
- `component::ViewCtx`: the same read-only plus `connected`, `now`.
- `component::Action { task, effects }` with `component::Effect`:

| Effect | Meaning |
|---|---|
| `Toast(kind, title, body)` | transient notification |
| `Navigate(Nav)` | `Settings`, `Account`, `Directory`, `CreateRoom(Kind)`, `CreateDiscussion { rid, pmid }`, `QuickSwitcher`, `Workspace` |
| `OpenRoom(rid)` | open a room of the component's server |
| `OpenUrl(url)` | browser (absolute http/https/mailto only) |
| `Close` | close this screen/dialog |
| `SaveConfig` | persist `AppConfig`/`UiState` after changing them |
| `Logout { everywhere }` | log out of the server (`everywhere`: revoke a PAT too) |
| `RemoveServer` | remove the server (with confirmation) |
| `RegisterUrlHandler` | the `rocketchat://` handler dialog |
| `ClearImageCache` | drop every server's image cache (memory and disk) |
| `TestNotification` | show a test desktop notification |
| `RecentStatusTexts(list)` | store the status menu's recent texts in `AppConfig::recent_status_texts` and save |

Wiring (already done in `app/components.rs`, `app/view.rs`): rail gear →
settings; sidebar header avatar → status menu (`workspace/status_menu.rs`,
which renders the trigger and its popover; its "My account" entry → account);
sidebar header buttons → directory and create room. App-wide chords (Ctrl+K
quick switcher, Ctrl+/ cheat sheet, Ctrl+, settings, Shift+Esc mark all read,
Ctrl+Shift+\ react to the last message) live in one table, `src/keymap.rs`,
handled in `app/keys.rs`; the composer swallows them and keeps its
formatting chords from the same table. Ctrl+K and Ctrl+, do nothing while a
dialog or overlay is shown; Shift+Esc and Ctrl+Shift+\ only count when no
widget took the key (a focused composer passes them on itself).

### Desktop (`src/desktop/`)

`Desktop` is owned by the app (`Desktop::new()` is inert for tests and
snapshots; the binary sets `Flags::desktop` for `Desktop::system`). Hooks the
app calls:
- `on_notification(server_id, server_name, &DesktopNotification, &Workspace,
  &UiPrefs, &NotifyEnv) -> Task<desktop::Message>` for every
  `{uid}/notification` event (after it was applied); `NotifyEnv` carries the
  images, server URL, active server/room/thread and window focus;
- `on_unread_changed(WorkspaceSignal)` whenever the totals over all
  servers change under the Rustket scheme (tray icon; on macOS also the Dock
  badge, `dock.rs`: the number of mentions);
  `on_unread_changed_rc(WorkspaceSignal, RcSignal)` instead under the
  Rocket.Chat scheme (the desktop app's total unread, or its bullet, on the
  tray, the Dock and the Linux/Windows window icon); `on_state(&[(sid, &Workspace)], active)` after every update
  (closes notifications of read rooms, tray status);
- `on_focus_changed`, `on_close_requested` (close/minimize to tray),
  `show_window` (second launch, tray), `idle_calls`, `test_notification`.

`Desktop::update` returns `(Task, Vec<Request>)`; requests:
`OpenRoom { server_id, rid }`, `OpenThread { server_id, rid, tmid }`,
`ShowWindow`, `Quit`, `IdleTime(Duration)`, `SetStatus(UserStatus)`,
`RoomStep(RoomStep)` (Alt(+Shift)+Up/Down, from `Desktop::subscription`, which
also sees keys captured by widgets such as the composer).

## Room components

The room area of the active server is one `RoomView` (`room/mod.rs`) per open
room. It owns four components, each in its own module, with its own `Message`
and its own locale file: `Header`, `Timeline`, `Composer`, `Panel` (right
contextual panel).

Do not change the signatures below; add variants to your own `Message`, fields
to your own struct, and private helpers/submodules.

### Room component interface

```rust
pub struct X { /* component state, per open room */ }

#[derive(Debug, Clone)]
pub enum Message { /* … */ }

impl X {
    pub fn new(rid: &str) -> Self;
    pub fn update(&mut self, msg: Message, ctx: &mut UpdateCtx<'_>) -> Action<Message>;
    /// Called after realtime events / syncs changed the workspace.
    pub fn on_changes(&mut self, changes: &Changes, ctx: &mut UpdateCtx<'_>) -> Action<Message>;
    pub fn subscription(&self) -> Subscription<Message>;
    pub fn view<'a>(&'a self, ctx: &ViewCtx<'a>) -> Element<'a, Message>;
}
```

Exception: `Panel::view` returns `Option<Element>` (`None` = closed), and
`Panel` additionally has `open(Kind)`, `close()` and `kind()`, used by
`RoomView` for `Effect::OpenPanel` / `Effect::ClosePanel`.

Subscriptions are mapped with non-capturing functions only (iced requirement);
`RoomView`/`App` add the server id and room id with `Subscription::with`.

### Context

`ViewCtx<'a>` (read-only, for `view`):
- `server_id`, `server: &ServerUrl`, `rid`
- `workspace: &Workspace` — rooms, subscriptions, timelines (`timeline(rid)`,
  `thread(tmid)`), presence, typing (`typing_label`), settings, permissions
  (`rustket_core::permissions::*`), emoji, drafts.
- `images: &Images` — `images.avatar(server_id, server, &Avatar, name)` returns an
  `AvatarSource` (initials until loaded); `images.get(server_id, url)` for any
  other image (attachments). Request what you will show from `update` /
  `on_changes` with `ctx.images.want(ImageRequest { .. })` so it is fetched
  right away; misses hit in `view` are fetched right after the frame. Downloads
  are size-limited; SVG is never decoded (SVG avatars show initials); raster
  images are decoded with limits and downscaled (avatars to 128 px, others to
  1600 px). Never block in `view`.
- `prefs: &UiPrefs` (density, 24h clock, real names override …)
- `connected` (realtime up), `panel: Option<&panel::Kind>`, `now: Instant`

Room messages are tagged with the session epoch by the app: results of a
previous session (after logout / re-login) never reach a component.

`UpdateCtx<'a>` (for `update` / `on_changes`):
- same identifiers, `workspace: &mut Workspace` (e.g. `add_pending`,
  `set_draft`, `open_thread`, `begin_load_thread`/`finish_load_thread` —
  newest-first offsets, paired with `RestClient::thread_messages_latest`),
  `session: Option<&SessionHandle>`, `images`, `prefs`.
- `ctx.rest()` → `Option<RestClient>` (authenticated).
- `ctx.rest_task(|rest| async move { rest.send_message(&m).await }, Message::Sent)`
  runs a REST call; the result is `Res<T> = Result<T, Failure>` (cloneable,
  `Failure::user_text()` for a localised error, `failure.error()` for matching
  `rocketchat::Error` variants such as `TwoFactorRequired`).
- `ctx.session_task(|s| async move { s.session().set_user_activity(&rid, None, &["user-typing"]).await }, Message::Typed)`
  runs a DDP call (`Session::call`, `set_user_activity`, `watch_room`, …).
- Without a session both helpers resolve to an `Unauthorized` failure.

### Effects (component → parents)

Return them in `Action { task, effects }` (`Action::none()`,
`Action::task(t)`, `Action::effect(e)`, `.with(e)`):

| Effect | Handled by | Meaning |
|---|---|---|
| `Toast(BannerKind, title, body)` | App | transient notification (strings already translated) |
| `OpenRoom(rid)` | App | switch to another room of the same server |
| `LoadOlder` | RoomView | load the next older history page (`HistoryCursor`); the timeline sees the result through `on_changes` (`changes.timelines`) |
| `MarkRead` | RoomView | automatic `subscriptions.read {rid}` (unread threads stay), only while the room is readable; one request at a time, a mark asked for meanwhile runs after it |
| `MarkAllRead` | RoomView | the explicit "Mark as read": `subscriptions.read {rid, readThreads}` |
| `OpenPanel(Kind)` / `ClosePanel` | RoomView | right panel; opening the shown kind toggles it closed |
| `OpenUrl(url)` | App | external browser; only absolute `http`, `https`, `mailto` URLs (others are refused) |
| `RecentEmoji(key)` | App | an emoji was used (picker): pushed to `AppConfig::recent_emoji` and saved |
| `CloseRoom` | App | close this room's view (e.g. after hiding the room); the room stays in the workspace |
| `ShowMessage(msg)` | RoomView | a thread reply opens its thread; otherwise the timeline jumps to the message (loading older pages if needed) and highlights it |
| `MarkUnread(mid)` | App | leaves the room (like the web client), then `subscriptions.unread`; toasts the result |
| `StartDiscussion { pmid }` | App | the create dialog for a discussion of this room (`CreateRoom::discussion_in`, `from_message`) |
| `Call(CallAction)` | App | video call: start (header), join / call back / info (`video_conf` block); routed to `crate::videoconf` |

What `RoomView` already does: `workspace.open_room` on open, keeps the
`watch_room` guard (dropped with the view when the room is closed or removed),
loads the first history page (and the next one automatically when a page held
only hidden thread replies), re-subscribes the watch and reloads a missing or
failed first page after a reconnect, reloads after `MessagesImported`, marks
the room read on open and when new messages arrive while the window is focused. The app applies every realtime event to the
`Workspace` before `on_changes` runs, so components never talk to the session
stream directly.

### i18n

`rust-i18n` with one file per component in `crates/rustket/locales/`, format
`_version: 2`, flat dotted keys with `en` and `ru` for every key:

```yaml
_version: 2
room_composer.placeholder:
  en: "Message"
  ru: "Сообщение"
```

Use `rust_i18n::t!("room_composer.placeholder")` (`%{name}` placeholders:
`t!("key", name = value)`). Every user-visible string goes through it. Keys
computed by `rustket-core` (`room_list` previews, typing labels, section names,
`PostBlock::i18n_key`) live in `preview.yml`, `typing.yml`, `sidebar.yml`;
add missing ones to your own file under your own prefix if you need different
wording. Locale changes are picked up by `build.rs` (`rerun-if-changed=locales`).

### Testing

- Unit-test component logic without iced (state + `update` with a
  `Workspace` built in the test; `UpdateCtx { session: None, .. }`).
- Visual check: `cargo run -p rustket --example snapshot -- <dir>` renders the
  real app headlessly against the dev server (see the example's doc comment);
  extend it with your component's state.

### Panel kinds (`room/panel.rs`)

`Kind::{Info, Members, Threads, Thread(tmid), Discussions, Pinned, Starred,
Mentions, Files, Search, NotificationPrefs, RoomSettings, UserInfo(username),
Invite, TeamChannels, TeamMembers, TeamInfo}` (`Discussions`, `TeamChannels`,
`TeamMembers` and `TeamInfo` are hosted by `crate::teams::TeamPanel`), opened with `Effect::OpenPanel(kind)` (opening the
shown kind closes it).

### Composer intents

`Effect::Compose(ComposeIntent)` lets any room component ask the composer for
something; `RoomView` routes it to `Composer::intent(intent, ctx)`:
`Edit(mid)`, `Quote(mid)`, `Mention(username)`, `InsertText(text)`,
`React(mid)` (emoji picker for a reaction), `ReplyInThread(tmid)` (also opens
`Kind::Thread(tmid)`), `Retry(mid)` / `Discard(mid)` (failed sends: the
single outbox path; the rows' `interact` actions only emit these, the composer
has no failed list of its own), `Forward(refs)` (quotes of messages of any
room, sent as `[ ](permalink)` lines, a comment optional). The app reaches a
room's composer with `RoomView::compose(intent, ctx)` (`App::room_compose`). The thread view routes its rows' intents to
its own composer, which only takes replies of its thread; the room composer
takes any pending message of the room (a thread reply shown in the room while
its thread is closed included).

### Room lifecycle (glue)

- `RoomView::close(ws, session)` stores drafts, sends the stop-typing activity
  (`Composer::leave`; `Panel::leave` closes the panel and retires its bodies:
  an open thread keeps its draft, closes its workspace timeline and stops
  typing with its `tmid`) and forgets a previewed room
  (`Workspace::forget_preview`). `RoomView::hide` stops typing (room and
  thread composer) when another server becomes active. Closing or replacing
  the thread panel stops its typing too (`Panel::retire(ws, session)`).
- The automatic read mark of the focused room (`RoomView::wants_auto_read`)
  runs only for messages from others newer than what was seen (last read
  mark, history loaded after the open's read mark, the server's `ls` of a
  read room), or when only `alert` is set without unread threads, so an
  unread mark made elsewhere is not undone. Own and pending messages never
  count. It runs only while the room is readable (`RoomView::readable`):
  the app sets `RoomView::set_visible` after every update (window focused,
  server active, `Screen::Server`, no view in place of the room area
  (`ServerState::room_area_taken`: a `MainView` or the contact center) or
  app dialog, the
  server's active room); the timeline must be at the bottom, not under the
  E2E cover or an expanded thread. Opening an unread room marks it once
  it is readable; becoming readable again catches up; a failed mark is
  retried on the next readable transition or subscription change. The open thread reads
  itself only while visible (`Thread::set_visible`).
- Uploads live in a registry (`room::upload`) and outlive room and thread
  views; results for a view that is gone go through `room::orphan_result`
  / `composer::orphan_result` (failed upload: toast; failed thread reply:
  marked failed). Signing out (`ServerState::reset`) aborts the server's
  running uploads (`upload::cancel_server`).
- `ServerState::close_rooms` closes the room views and returns their
  stop-typing task; `ServerState::reset` (unchanged signature) drops them
  silently.
- A room without a subscription is a preview (`RoomView::is_preview`): no read
  mark, the composer shows the Join bar; without `preview-c-room` the history
  is not requested and an explanation is shown instead; once joined, the
  history is loaded (`RoomView::on_changes`). Permalinks (`?msg=`, clicked or
  `rocketchat://`) to a channel or group the workspace does not have fetch it
  by name (`open::Target::Name`, `rooms.info?roomName=`) and open it the same
  way; a clicked link the server does not resolve opens in the browser.
- The header gets the open panel (`Header::set_panel`): menu entries open or
  keep their panel; the header buttons toggle.

### Composer (`room/composer.rs`, owned by the composer agent)

`Composer::for_thread(rid, tmid)` builds a thread composer (sends with `tmid`,
own draft and typing context); call `on_open(ctx)` when it is shown and
`on_close(ws)` when it goes away (draft). `room/emoji_picker.rs` is reusable:
keep an `EmojiPicker`, forward its messages to `update`, act on
`Event::Picked(key)` and return `Effect::RecentEmoji(key)`. Dropped files
(`window::Event::FileDropped`) reach the active room's composer
(`composer::Message::FilesDropped`).
Outbox send results are recorded per process, so a result that arrives while
the room is closed is applied by `on_open` when it reopens.

### Shared message rendering (`room/render/`)

Owned by the timeline agent; the panel (threads, pinned, search results …)
renders message bodies through it:

```rust
pub fn message_body<'a>(msg: &'a Message, ctx: &ViewCtx<'a>) -> Element<'a, RenderMsg>;
pub enum RenderMsg { OpenUrl(String), OpenRoom(String), OpenUser(String), ToggleSpoiler(String, usize), Copy(String) }
```

Bodies are mouse-selectable: `message_body_with` wraps the body in a
`rustket_ui::widget::selectable::scope` and paragraph-level text is
`selectable::rich` (a drop-in for `rich_text`; use it instead of `rich_text`/`text`
for body text so it joins the message's selection). Do not nest scopes.
Right-clicking the selected text opens the scope's Copy menu; elsewhere the message
menu opens as usual. Rows that act on a click around a body use
`selectable::click_area` (fires on a click without drag), not `mouse_area::on_press`,
which would fire whenever a selection starts. The app root is wrapped in
`selectable::press_guard` (keyboard shortcuts of a selection yield to whatever was
clicked since; one widget at most keeps the keyboard focus after a press). Hidden inline spoilers are neither highlighted nor copied.

Callers map `RenderMsg` into their own `Message` and turn it into effects
(`OpenUrl`, `OpenRoom`, `OpenPanel(UserInfo(..))`, …). New variants may be
added by the timeline agent; callers should keep a catch-all arm.

Message lists share more than the body renderer (`room/timeline/`):
- `viewer::Viewer` (+ `ViewerMsg`): interactive bodies (`Viewer::body`),
  spoilers/collapse state, downloads with progress, media opened with the
  system player, the image lightbox (`Viewer::overlay`). Every panel that
  renders messages keeps one.
- `interact::Interactions` (+ `ItemMsg`): row actions (permission-gated),
  the "more" menu, retry/discard of failed sends (`ComposeIntent::Retry` /
  `Discard`), mark unread (`Effect::MarkUnread`), start a discussion
  (`Effect::StartDiscussion`, not in the thread view, as in the web's
  `threads` context), forward (`Effect::Forward(refs)`: the app opens the
  quick switcher in forward mode, `Nav::Forward`, and the pick becomes
  `component::Effect::ForwardTo`), delete/report/who-reacted dialogs
  (overlay keys 1, 2 and 5; 3 is the lightbox, 4 is reserved for the
  reminder dialog); for `Source::Room` or `Source::Thread(tmid)`.
  `Effect::Compose` requests are routed by the owner to its composer. Menu
  entries are grouped (respond, share, organise, destructive: `Act::group`)
  with separators between the groups.
- `select`: selection mode of the room timeline (`Act::Select`,
  `ItemMsg::Pick`, at most 20): checkboxes instead of the hover toolbar, a
  bar with Copy links / Forward / Cancel; Escape clears it (step 2 of the
  server view's Escape chain, `app/keys.rs`).
- `list::{plan, row, Common}`, `row::{Env, RowFlags}`: grouping, day and
  unread separators and the `lazy` rows, used by the timeline and the thread.
- `list::Follow`: built window, bottom following and the frozen view while
  scrolled up (new messages wait below "jump to latest"), shared likewise.
- Dialogs and the lightbox are drawn by `RoomView` over the whole room
  (`Timeline::overlay`, `Panel::overlay`).

The thread view (`room/panel/thread.rs`) owns `Composer::for_thread` with
"Also send to channel" (`Composer::set_tshow`), pages replies newest first
(`RestClient::thread_messages_latest`), and marks the thread read
(`chat.readThread`) on open and, while focused at the bottom, when replies
arrive (`RoomView::mark_thread_read`, called by the app). Panel bodies that
hold workspace state are released through `Panel::retire`. The thread
reloads itself when its timeline is reset (resync, history import). Expanded,
it is drawn over the room column (max 855 px, like the web) and later threads
of the session open expanded too. `Effect::OpenPanel(Kind::Thread(t))` for
the open thread keeps it open (only header buttons toggle panels).

### UIKit (`src/uikit/`, owned by the uikit agent)

Message blocks render through `render::message_body_with` (blocks hide the
markdown body); their interactions come out as `RenderMsg::UiKit` and every
owner forwards them as `Effect::UiKit` (also panel, header, message menu,
composer app menu; the status menu uses `component::Effect::UiKit`). The app
runs them through `uikit::controller` (`Message::UiKit(sid, epoch, ..)`;
results of an earlier session are dropped). Slash commands from a composer are
`UiKitMsg::Command` effects, so `commands.run` finishes even when the room
view closed. Durable state lives in the workspace (`UiKitStore`, incl. the
widget `Scratch`); modal text editors in `ServerState::uikit`. Contextual bars
are `panel::Kind::App(view_id)` and close with their room view
(`controller::room_closed`); modals (keyed by view id), the confirmation
dialog, the floating busy pill and banners are drawn by the app
(`uikit::overlay`, `App::uikit_busy_over`, `uikit::strips`). `stream-apps`
events are consumed by the UIKit dispatcher arm; what other components need
comes out as `controller::Effect::AppsChanged { commands, admin }` (the glue
drops the composer's command cache; `admin` reloads an open admin Apps
page). `video_conf` blocks are left to the video-conference module
(`uikit::render` skips them).
### End-to-end encryption (`src/e2e/`)

One `rustket_core::e2e::E2eManager` per logged-in server, reachable from
every component as `ctx.workspace.e2e()`; `ServerState::e2e`
(`e2e::ServerE2e`) owns its lifecycle (`e2e::after_update`, called by the
app before the workspace changes are taken: start once the initial load is
in, feed changed rooms/subscriptions and settings, restart when `E2E_Enable`
turns on; `e2e::forget_secrets` on logout / server removal, after
`e2e::check_sign_out` asked the secret store and showed an unsaved generated
passphrase; `e2e::forget_keys` on every rejected token (failed resume,
`force_logout` aimed at this session), which keeps that passphrase).
- Encrypted messages are decrypted in place before anything is drawn
  (`e2e::shown`, `Workspace::rewrite_messages`): `msg`/`md`/attachments/files
  hold the plaintext, `content` keeps the envelope, `Message::e2e` a marker
  (`rustket_core::e2e::shown`, carrying a per-process nonce) that is only
  believed for messages this process processed. Use `e2e::shown::is_decrypted(m)` / `state(m)`; the original
  payload for an edit comes from `e2e::shown::raw_view(m)`. Lists loaded
  outside the workspace (panels) call `e2e::shown::process_list`.
- The renderer shows placeholders for messages that are not decrypted
  (`e2e::view::placeholder` in `render::message_body_with`).
- Encrypted file URLs end in `e2e::files::FRAGMENT` plus a per-message token
  (`e2e::files::is_marked`); the image loader and downloads decrypt them
  (`e2e::files`), and a marked URL without a known key is never downloaded
  as ciphertext. Never write their bytes to a cache. The files panel
  decrypts upload metadata with `e2e::files::process_file_items`.
- Sending: `e2e::outgoing::{mode, prepare_send, prepare_edit, upload_mode}`;
  an encrypted message is never sent or edited as plaintext (the composer
  keeps the message being edited and checks `e2e::room::check_edit`).
- Rooms seen encrypted and the answers to the question before readable text
  live in the workspace (`Workspace::encryption_memory`); `e2e::kept`
  (`App::kept_rooms`) restores them for a server's account before it can send,
  writes what changed on a thread of its own and is flushed when the app ends
  (`docs/e2e.md` §7.6.1). `e2e::outgoing::open_question` says whether a room
  asks now. A button that sends readable text sits in
  `rustket_ui::widget::settle`: it takes no press in its first 800 ms, and none
  again until then once something stood over it (`room::ViewCtx::uncovered` in the key).
- Room UI: `e2e::room` (header key icon, menu entries and dialogs kept by
  `Header`, body replacement, composer notices, `filter_actions`). Room
  components ask for the account modal with `Effect::E2e(RoomRequest)`.

### Offline cache (`src/cache/`, `rustket_core::cache`)

One SQLite database per server and account (`<data dir>/<server id>/cache.sqlite`,
`Flags::offline_cache`; off in tests and snapshots unless set), run on a worker
thread (`CacheHandle`). `cache::after_update(s, ..)` (called by the app for
every server before the changes are taken) opens it once the credentials are
known, writes what the server delivered in this session (documents of changed
areas, changed room entries, newest 100 messages of loaded timelines; E2E
messages as ciphertext only, see `docs/e2e.md` §15.1), persists the outbox and,
while the server is unreachable, seeds opened timelines without a first page
(`Workspace::seed_cached_messages`; the first page replaces them).
- Startup: a workspace without server data shows the cache
  (`Workspace::apply_cached`, `from_cache()` until the initial load, which
  replaces every cached room and drops the ones the server no longer lists);
  the last room opens with its cached messages. `RoomView::readable` and the
  thread read mark are false while `from_cache()`: cached state never marks
  anything read; it never notifies (notifications only come from the stream).
- Outbox: pending text messages (only of rooms known to be unencrypted) are
  persisted with their client ids; those written offline or still sending at
  quit are sent once online, one at a time and oldest first (a room stops at
  its first failure; `cache::send_in_order`, results as `cache::Msg::Sent`).
  Encrypted rooms wait until the E2E manager can encrypt (never downgraded).
  A failed resend checks `chat.getMessage` (the server keeps the first message
  with an id); one that may have been delivered before quitting is looked up
  first and dropped when `chat.syncMessages` lists it as deleted. Queue sends
  are registered in the composer's in-flight registry
  (`composer::outbox_start` / `outbox_forget`). Restored ones show as failed
  ("waiting for the connection") and stay retryable.
- `cache::purge(app, sid)` on logout / rejected token / removal (a cache
  still opening is deleted when its open arrives), `cache::clear_all`
  (Settings → Storage, `Effect::ClearOfflineCache`, toast on completion;
  unsent messages and drafts stay, also of a server whose cache is not open;
  the shown state is written again in full),
  `cache::on_quit` from both exit paths (window close and tray Quit: flush,
  interrupted uploads reported on the next start), `cache::view::strip`
  replaces the connection strip while cached data is shown (one strip with
  Retry).

### Inbox views (`src/inbox/`, `rustket_core::inbox`, glue `src/app/inbox.rs`)

All unreads, Catch up and Activity replace the room area like the contact
center: `ServerState::main_view = Some(MainView::Inbox(InboxScreen))` (one
slot for every such view; opening one closes the others and the contact
center, `App::open_room` closes it, Esc closes it first, and
`room_area_taken()` keeps the covered room from auto-reading, taking dropped
files or hiding its notifications). `InboxScreen::update(Msg, ws, state,
include_muted, online) -> Vec<Out>` turns input into requests (`Out::{Close,
OpenRoom, Reveal, OpenThread, Compose, Read, SetIncludeMuted, Effects}`); the
glue runs them (`Reveal`: `RoomView::show` with the local copy, no fetch;
`Compose`: `RoomView::compose`; `Read`: the read queue with `Origin::Inbox`,
All unreads without threads; `Effects` of message bodies: room-local ones open
the room). Feeds (unread messages per room, thread mentions) live in the
workspace (`Workspace::feeds`, `Dirty::FEEDS`), so live messages, deletions,
hidden messages, `ls` moves, E2E decryption and renames
(`rewrite_messages` / `rooms_with_timelines`) reach them; nothing is
persisted. `InboxState` (skipped rooms, the loader's pacing) lives on
`ServerState` for the session; `App::tick_inbox` (from `after_update`) plans
one fetch at a time (`rustket_core::inbox::load::plan`) while a view is open.
While Activity is open the sidebar Threads loader also runs with the section
off and past its row limit (`Cap::unread_all`).

### Later and reminders (`src/later/`, `rustket_core::{later, reminders}`, glue `src/app/later.rs`, `src/app/reminders.rs`)

Later is the second kind of main view (`MainView::Later(LaterView)`, the
same slot, Esc and `room_area_taken()` rules as the inbox views).
`LaterView::update(Msg, ctx) -> Vec<Out>` (`Out::{Close, Open, Later,
Reminder, Unstar, Refresh, Effects}`); rows are `Workspace::later_rows(tab)`
over the Later index (`Workspace::later_index`: starred messages from the
paced `chat.getStarredMessages` scans of `workspace::threads`, which run
whenever `Workspace::scans_starred()`, plus live updates and reminder
copies; it takes part in `rewrite_messages` and is cached as `later_msg` /
`later_scan` docs). Status, due dates (`rustketLater`) and reminders
(`rustketReminders`) are two keys of the generic service sync
(`workspace::later_sync`). `Open` reveals with the local copy
(`RoomView::show`), else `open_room_at`. The shared time picker is
`later::when` (also the message menu's reminder dialog, overlay key 4).
`app::reminders` arms one timer (at most a minute, so a suspend is noticed),
fires due reminders through `later::notify::ReminderNotifier` (foreign
notification signals are routed there by id before the calls'), sums up
missed ones once per server and closes notifications of reminders changed
elsewhere. Unstarring ("Remove done items") goes through the paced star
queue (`app::star_kept`, shared with "Move kept threads to Favorites").


### Drafts & scheduled (`src/drafts/`, `rustket_core::scheduled`, glue `src/app/drafts.rs`)

The third kind of main view (`MainView::Drafts(DraftsView)`, pinned row,
Ctrl/Cmd+Shift+D). `DraftsView::update(Msg, ctx) -> Vec<Out>` (`Out::{Close,
SendNow, Reschedule, SetText, Delete, Open}`). Scheduled messages live in
`Workspace::scheduled` (`Dirty::SCHEDULED`), never in a timeline; the
composer adds them (`Message::Schedule`, Ctrl/Cmd+Shift+Enter, only where
`e2e::outgoing::mode` is `Plain`) and shows "N scheduled" above the editor
(`Effect::OpenDrafts`). The offline cache persists them as outbox entries
with `send_at` (schema 3). Due ones become queued outbox entries
(`cache::tick_scheduled` / `enqueue_scheduled`, run in `after_update` before
`cache::after_update`, which sends queued entries also without a cache);
ones more than `MISSED_GRACE_MS` late are marked missed and open
`Modal::Missed` (`drafts::missed`); one that fell due while the rooms were
being brought up to date waits in its room after that time. Drafts are the workspace's composer
drafts; opening the view stores the open room's composer texts first. The
offline cache keeps them over a restart and a "Clear" (`rustket_core::cache::drafts`);
a draft that is not kept (encrypted room, too long, no cache) says so in its row.

### Quiet time (`src/quiet.rs`, `rustket_core::quiet`, glue `src/app/quiet.rs`)

Pausing notifications (status menu, tray, `Modal::PauseCustom`), working
hours (Settings → Notifications) and "Clear after" of the status menu. The
pause lives in `AppConfig::pause`, the busy hold and the status expiry per
server in `ServerEntry::{status_hold, status_expiry}`. `App::quiet_now()`
gates `notify::evaluate` (`NotifyEnv::paused`), the omnichannel new-room
sound and reminder sounds. `App::quiet_tick` (every `after_update`) settles
statuses one `users.setStatus` call per server at a time while the server
answers, updates the tray and arms one timer (also for scheduled messages).
### Search (`src/search/`, `rustket_core::search`, glue `src/app/search.rs`)

The third kind of main view (`MainView::Search`, same slot and Esc rules;
Ctrl/Cmd+Shift+F and the sidebar's Search row). The query string is the
state: the filter builder parses it (`SearchQuery::parse`), edits one part
and writes it back (`to_query`); `in:` is client-side (it picks the rooms).
`SearchView::update(Msg, ws) -> Vec<Out>` (`Out::{Close, Start, Debounce,
Open, Focus}`). `App::start_search` makes a `SearchRun`: local hits at once
(loaded timelines, decrypted E2E included, memory only; then the offline
cache through `CacheHandle::search`, plaintext rooms only), then the server:
one `rocketchatSearch.search` with `searchAll` when the default provider has
`GlobalSearchEnabled` (looked up once per session with
`rocketchatSearch.getProvider`), else one per room, newest rooms first, two
at a time, paced per backend (`chat.search` when another provider is active).
`App::tick_search` (from `after_update`) starts requests and arms the pacing
timer; encrypted rooms are never asked. A result opens like an inbox row
(`RoomView::show`, or its thread).

### Room bookmarks and polls (`src/room/bookmarks.rs`, `src/room/timeline/poll_card.rs`, `src/room/composer/poll.rs`)

Bookmarks are the links of the topic, announcement and description
(`rustket_core::bookmarks`), a chip row under the header (setting
`room_bookmarks`); room editors add one through the header's dialog, which
appends `[title](url)` to the description (`rooms.saveRoomSettings`). Polls
follow `docs/polls.md`: the timeline row draws `poll_card` instead of the
body, and a click is the row's `React`; the composer's chart button opens
the "Create poll" dialog, and the option reactions are added after
`Message::Sent` for that local id, or by `cache::add_owed_reactions` when the
poll arrived without its send saying so.
