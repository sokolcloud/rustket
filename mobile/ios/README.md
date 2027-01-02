# Rustket for iOS

SwiftUI app over the shared Rust core. The Rust facade (`crates/rustket-ffi`, UniFFI) is
built as a static library, wrapped in an XCFramework and called through generated Swift
bindings. The app has the terms of use, "Add a workspace", the sign-in with a password and a second
factor or in the browser, several workspaces side by side, and the list of a workspace's rooms, live and
saved, with a search, avatars and links to a room. A room shows its messages and marks them as read;
messages are written, also offline, quoted and edited. The menu of a message copies its text or its link,
pins and stars it, marks it unread, reports and deletes it, and one can react to it and see who did.
Threads have pages and a list of their own. Pictures stand in their rows and open in a viewer; other files
are loaded, opened, played and shared; photos, films and files are chosen, pasted and sent. A person has
a card, and notifications come through the push gateway.

## Begun here, not finished here

What a person of this version meets and cannot bring to an end:

- **Encrypted rooms.** Messages are written there, and answered in a thread, once the encryption password was entered. No
  file can be sent there, and no message quoted or edited. Where the server has switched encryption off, or takes readable
  messages in an encrypted room, nobody can write yet, which is said in the room.
- **A room that one is not in**, reached by a link: it can be read where the server allows it. There is no "Join".
- **Calls.** The message of a call says that there is one; it can be neither joined nor started.
- **Commands.** A text that begins as a command ("/word") is refused with a sentence and stays in the field.
- **Pins and stars.** They can be set and taken away; there is no list of them, nor of a room's files.
- **Mentions.** A name counts when it is typed whole; no names are offered.

Not there at all, so nothing begins: the search for people and messages (the room list's own search looks only at
one's rooms), new rooms and discussions, forwarding, a room's page with its members and settings, its star, hiding and
leaving it, the status, the profile, recorded voice, sharing into the app from another one, an answer in a notification.

## Prerequisites

- macOS with Xcode 26 or newer (`xcode-select -p` pointing at it).
- Rust (workspace MSRV, see the root `Cargo.toml`) with the iOS targets:
  `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`.
- XcodeGen 2.49.0 (`xcodegen` on `PATH`).

Minimum iOS: 17.0. Bundle identifier: `io.github.sokolcloud.rustket`. iPhone only for now.

**Two Xcodes.** CI has a pinned Xcode 26 with simulators of iOS 26; the owner's Mac is newer.
CI decides: nothing that only the newer one compiles, no symbol newer than iOS 17 without a
check, and no picture is right because it is right on the newer iOS only.

## Parts

| Target | What it is |
|---|---|
| `RustketCore` | the generated bindings and the Rust library, a dynamic framework: app, tests and a later extension share one copy |
| `RustketKit` | everything that is not a view: models, `ScreenRules`, `Texts`, `Sentences`, `SpokenRules`; also the package `Package.swift`, tested on macOS and Linux |
| `Rustket` | the app (module `RustketApp`, since the bindings have a class `Rustket`): views, folders, log, the scene's phases |
| `RustketKitTests` | the Kit's tests, the same ones as in the package |
| `RustketTests` | the facade on iOS, the list of the rooms on a real window, and what the app has besides views |
| `RustketUITests` | the walks |

- A view reads the Kit's models and decides nothing. `RootView` shows the one screen that
  `AppModel.screen` names. Every text goes through `Texts` and `L10n`; no string stands in a view.
- `SceneLifecycle` gives every phase to `AppModel.scene(_:)`. On the way to the background it begins
  its background task before anything else and ends it when the core is suspended or iOS takes the
  time back.
- The screens of a workspace stand under `.id(<its id>)` in `RootView`, the code panel of the sign-in
  under the number of its round. Without them SwiftUI keeps a typed password in the field when the
  same screen goes on for another workspace.
- `LeaveDialogs` and `MessageBar` lie over every screen; the bar takes room at the bottom, so that it
  covers no button.
- `NetworkWatch` reports a change of the default network to the core while there is one: another
  interface or VPN, a loss, a return. Where things begin is no change.
- `HostFolders` makes `<data>/offline` and `<data>/composer` (what was typed, see "What was typed survives") and keeps
  them out of the backup before every start of the core.
- `CoreFactory` calls `cleanFirstStart()` before the start: the keychain keeps the entries of a deleted
  app, and the core deletes them when it finds no configuration. Not in an app with folders of its own
  (`RUSTKET_UI_STATE`), which uses the same keychain: its first start would sign out the real app.
- A `rocketchat://` link goes unread to `AppModel.handleLink(_:)`. Its address can carry a token: it is
  never logged, and only the core looks into it (`ViewSourcesTests` finds a reader).
- `BrowserSession` is the only file that knows `ASWebAuthenticationSession`. The session is never
  ephemeral: "Continue from browser" needs what an earlier window has left.
- The language files (`Strings`) lie in the framework RustketKit, whose classes read them. The
  colours of `Assets.xcassets`: `AccentColor`, `OnAccent` for the words on a filled button,
  `ErrorText`, and `SecondaryText` for small grey words.
- `ScreenColumn` keeps scrolled text out of the clock: before iOS 27 with a strip of the screen's
  colour, from then on the system blurs it. iOS 26 blurs it only below a bar.

## RustketKit

Everything of the app that is not a view: the start, the terms, the background, the servers
and signing in, the room list's data, the texts. `Package.swift` builds it for macOS, iOS and
Linux, so its tests run on the real Rust library without a simulator.

```sh
dev/ios-kit.sh test      # from any directory; more arguments go to swift test
dev/ios-kit.sh lint      # swift format lint with .swift-format
dev/ios-kit.sh ios       # compiles the package for iOS 17, device and simulator (Xcode)
```

The script's head lists its environment variables. `docs/mobile.md` (Build and test) says what
it does on a Mac and on Linux, where Swift runs in a container.

| Folder | What it holds |
|---|---|
| `RustketKit/` | The package's sources; they import Foundation, Observation and `RustketCore` only, but for `Files/SystemPicture.swift` (ImageIO, CoreGraphics) and `Files/FilmExport.swift` (AVFoundation), which are empty on Linux |
| `RustketKitTests/` | XCTest. Tests with fakes, tests on the library alone, and `Flows/` against the mock server `crates/rustket-mock-rc` (skipped without `RUSTKET_MOCK`, which the script sets) |
| `Strings/`, `RustketKit/Strings/L10n.swift`, `RustketKitTests/Generated/`, `Rustket/Localizable/` | Generated by `cargo run -p rustket-l10n` and committed: never edit them (`docs/mobile.md`, Localisation) |

Rules:

- iOS 17 is the minimum and Linux knows no iOS versions: run `ios` after a change. CI compiles
  with Swift 6.3 and the SDK of Xcode 26, so nothing that only a newer compiler takes. A call that
  only a newer SDK has stands behind `#if compiler(>=6.4)` (Xcode 27); `#available` asks when the
  app runs, not when it is built.
- No facade object leaves the package. The models make their calls through the protocols of
  `Core/Calls.swift`, which tests answer with fakes.
- Rust calls an observer on its own thread: the observer only yields into a stream, and the
  main actor reads it (`Accounts/AccountFeed.swift`).
- Every awaited facade call of a model goes through `CallTracker`, and a model lets go of its calls
  in `close()`: the core ends only with its last reference. `AppModel.close()` closes the models
  first and then waits for the tracker.
- The sentence of an error comes from Rust (`Errors/Sentences.swift`); there is no table of
  sentences in Swift. A log line names an error only through `ErrorName`, never with its description.
- A test waits for a condition with a timeout, never for a fixed time that decides the result.

### Signing in and leaving

- `LoginModel` (one per account, `account.login`) makes the calls and holds what they told. The state
  of the core decides what shows: the confirmation, else the code panel while it asks for a second
  factor, else the panel of a sign-in that is in the browser, else the form. A
  password or a code is only in the field's own state, is emptied in the step that sends it, and is in
  no model.
- What takes the screen from somebody who fills in a form (a link, another workspace that is signed in) leaves there
  what is no secret, in memory only, until the person comes back:
  - the user name (`LoginModel.user`), also when the person changes the workspace. It goes when the account is signed
    in, signed out or removed;
  - the address in "Add a workspace" (`AddServerModel.leaves`), with the sentence above it when a link brought it. A
    server that was found is asked for again. The address goes when its workspace is added or the person closes the
    page. Only what has the shape of a server's address stays, half typed too: scheme, host, port and path, with no
    other sign in it (`isPlain`); everything else goes with the page. "leo:12345" stays, for it cannot be told from a
    server with its port ("leo:1234567890" goes), and a token in the path stays too, for the path can be a folder of the
    server. An address that a link brings takes its place;
  - a code that is asked for and a sign-in in the browser are the core's and go on; the field of the code is empty.
- Known: a password that is typed into the field of the name by mistake stays there until the sign-in, the sign-out, the
  removal of the workspace or the end of the process.
- Form and code are locked while a call runs. "Cancel" always works: what a call from before brings
  after it is not told, and a sign-in that succeeds all the same is revoked by the core.
- `LoginText.codeLines` makes the lines above the code's field. A code of an earlier mail that is dead,
  after too many wrong ones or expired, is not asked for.
- The same sentence twice is two events: `tries` counts the failures, and VoiceOver goes by it.
- `LeaveGuard` stands before every sign-out and removal. Both delete an encryption password that was
  not saved yet, so the core is asked first (5 s at most); a yes, an error and no answer give the
  warning. A question about a workspace that is no longer on screen goes away. Files that were not sent are named beside
  messages and drafts, also those that only stand in a sheet. A yes within the first 0.8 s that the question is in sight closes it
  and nobody leaves (`LeaveDialogs`): at the largest text it can lie where the button is that has asked, and the second of
  two quick taps would delete all this unread.
- A link to a room of a workspace whose sign-out is under way waits: what is typed there would go with it. It is dropped
  when the workspace is signed out, and opens its room when it is not. A tap on a row opens the room all the same.
- A removal runs to its end whatever the screen does and has a screen of its own meanwhile; then the
  first workspace left is shown.
- Known: the notice that the secrets of a removed workspace could not be deleted yet is lost, since its
  account is closed with the removal. The core remembers the deletion and tries again; only the
  sentence is missing, on Android too.
- When the server has ended the session, the sign-in page gives the reason, by ear as the title's value, and says nothing
  of what was typed. Android names there the unsent messages and drafts that went with the session
  (`LoginRules.lost`). Here that would be false: the core counts its own copies, and `TextStore` keeps the texts for the
  same person (What was typed survives, below).
- Known: the picture that iOS keeps for the app switcher can show a user name or a code that stands in
  its field, never a password. It can also show a text that stands half typed in a room, an encrypted one too, as it
  shows the messages over it.
- `Messages` holds what belongs to no screen, one at a time: 10 seconds each while the app is in front.
  With VoiceOver the last one stays until it is closed; one with another behind it goes after 10 seconds. Under the
  sign-in window and under the page "Select text…" the time stands, and VoiceOver hears the message only when they are
  gone. It hears none while the app is not in front (`MessageBar`). A sentence that names a room names its workspace too
  where there are several (`AppModel.named`).

### In the browser, and links

- `BrowserDriver` (`app.browser`) has one window at a time, with a number. The window *ends* when it
  gives its link or is closed, and is *gone* about half a second later, when it has left the screen. The
  link goes to the core at once; what is to be seen waits until the window is gone, at most 5 seconds.
  `cancel()` of the system's session calls nobody back, so our own closing ends the number by itself.
- It opens only over the sign-in screen of its own workspace, with no question there, and only while the
  app is in front; until then it waits. Otherwise the sign-in stays pending with its panel ("Open again").
- From the tap until the window is gone the form stays, locked. The panel comes when the window is gone
  and the sign-in can still end: the server is asked for it (CAS), or a flagged SAML ("Continue from
  browser"). Nothing can come any more: the sign-in is cancelled, back at the form, with a sentence
  unless the person closed the window (`BrowserRules.afterWindow`). A sign-in by link that the core ends
  under its window, after 15 minutes, is told as a message: no notice of the core says it.
- The state of the core closes the window: signed in, a code or the confirmation asked, the account gone.
  The page of CAS stays open by itself, and the app closes it when the next poll signs in.
- A link that brings a token signs nobody in: "Sign in as …?" asks first, since any web page can open one
  with the token of a stranger. Its "Sign in" works when the question has been on screen for a second,
  with nothing over it and no finger on it (`ConfirmGate`); "Cancel" works at once.
- A link from outside is dropped, not kept, while the terms are pending and from the tap on a service
  until the window's own link is answered. While any link is looked at, "Open again" is off: it may be for
  that same sign-in. The answer to what the window gives back shows at its own account alone and leads to
  no other screen. A link of another address of a known server is only told, an unknown server
  goes to "Add a workspace". A link to a room opens its page (The rooms, below). One
  from outside whose answer comes after the tap on a service leads nowhere.
- What another workspace brings (signed in by its poll, added at last) waits while a sign-in is in the
  browser or the workspace on screen asks for a code or a confirmation, and falls away when that one
  signs in (`AppModel.bring`, `settle`). What the person adds with the form in front of them shows at once,
  unless the window is up. Under the question whether to leave it is not shown at all. While a page is open over the
  rooms, or a link into another workspace is under way, only a message tells of it (`AppModel.show`).
- A window that iOS takes away without a word counts as closed after about a second (`WindowWatch`).
- Known: the window keeps the web session of the server. The next sign-in may come back as the same
  account without a question of the server's; another account needs a sign-out on that web page.
  The core asks a server for 5 minutes (CAS, SAML), also while the window is open.
- Known: a sign-in that waits at its panel for a link takes the first token link for its server. A web page
  that opens one with an invented token ends it, with a message unless another workspace's sign-in is pending
  too; one with a stranger's token makes it ask.
- Known: the core looks for the sign-in of a window's link among those of all workspaces. A page can so end
  the pending sign-in of another workspace, which says nothing, or make it ask "Sign in as …?" there.
- Known: a password half typed in one workspace can make iOS ask "Save Password?" over the "Sign in as …?"
  of another one that a link from outside brings up; `ConfirmGate` does not see that question.

### The rooms

`HomeStack` is a `NavigationStack` over `AppModel.places`; the list, a room's page (`RoomScreen`) and
"My account" (`AccountScreen`) are its screens. "My account" is behind one's own avatar in the bar and holds
who is signed in, the connection, "Mark rooms as read", "Log out", "Remove workspace" and the app's version. The stack is a
`PageStack`: other pages can be lost while something else moves, and SwiftUI does not ask again. iOS 26 refuses them while
an alert comes or the search field opens ("the navigation stack will not be updated" in its log); under a finger that has
the page half-way back both systems lose them (a link answers just then); iOS 27 does so in other movements too. So the
stack hears of them only when that is over, and the app looks whether they have come and asks once more. A way that a person
goes is never held, nor is a room that is tapped while the list still slides in. A test holds every stack with a path to
it. A stack that begins with a page (a link into another workspace) draws its root only on the way back, with a finger
before that way is told: so not only the root but each page, too, has a view that finds UIKit's stack. It knows for which
place it is drawn: the number of pages can be right with another room on the last one.

"Third-party notices" (`NoticesScreen`) is a place over "My account" and opens only from there; whatever closes "My
account" closes it. The line that leads there stands over the buttons, and only when the app's bundle has the file
(`NoticesFile.bundled`, asked for once): a build without the device's slice has none. The Kit reads the file off the main
actor and cuts it as Android does (`NoticeBlocks`: at blank lines, 4000 UTF-16 units at most, never within a character), a
lazy stack shows the blocks, and the text goes with the page. The titles that `packaging/notices.py` draws between two
lines of 78 "-" or "=" are headings, shown without these lines. Text can be selected within one block (`textSelection`).

- **The list is a `UICollectionView`, not a `List`** (`Screens/RoomCollection.swift`). A `List` jumps when
  its rows change without an animation, and keeps its place with one only under conditions that Apple does not
  promise. The cells draw SwiftUI (`RoomLine`) and keep no state; a line that changes is configured again,
  never deleted and added. Changes are never animated.
- **The anchor**: `AnchorRules` in the Kit decides which line keeps its place when others come, go or move:
  the first one seen that does not move itself. A line cut by the top edge keeps its lower edge, so that it
  may grow upwards. At the very top the top stays, whatever line stands there: a new first room is seen. The
  controller measures, asks, applies and scrolls, and has no rule of its own.
- **Who holds the list still.** While a finger is on the list or it scrolls, `RoomListModel` lets no newer
  list in, or a tap would open the room that has just come under the finger. The strip and the keychain's
  sentence wait too. A fold shows all the same, laid over the held list. So do the minute and the strip's
  seconds: a list that is pulled past an end meanwhile stays pulled (`AnchorRules.pull`), where UIKit alone
  would snap it back. Each hold has its end:
  - a touch, from the finger's first contact (UIKit says "pressed" about 0.15 s later) until the last finger is
    up and its tap has acted (`TouchWatch`);
  - a scroll, until the scroll view tells that it has come to rest. An end that is never told, as of a scroll
    to the top that a finger stops, is found by looking once a second whether the list still moves;
  - `letGo()` ends both when the list is no longer in front: a page over it, the background, the end of the
    session.
- **The strip** above the rooms says that they are not live, and why. `StripModel` decides when: a state that
  usually passes in a moment waits 2 seconds, counted from when there was something to say and again from
  each return to the app. It stands still with the list. It lies over the list as an inset: no row moves when
  it comes or goes, and what it covers does not count as seen. At the very top the rooms move down with it,
  so that it hides none. While the connection is lost it keeps its lines and its button from try to try: the
  countdown gives its place to "Connecting…", and the longest countdown, hidden, holds that place
  (`StatusLine.detailRoom`). At the first attempt the sentence with its reason, which the second one says, holds
  the sentence's place the same way (`StatusLine.textRoom`), and the shorter one stands in the middle of it, together
  with its countdown: an empty line between the two looks like a hole. At accessibility sizes it is the list's first line instead and scrolls
  (`ListRules.head`).
- **The connection has one voice**: `ConnectionSaid`, one per account, spoken by one task in `HomeStack`.
  The strip is plain text and no live region. Attempts and seconds are never said; "Connected" only after
  something else was. After "Retry now" nothing is said while that try runs, and how it stands two seconds after
  its end. A loss is not said before its first repeat begins, whose begin starts the wait: most heal in it.
- Presence, one's own included, is shown and said only while the list is loaded and no strip shows: before
  the first load the core calls everybody offline, and after a lost connection it keeps the last states. Once
  the strip has shown they stay away until it has nothing more to say, also over the background and while it
  waits again at the return; a return from a live session keeps them.
- "No conversations yet" needs the list's own `loaded`; before that there is a ring, or the saved rooms.
- **What a server's picture may cost.** Anybody on a server can choose an avatar, and what a file costs does
  not show in its length. So the decoder gets a file only as `PictureFile` in the Kit has cut it
  down: PNG, JPEG, GIF and WebP, told by their bytes and never by what the server calls them, without texts,
  further frames and colour profiles of unknown size. What is not understood there is not decoded, and our
  letter stays; so it does for a HEIC, whose parts can contradict each other in too many ways. The bounds stand in
  `docs/mobile.md` (Rule tables, `avatar-pictures.json`). Photos of 48 megapixels
  are far within. Measured on a Mac and in the simulator: 170 MB and a second at most, but for a WebP without
  loss, whose tables can take about 300 MB. `Pictures` decodes one file at a time in the whole app, on a queue of
  its own; a download keeps its place among its server's four until its picture is made, so that no files pile up.
- What a row looks and sounds like is decided by `RowRules`. A number is that of the unread messages,
  never of the mentions; a folded section shows what the facade says, never a sum of ours.
- **The search** is the system's field (`Screens/RoomSearch.swift`); where it stands is the system's choice, on
  iOS 26 and 27 at the lower edge. The bar stays over an open search, but on a turned phone, where bar and
  keyboard would leave no row. A screen with a bar of the system's at its lower edge says so (`hasLowerBar`),
  and the short messages stand above it.
  - `RoomListModel.searchText` is the search, nil while it is closed. The core filters: 0.3 s after the last
    letter, at once when the text is empty, one request at a time (`FilterSender`). It compares names and the
    user names of a direct message, not messages or people outside the list.
  - A list that was made for another text is never shown as the answer: until the right one is there a thin
    bar moves. Before the first load that bar shows too, and not "No room in your list matches".
  - The search has folds of its own, so that one from before hides no match. Closing it shows the whole list at
    once, with the old folds.
  - A page, the sheet, the menu and the background end no search, though the system may say so
    (`isInFront`). "Cancel", a link to a room, another workspace and the end of the session do.
  - A search that ends as a page comes can leave UIKit's field open under the page, which then opens a search at
    the return (seen on iOS 27.2, only without animations): `SearchField` closes a field without a search.
  - What came of it is said once for each text (`OutcomeWatch`), not for a later list of the same text.
- **Avatars** come through one `PictureLoader` for all workspaces (the pictures of messages and the servers' own emoji
  have others, see "A room's messages"), in memory only (32 MiB, the least recently used go first; emptied in the
  background and when the system wants memory). A picture is asked for as long as somebody shows it, four downloads at
  once for each server. After a failure that may pass (network, certificate, server) it is asked for again after 15
  seconds, doubling to 10 minutes, and when the account is online again; what cannot be shown after an hour; without a
  session or where `http` is not allowed not by itself. An answer that comes after a sign-out, a removal or a change of
  the picture is dropped.
  - Never decoded: an SVG, whatever its type says, a PDF, what says that it is no image, anything over 10,000
    pixels a side. The server's own letters are an SVG: Rust reads letter and colours out of it, and the app
    draws them. Without a picture there is a letter of our own.
  - A picture that comes draws its own row again and no other.
- **"Room list display"** (`Screens/DisplaySheet.swift`) sets groups, unread first, order and names for all
  workspaces; the core keeps them. A change holds at once, seen behind the sheet, which opens at half height,
  with the largest texts whole. A link that leads somewhere or brings a message closes it.
- **A link to a room** selects its workspace, closes the search and waits for that list. What is open over the rooms of
  the same workspace stays meanwhile and goes on as before, a room is read too (`AppModel.keepsPage`): it leaves only
  for the room that was found, and stays under the sentence when there is none. Over an open search, under a sheet, a
  menu, the page of a text, a question, a warning or a sign-out it leaves at once, as it does for another workspace,
  whose list shows. The room is found by the id, else among the rooms of the path's kind by its word, as an id or as the
  room's own name (`RoomLinks.decide`, the table `link`). Never by the name that is shown: anybody can give a room that
  of another. When the account has been online and up to date for a second without the room, the server is asked for it.
  The newest link that leads somewhere wins; whoever opens a room, a search or another workspace, follows a link or a
  quote, or goes back meanwhile drops it. A page that goes by itself, as of a room that is deleted, does not.
  While a page stays the thin line runs under its bar, and VoiceOver hears of it: one way, from the link to its room.
  Whoever goes on in the room there drops the link without a word: who types, sends, tries again, discards, agrees to
  readable text, quotes, opens the menu of a row or "Select text…" (`AppModel.goesOn`). A finger that scrolls does not.
  After 15 seconds on end without a connection the link is given up there, with "Not connected to the server."; over the
  list of the rooms it waits without an end and without a line.
  While the question whether to leave stands, the link waits: after "Cancel" it leads to its room, after a "yes" only
  when that is in another workspace.
- Dates follow the phone's region, calendar and 12 or 24 hours in the app's language (`RoomFormats`): in
  Thailand the year is a Buddhist one. Which day is "Yesterday" is counted in the Gregorian calendar. The day
  between the messages has its year only when that is not the current one of the phone's calendar (`DayRules`), and a
  quote of a message of today says the time alone (`RowContext.recent`). The time is read again every minute and at each return.
- `mobile/rules/room-list.json` holds cases of these rules that Android's tests read too. The folder is a
  resource of `RustketKitTests`, under the name `rules`; an unknown member or word fails the test.
- Nothing of a room reaches a log, a printed value or a test's failure: models and types that carry a row have
  an empty `customMirror` (`App/Unprinted.swift`).
- Known: on a small phone with a zoomed display (320 points) a room with all five marks loses the edge of the
  last one at the largest text.
- A short message lies over the list, above the search field at the lower edge, and the list's lower inset grows
  by its height: the last rows can be scrolled clear of it, and no row moves by itself, except at the very end
  when it goes.
- Known: a picture without its colour profile (PNG, WebP, a JPEG with a profile in several parts) can have
  slightly other colours, and of an animated one only the first frame's area is shown.
- Known: the pictures in memory are dropped in the background: at the return the rows show letters for a
  moment, and a message's pictures that were not on screen are fetched again.
- Known: at the largest text on a turned phone "Close" of a short message is reached by scrolling in it.
- Known: folded sections, the chosen workspace and the open page are gone when iOS has ended the app.
- Known: a picture that was changed while the app was away stays as it was until its row leaves the screen, as
  on Android.
- Known: the search field was measured on iOS 26.5 and 27 only. Before iOS 26 it is expected in the navigation
  bar, and 17.0 cannot keep the bar over an open search.
- Known: another workspace's list starts at its top, also on the way back.
- Known: that the list keeps its place was measured on iOS 27.3 only. The walks look at it on iOS 26 in CI;
  17 and 18 are open.
- Known: a row higher than the screen (the largest text on a turned phone) is held by its lower edge, which
  nobody sees: when its own preview grows, what is seen of it moves.
- Known, not measured: what each second of the strip at accessibility sizes, each minute and each change of
  anybody's status costs with thousands of rooms. The strips of workspaces that are not shown count too.
- Known: a row does not clip. Many marks piled on one letter of a name or a preview may draw over its
  neighbours.
- Known: to the eye the colour alone tells which status a dot means and of what kind an unread number is.
  VoiceOver says both.
- Known: Voice Control knows a row only by its whole sentence, not by the room's name.
- Known: at the largest text the last letter of a long word can stand on a line of its own, since the symbol of
  the kind takes room before the name, and a number of one digit is a standing oval.
- Known: after a connection that lived only a moment the old presence can stand for up to 2 seconds, until the
  strip is back.
- Known, not heard yet: what VoiceOver does while its cursor rests on the line that counts the seconds.

### A room's messages

The list and its rows are in `Timeline/`; the Kit decides what a row holds (`RowValue`, `RowFace`), which lines
there are and what stays in place, the views only draw.

- **A `UICollectionView` with a layout of its own** (`TimelineController`, `TimelineLayout`), oldest line first. A
  line is measured when its cell comes on screen; until then `HeightTable` takes it for 120 points high. The
  estimate is rather too high: as many cells are made at once as would fit by it, and each can hold a long
  message. While a room opens an unknown line counts as high as the screen: they are made one after the other, only
  as many as are seen (`cellsDrawn` counts them; the tests hold counts, not times).
- **What a person reads stays where it is**: a page above, a new message, a line that grows, a bar that comes,
  another width, language, text size or bold text. `TimelineAnchor` in the Kit names the line and its edge, and the
  controller keeps it there, in the same layout. At the end the end is kept; a line that somebody taps keeps its
  own top. When all lines get other heights, with another text size or width, the line stays that lies over the
  upper edge, a day too, with the same part of it hidden: so the way back leads to where one was, but from near the
  end: where smaller text brings the list to its end, it stays there. At large text there may be no message between the
  bars: then the next one below stays, though nobody sees it, and below the newest message the last line. A line of
  which nothing was measured before is held by nothing: a jump to one takes several layouts.
- The controller alone sets the list's insets (`cover(top:bottom:)`): what lies over the list is told to it.
- The list says when its top line is on screen, once per layout and with the number of the lines that are laid
  out (`topShown`).
- **What was seen** is told by `TimelineWitness` alone, in each frame while the list changes, and the Kit's
  `ReadingModel` decides what of it the server hears. A frame is settled when the list stands still without a finger
  or has gone exactly with the finger, slower than 800 points a second, for 0.15 s (standing still under it is slow
  too), when each line in the free area has its cell and its height, and when neither the app nor another size moves
  the lines. Where the lines stand counts, not the offset: a page above is no movement.
- The two numbers, `SettledRule`: measured with XCTest's touches in a simulator (iOS 27.3, 60 frames a second), they
  lie between a finger that reads and one that flicks. The speed is taken over the last 1/30 s.

  | | the finger moves the list for | points a second, mean | highest over 1/30 s |
  |---|---|---|---|
  | drags of `.slow`, 200 and 400 | 0.8 to 1.7 s | 200 to 400 | 230 to 500 |
  | drags of `.default` and 600 | 0.5 to 0.7 s | 505 to 610 | 690 to 950 |
  | flicks of 1000 and `swipeDown(velocity: .default)` | 0.17 to 0.22 s | 1050 | 1140 |
  | flicks of 1500 to 5000 | 0.02 to 0.15 s | 1570 to 4780 | 1700 to 3340 |

  The quickest flick moves the list in a single frame: over 1/30 s that is half its speed. Between the groups, drags of
  `.fast` and 800 (means of 764 to 790) are settled only in part and one of 1000 hardly ever. A touch that comes a frame
  late makes a drag above some 530 points a second too quick for a moment, and its 0.15 s start again; at rest
  everything is told all the same. Before it moves the list a finger rests for up to 0.08 s, in a drag of 60 for 0.22 s.
  Neither number is enough alone: a flick begins slowly, and a slow one lasts longer than 0.15 s. XCTest waits until the
  list rests before it touches it again, so a finger that catches a fling is not in the table.
- What is told has the number of the timeline whose lines are laid out (`TimelineSnapshot.viewing`), never that of a
  newer one. Lines with another number are another `TimelineView`, also when they look the same, and the list tells of
  them once more; nothing else makes it tell again. `ShownReporter`, which alone calls the core, drops lines that are
  not of the newest number, and none counts between its own `setVisible(true)` or `renewViewing()` and the number that
  answers it.
- The core takes all between two messages it was told of for seen. Where a movement has passed one that nobody saw
  (`ReportGap`), and after each movement by the app, a new viewing begins first (`renewViewing()`: the person never
  left, and the divider stays), whatever the room waits for: what a sync fills in ends what was told, and what was read
  during a cut that missed nothing counts. Also where nothing waits, since the core judges what it was told before it
  says that something does; and a question of the core to the server goes on. With another number the core can have
  kept what it was told (another handle of the room, another first unread message) or dropped it ("mark unread"
  elsewhere): so a line counts by the last number it was told with, and a gap is a message between two that were both
  told with a later one.
- Whether the list is before the person's eyes is asked anew with each frame that is told: the key window, the page
  has appeared, no push or swipe back, nothing presented over it but the menu of a message. The system tells nobody of
  its sheets, so a list at rest is looked at twice a second.
- **The menu of a message** (`RowMenu`) is a pause and no end: nothing counts as read under it, the room stays shown, and
  the divider stays (`ReadingModel.menu`). It ends every way of the list, as a finger does. The system takes the keyboard
  away for it and brings it back. A list at its end goes along with that; any other keeps what was covered of it
  (`WritingController.kept`) until neither the menu nor what a choice in it opens (`RoomOver`) is there, or until it goes
  to its end: near that it would else be moved to it and stay there. That is kept also when it was opened by ear, without
  the menu. Below the last message it is empty meanwhile, as high as the keyboard at most. Known: when the phone is
  turned meanwhile, the place is kept no longer.
- The menu holds its message's id and time. When the message is deleted under it, it stays, and a choice says that the
  message no longer exists; that is said of no other (`RoomModel.isDeleted`). When the message is only not loaded any
  more, as after a gap in the connection, the menu closes (`RowMenu.linesChanged`); a "Quote" that still comes takes it by
  id and time, as after a new start; "Copy text" and "Select text…" do nothing. A link from outside to the room on screen opens that
  room anew under a menu, as under a sheet: a list under a menu goes nowhere.
- A room of which the server says that it has no message has no list: `EmptyRoomWitness` tells that it is open, and
  nothing as seen. Without that a new group would stay unread for good.
- A room is told as shown only once its first page is drawn (`ReadingModel.hasPage`): the core marks a group that
  nobody has read yet by that alone, and with "mark read on open" any room. Not while only an error or saved messages
  are there, nor while another timeline has begun without a page. The bar and the button do not wait for it.
- A way through the room (`ScrollTarget`) is gone at once, without the rows between: `go(to:)`. A finger that
  moves the list ends it; one that only rests on it is waited for. A message that is wholly on screen is gone to
  without a movement. The end of each is told, also when there was nothing to do: the reading waits for it.
- **A text is never cut on screen.** A stack gives its parts a height, and a text that gets too little ends in
  "…" without a word: every text beside something else is `whole()`. `RowPicturesTests` finds the empty line that
  one without it leaves. Only a name of a person, a file or a card that is longer than any real one is
  shortened by its letters (`String.name`); VoiceOver has it whole.
- **What a member of a server can send** is bounded by the Kit's budget (12 000 characters of a text, 8 000 of the
  attachments, with the addresses of their cards and the hosts beside those), one meter for characters, blocks, line
  ends and runs. Android cuts a text at the same place: `mobile/rules/row-texts.json` holds both (`RowTextsTests`).
  Here a cut also splits no character that a person sees, and leaves the links in the word that it cuts as words
  alone, but for one whose host is shown: the facade has judged the whole word. Outside of the budget stand the names,
  the titles, a quote's host and a preview's site, as on Android: each is bounded by the facade (a host 100 characters,
  a site 300) and there are 32 attachments at most. An address is shown with the whole of its place, whose end says
  where it leads: a card whose place is longer than 512 characters, or whose address the budget has no room for, has
  no link, and the row's note says that something is missing. VoiceOver offers no link whose name would be such a
  place. In the views: all the bars of a quote are one shape, and a row clips.
- **Where a link leads** the facade says when its words read as another place: a run "(host)" behind or before them
  (`RunRole.linkHost`), a line under a quote's author or a card's title, the beginning of a preview's `site`. It is
  quiet and whole, and no words of the link are drawn without it. The words of a link end where a spoiler begins or
  ends: each part has its own host, on its side. The facade has read the words both ways, with the spoilers covered
  and open, so a bar takes no link away.
  It is drawn as an isolate (`RichRun.drawn`): between letters from right to left "2.example.org" would read
  "example.org.2".
- Every link of a row goes through one place, the `openURL` of `RowView`, and each one first to the core
  (`AppModel.follow(link:in:)`): the page opens the browser only when the core knows no message of this server in it,
  and not when a later tap or another page came meanwhile. The background ends every such way without a word, also to
  a message or a room (`leaveWays`): the person finds the place that they left. A link from outside waits instead, and
  then leads on to its message. One that comes while the app is on its way back waits too, until the core was told to
  go on (`LifecycleDriver.isResumed`): what is asked of a suspended core fails. The core gets the address as `URL` writes it: letters escaped (it reads them back), an
  international host in ASCII. A link that the system has not answered for yet is not opened again (`LinkOpener`).
- **A picture of a message** (`PictureView`) stands below the line of its file, in a place that the message alone
  decides (`PicturePlace`, `mobile/rules/files.json`): the sides that the sender claims, shrunk into 280 × 300 points
  and never grown, none under 16, 240 × 180 without both; in a quote or a card half of that (140 × 150, 120 × 90). A
  narrower row shrinks it further, the text size never. Whatever becomes of the picture, no line moves. It is shown
  whole, in the middle of its place. A file that calls itself an SVG has no place: it stays the line of today.
  - The pictures have a `PictureLoader` of their own (`PictureKind.messages`): the whole picture, fitted to the longer
    side of its place in pixels and never larger than the file, 64 MiB of drawn pixels. Both loaders make their
    pictures in the one queue of `Pictures`, and each has its four downloads for a server.
  - One that failed is asked for again by no clock: by a tap, by "Retry" of VoiceOver, or when the account is online
    again; a download that began before that and fails after it is made once more. What can never be shown (no picture,
    an SVG whatever it calls itself, more than 8 MiB) is not asked for again.
  - Asked for only by a row that is drawn (`RowPictures`, one for each row): one that leaves the screen wants nothing
    more, and what is under way for it ends and is kept. The place and the words of a row are drawn apart, so
    `PictureViewer` remembers for each what it showed last: a row that comes back draws whichever is behind.
  - A cell that left the screen waits with what it showed, and UIKit empties it only when memory is short. With more
    than four pictures (`TimelineCell.mostPictures`) it shows nothing while it waits: 32 large ones in each
    of two messages can take 190 MB. For all rows this would cost the scroll a tenth and more of its time.
  - Smart Invert leaves pictures and avatars as they are, and inverts signs and letters.
  - A picture that comes draws its own part anew, not the words of its row. One that fails draws the row, whose name
    for VoiceOver then ends with the reason: loading and coming are not said.
  - A tap on one that failed takes the line of its file along, so that it is large enough for a finger. In a quote
    that leads to its message and in a row with covered spoilers the tap is theirs: there it shows the sign of a
    failure and no words. A reason stands in a place only where it fits whole, without a broken word; else its symbol
    does alone.
  - A tap on one that is there, or on its way, opens the viewer (`PictureTap`), on its line and its place, 44 points high
    at least. To VoiceOver each is an action of the row, "Open picture", with its name where there are several. What is
    no picture, or none that this phone can draw, is opened there as any other file, below ("Open file").
  - Known: a moving picture stands still in its row, on its first frame. The same picture in a message and in a quote is fetched
    twice, since it has two sizes.
- **The server's own emoji** are pictures in the words of a message, in reactions and in "who reacted". Android draws
  them only in reactions; the iPhone goes further on purpose. In the words of an iPhone with iOS 17, which does not tell
  where a letter stands, they stay `:code:`. Not tried on iOS 17, nor on iOS 18 to 26.4, where the same code runs as on
  26.5: there is no simulator.
  - A picture has a square place as high as its line, in the largest text as wide as an ordinary emoji, and stands whole
    in its middle. The place is empty until the picture comes, and nothing moves then. One that cannot be had is its
    `:code:`: the block of words or the chip is drawn anew, and the list keeps its place. These words stay, also while
    it is asked for again, until the picture is there. When the size of the text changes, the picture of the other size
    stands in until the own one is there.
  - In a text the place is an ordinary emoji that nobody sees, and the picture lies over it (`EmojiWords`): a picture
    within a `Text` makes its line a fifth higher, and a tap on it does not open its link. The line through a struck one
    is drawn over it by hand. The pieces are joined in pairs: SwiftUI goes down into each sum of texts.
  - `RichRun.text` stays `:code:`: what VoiceOver says, what is copied, searched and counted. The run has the address
    beside it (`RichRun.emoji`). Code, a text that was cut and a covered spoiler have none, so nothing is fetched for
    them.
  - A row draws up to 60 of up to 24 addresses (`EmojiBudget`), in the order words, quotes and files, reactions. The
    others stay words.
  - Their `PictureLoader` (`PictureKind.emoji`) keeps 8 MiB and makes them in two sizes: 108 pixels, and 216 for those
    that stand alone in a message or in the accessibility sizes. An address that a row shows several times is one wish
    of that row for each size (`RowEmoji`); a reaction with the emoji that stands alone in its message takes the large
    one too. "Who reacted" is no part of the row and may fetch the other size. A row without them has no such object.
    They are asked for again only when the account is online again. What comes draws the block of words or the chip that
    shows it, not its row.
  - Known: they are words in the list of the rooms, in notifications, in a quote over the field and in a person's
    status, and not among the emoji to choose from. A moving one stands still, on its first frame. An emoji that the
    administrator changes under the same address stays as it was until the memory is emptied.
- **The files** (`RustketKit/Files`). `Downloads` has the downloads of an account: one for each address, with one state for the row, the viewer and whoever else shows it. One goes on when its page has gone, and
  ends with the session. A failed one begins again only by a tap, never by itself or with the connection. A word of
  one draws its own line, ten times a second at most. The core's file is read or copied, never moved or changed. Its
  path is kept in memory while the session lasts, and nowhere else; a file that is gone from the disk is asked for again.
  - The same file is the same address up to "#": what follows names the key of an encrypted one, which another number
    in its message and another start of the core change (`MessageFile.isSame`).
  - `RoomFiles.tap` does what `mobile/rules/files.json` says (`FileTap`). What was loaded to be opened opens only while
    the person is where they asked for it and has done nothing else (`RoomSurroundings.goesOn`), and no other page has
    lain over the room. `handed` then lies over the room: the page shows it and calls `close(_:)` when it has gone.
  - How a file is opened is decided by the server's type and by its first bytes, both (`FileOpening`, `FileStart`),
    never by its name. The types that the system may show are one table, `FileOpening.systems`; its copy always ends as
    the type wants it, since the system's page goes by the ending. Under `.rtf` iOS 26 shows a web page too and loads
    what that asks for, so an rtf begins with `{\rtf` and nothing before it. A text has 5 MB at most. What does not fit,
    a list of what is to be played, an SVG, HTML, XML, an archive and what is not known are only shared. An empty text
    and a PDF that the system cannot read are `HandedFile.How.unreadable`: a sentence, and "Share".
  - Another app gets a copy, `<Caches>/shared/<random>/<name>` (`CopyName`, `SharedFolder`): it goes with its page or
    sheet and with the session, and all of them at a start. A name that the disk refuses is replaced by that of its
    kind. On a Mac the Kit has no such folder unless one is named.
  - The line of a file (`FileLine`) is a button over its whole card. What the download says is drawn alone
    (`FileDetails`): no row and no cell with it. Under the name one line is always kept, and while a file loads the room
    of its longest words, so that at usual sizes nothing moves. A reason, and larger words, make the row higher: then the
    list holds its place as for any row that grows. A loaded file that is looked into or copied, or whose page is still
    on its way, stands as under way too (`RoomFiles.isPreparing`), and a second tap ends that as it ends a download.
  - A name in a menu and for VoiceOver is cleaned as that of the page is (`FileLook.spokenTitle`, `CopyName.clean`).
  - `RoomOver` shows `handed` by its number, as it does the viewer (`FilePages`): the system's page (`QLPreviewController`,
    full screen, changes nothing), its player for films, the share sheet of the viewer (`ViewerShare`), or a sheet with a
    sentence and "Share". A link in a document closes the page first and is then opened as one of a message. A film has
    no picture in picture, no other screen and no entry on the lock screen. One that breaks off, or cannot be played,
    gives way to the sentence.
  - The system reads a document before it shows its page, and shows that page, or a sheet, up to a second later whatever
    has become of the room: one that is not wanted any more is waited for and closed (`RoomOver.leave`, 6 s).
  - "Share" in the menu of a message waits until the system has told the menu's end (`RoomOver.share`): until then the
    room counts as covered, and nothing opens over it. Another file that is tapped meanwhile takes its place.
- **A sound** (`SoundModel`, `PhoneSound`) plays in its row, one in the whole app. It stops when another one or a film
  begins, and with its page, its message and its session; not when its row scrolls away or a sheet lies over the room. A
  call, headphones that are pulled out and the background hold it: it keeps its place and goes on only by a tap. The
  app takes the phone's sound (`PhoneAudio`, `.playback`: also with the ring switch off) at the first tone and gives
  it back at the end. A length that no sound has is not shown, and its bar cannot be moved; one that cannot be read, or
  breaks off, says so in its row. One that was opened and does not play now, as during a call, stands still at its place,
  and a tap tries again. A finger that rests on the bar opens no menu. To VoiceOver the player is an element of its own
  after the row (`SoundEar`), whose value is moved by swipes. A sound that its message does not call one has a sheet
  instead.
  - A file can be made so that the system reads it for hours and cannot be stopped. An MP4 with more than 8192 `moof` at
    its top is not given to it (`SoundBoxes`, which reads the headers alone: the time grows with the square of their
    number). Each other one is read on a thread of its own and given up after 10 s. At most two are read at once, whether
    or not somebody still waits; the next one waits for its turn within its own 10 s.
- **Files that are sent** (`RustketKit/Files`, `Rustket/Files`). `SendRules` has the rules of `mobile/rules/files.json`. An
  encrypted room has no button yet; a sheet that is open when a room becomes one goes by the tables.
  - The system gives a file only until its handler returns. `SendSheet.expect` makes a `FileSeat` for each chosen file,
    before the system has it; `FileSeat.take` runs on the handler's own thread and has the file when it returns. The
    rest is made afterwards: the file stands as "Preparing…", and taking it out stops the system's work too.
  - A file lies in a folder of its own, `<Caches>/outgoing/<random>/<name>` (`OutgoingFolder`), whole or not at all, in
    no backup and closed until the first unlocking. A link, a folder and an empty file are refused, as is one that is
    larger than the room takes (2 GiB without a limit) or would leave less than 256 MiB free.
  - Photos, the camera's and what is pasted go through the app's `FileCleaner`, which takes the place out of them.
    What it did not clean is never sent, and without a cleaner none of them is. A file from "Files" goes as it is.
  - **The files lie there readable while they wait, also those for an encrypted room**, and only as long as needed: each
    folder goes when its upload has left the core's list, its file was taken out of the sheet, the room or thread has
    ended, or the person signs out. A failed upload keeps its file for "Retry". At a start all go that an earlier
    process has left: the core goes on with none of them. The copy that the system's page for files makes in the app's
    folder for passing files goes as soon as ours is made; one of an earlier process goes at the start
    (`ChosenFiles.sweep`).
  - `RoomModel.sheet` is one for each room and thread and lives as long as its account's model, also while the page is
    away; its words are on no disk. They go with the last file that is taken out. The field, its quotes and an open edit
    are not touched. One call is made after the other, the words go with the first file that the core takes, and refused
    words stop the rest. While it sends it cannot be closed. What a tap agrees to is what was drawn (`SheetTap`): after
    each change of the button's meaning to "Send unencrypted", and after each sending, it rests as the button of a field
    does. When the room asks for more than was agreed to while files go out, they stop.
  - Which folder is needed only a list of an open room tells, and one that the core has not filled yet would say
    "none". So the handle of a page that was left stays open as long as a file of this app is in its list, also one that
    has failed (`UploadHandle`): its message can come by itself. The core gives no notice of a failure meanwhile:
    `OutgoingFiles` tells it then, as for a page that lies under another one. The end of a thread leaves its list as
    it was, so it is heard by itself (`UploadNews`).
  - `RoomModel.uploads` is the strip (`UploadStrip`). Its `said` is for VoiceOver, and only while the page is seen. What
    fails while something lies over it, or the app is away, is told once afterwards if it still has failed; when the page
    goes before that, and always under another page, the message of a failure elsewhere tells it instead. When the
    last file on its way has left the list it says "File sent", a moment later: the list is emptied also when the room
    ends, and the core tells of that right behind.
  - A failure elsewhere is a message with "Show" (`ShownMessage.button`, `AppModel.show`). What the end of a process cut
    off is named once, in front; nothing of it goes out by itself.
  - `AppModel.hasUploads` and `uploadsAreOver()` are for the time that the system gives in the background, from the
    tap on "Send" on. When it ends, nothing has failed: the core goes on at the return. `UploadTime` holds that background task, one for each way
    out: it ends when the files are over, the system takes it back, or the app is in front again.
  - The button "+" (`room.attach`) stands beside the field while `RoomModel.mayAttach`, in rooms and threads; at the
    largest sizes under it, where it takes nothing from the text. Its menu leads to `FileChooser`: the system's pages for
    photos and films and for files, neither of which needs a permission, and the camera, which does. `ChosenFiles`
    fills the places: each `FileSeat` ends in `take`, within the system's handler, or in `fail`. Of a Live Photo the
    picture goes. A pasted picture comes the same way (`MessageField.pastedPictures`); a text beside it stays a text,
    and only the text is pasted.
  - `SendOver` shows these pages and the sheet over the room's page, one at a time, and brings the keyboard back at the
    end of all of it if the field had it before. While the room is not the page on top nothing of it is there; the
    sheet is back with its page while `SendSheet.isOpen`. A page of the system comes from another process, a while after it
    was asked for, and holds its delegate weakly: `SendOver` keeps the `FileChooser` until the page has gone, looks for
    one on its way for 10 seconds that the app is in front, and sends one away that comes after its room has gone.
    `RoomModel.isUnderSystem` says meanwhile that the room is covered. A pull closes the
    sheet only when neither files nor words would be lost.
  - What the sheet draws is a copy (`SendLook`): from the tap on "Send", or on "Cancel", until it has left the screen it
    looks as at the tap, whatever the core has taken meanwhile. A sheet that stays shows the files that did not go, with
    why. While it sends nothing can be typed, and the field is not switched off for that: its keyboard would go before
    the sheet. One that has been told to go is told so until it has gone (`SendLook.isOver`); what is chosen meanwhile
    gets a new one.
  - The strip is the uppermost part of `ComposerView`, with a field or without, a third of the page's height at most.
    It gives way to the field, its line and one row of the list. `UploadShare` alone moves with a word of progress, so
    that only that line is drawn anew. Its buttons rest after each change of the lines, and so do those in the list.
- **The viewer** (`RustketKit/Viewer`, `Rustket/Viewer`). `RoomModel.viewer` is a page over the room beside `OverRoom`, and
  `isCovered` says that something lies there. It goes through the pictures that the drawn rows show, oldest first;
  one in a quote is shown alone. The place is the message and the number of its attachment (`FilePlace`): the
  shown picture stays while the row changes, and one that was deleted, or cut out of its message by an edit, says so
  until the person goes on. One that is not in the row has its place by its time alone.
  - Before the oldest one the room's own `loadOlder` is asked, once at a time, and the step waits for its page. The
    list under the viewer takes that page as it always does, by its hold.
  - `ViewerModel` decides what is loaded: the shown one up to 64 MiB, and the next one on the way when it is there, says
    its size and has 8 MiB at most. Whether the network is dear is not asked: nothing in the app knows it.
    `LargePictures` makes them, one at a time and at most 4096 pixels long, and holds two. In the background and
    after a memory warning (`AppModel.memoryIsShort`) it holds the small one of the row alone; one that
    is still loading at the warning is made all the same.
  - `ViewerPage` keeps the `LargePictures` of its viewer; of several the first one that lives works. Its `decode` runs in
    the one queue of `Pictures`, which makes one picture at a time in the whole app: the viewer's go before the rows'
    (`PictureQueue`).
  - `ZoomRules` and `SwipeRules` are the numbers of the gestures. `MovingPicture` walks once through the whole file, off
    the main actor and before the first frame is made, and counts its frames, whatever the file claims. It may be played
    with 2 to 2000 frames on at most 4 million pixels, nothing broken, and no frame that a still would be refused for
    (`PictureFile`); else its first frame stands.
  - `ViewerPage` is of UIKit and dark whatever the phone has: a scroll view zooms and moves the picture (`PicturePane`),
    one finger draws the neighbour in or the page down, and the room lies visible under it (`.overFullScreen`).
    `RoomOver` shows it by its number as the other things over a room, and takes the keyboard away before it; it comes
    back if it was there. A page of UIKit gives its safe area to what it hosts, so each bar (`ViewerBar`) is a dark
    ground with its words inside that area. The words of a state lie between the bars. The upper one takes 40% of the
    height at most, and less where those words have no room. If they still have none, the buttons become signs and the
    picture's own sentence comes before that of the older messages. What scrolls fades at its end.
  - A tap hides the bars after the time of a double tap, never while VoiceOver, Switch Control or the focus of a
    keyboard needs them. A picture that loads says so after half a second. With Reduce Motion nothing slides or flies.
  - `MovingPlayer` plays only the shown one and only while its large picture is in memory: on a queue of its own, in
    order, three frames ahead, each at most 2048 pixels long. After pause or "Share" it goes on where it stood, after
    the background, a memory warning or its end at its first frame. With Reduce Motion it waits for its button.
  - The sheet of "Share" is presented once and looked for every tenth of a second: the system tells of its end in some
    cases only. When it has gone, or the page under it, `RoomFiles.close` deletes the copy. A copy that fails is told by
    the viewer (`notShared`), since the messages of the app wait under it. The page keeps the keys under the sheet, and
    does nothing with them then.
  - A row without a smaller picture loads the file through `Downloads` with the name that the viewer uses: the core has
    it on the disk then, and the server is asked once. An encrypted one is loaded by each.
  - VoiceOver has the picture as one element with a zoom to adjust and an action for each thing that would do something,
    then the bars. Its frame is what the bars leave free, 44 points at least, else a finger would find it on every
    button. Afterwards it stands on the row of the last picture seen, if that is in sight, else on the one it came
    from. Keys: the arrows, escape, space.
  - Known: a list that stands at its end goes on under the viewer with what comes, as under every other page.
- **A tap anywhere on a quote with an id leads to its message**, at least 44 points high; a link in its words comes first.
  What does nothing by itself, a file, a card or a quote without an id, is a part of it, and a quote within it with an
  id leads to its own message. The outermost quote alone takes the taps and finds the innermost one under the finger
  (`QuoteTaps`): a button or a tap gesture within another one takes what is close above it too. It is the one where
  the finger came down, for a new message can move the row before the finger is up. The quote takes none while a
  spoiler of the row is covered.
- To VoiceOver a quote is an action of the row, named by its author, else by its time; two of one author by both, and
  what is still called the same, a link too, has a number after it. The name of a link begins with "Link:", since its
  words are anybody's and could sound like another action; the host that the facade names is said behind them, and
  brackets of the sender are not taken for one. A name of more than 100 letters ends behind a whole word, and a longer
  word is said with its address. Somebody who is mentioned is an action too, "@leo: User info", by the user name, once in
  a message; it opens the card. Quotes, links and mentions are at most 50 together. The double tap shows what is folded or covered
  and else does nothing: without an action of its own it would be a tap in the middle of the row, on whatever link is
  there.
- **The line that was gone to** is lit for three seconds (`ReadingModel.lit`): the ground of its cell, by the line's id
  and never by the cell, so that nothing moves and a row made anew stays lit. `TimelineCell.strength` is as much
  accent as leaves every colour of the words 4.5:1. It fades, but not with Reduce Motion.
- **The lines that lead to a thread** are 44 points high for a finger and take less of the layout (`WayRoom`): the one
  under a message lies over the lower edge of its last words, unless something in them can be tapped or all of them are
  one place to tap (covered or locked words), and what is empty above and below its own words is the same for the eye.
  "Replied in a thread" stands above picture and name of its message, at the edge of the text, and between the two the
  finger's areas end at each other.
- A covered spoiler is a bar as long as at most twenty letters; the row is 44 points high at least while one is covered.
- **A message that did not go out** (`FailedParts`) says so and why, or that it may have been sent, with another symbol.
  Below stand "Retry" and "Discard", each 44 points high and wide at least, at accessibility sizes under each other. Where
  there is no field "Retry" is grey and stays: "Discard" never comes to its place, where a finger may be on its way. While a retry waits for its turn a ring stands in their place and no line moves. The rows
  ask for that themselves (`TimelineActs.isRetrying`, `RoomWriting.isRetrying`): it is no part of `RowValue`, and only the
  rows that failed are drawn anew. The Kit asks the room at the tap: one that lands after the message was sent does
  nothing.
- **An open lock** beside the time, or at the end of the text in a row without a header, stands on a message that did not
  come encrypted in an encrypted room. The facade alone says which (`MessageRow.openLock`); the closed one is the key.
- To VoiceOver a row is one element: `RowSpoken` is its label; "Retry" and "Discard", its links, quotes and mentions (the first 50),
  "show" and the spoilers are its actions, in this order. While a retry waits the first two are none, and the label ends
  with "Sending…". After "Discard" the cursor goes to the next message, else to the one above (`DiscardedLine`), once the
  list has let go of the line; never to the field, whose keyboard would open. After one that changes the row the cursor stays and the new label is read (`Say.changed`). Days, and
  the line above the first unread message, are headings.
- At accessibility sizes the avatar stands beside the name alone, and the text has the row's whole width.
- `TimelineView` and `ScrollTarget` are also names of SwiftUI: a file that imports both writes
  `RustketKit.TimelineView`.
- Known: in the largest text the longest message that the budget lets through is up to 80 000 points high, and
  drawing it can take 0.15 s at once.
- Two rows of a group stand apart by twice a space that grows with the text: the marks above and below the letters
  of Thai or Arabic are drawn into it, and a row clips behind it.
- **No text can be selected in the list**: a long press anywhere on a row, on a link too, opens its menu. "Copy text"
  copies all of it, "Select text…" shows it on a page of its own (`TextPage`), where any part can be selected and links
  are words. Neither is there while a spoiler of the row is covered: a tap anywhere on the row shows it, but for a tap on a
  link.

**The page around the list** (`Screens/RoomScreen.swift`, `RoomParts.swift`, `RoomTimeline.swift`):

- The page keeps its `RoomModel`: the app forgets a room as soon as its page begins to slide away. It never closes
  one. Another model, and another room in the same place of the stack, is another page (`.id`).
- `RoomArea` says what stands in the place of the messages: the list, or a ring, "No messages yet", why an
  encrypted room cannot be read, why the room was not opened (with "Retry") or is closed. Messages that come
  for an encrypted room all the same stand below a short form of why.
- **A room that is only looked at**, by a link: over it is no bar of unread messages, and nothing is told as read. What
  only members can read is a sentence in place of the messages (`RoomModel.unreadable`).
- **While a link or a quote is followed**, or a room is waited for under the page, a thin line runs under the bar of the
  page on top (`WayLine`), over what stands there and without taps; with Reduce Motion it stands still. VoiceOver hears
  it after a second, once for each way, also when it leads to a room and then to its message. The view with the stack
  must not read the way: a page that goes in the same frame would stay on screen (`ViewSourcesTests` holds it).
- Known: scrolling ends the way to a message of the room on screen, not the one to another room that the server is
  still asked for.
- `RoomTimeline` is the one representable: list and composer are one page of UIKit, `WritingController`, made once for a
  model, whatever stands in the place of the messages. In an empty room somebody writes the first one, and keeps the
  keyboard when the list comes. `RoomKeeper` holds the page, makes the list where `RoomArea` is `.list`, lets it go where
  it is not, and stands between the field and the model.
- **A page of UIKit shows what SwiftUI hands it only after SwiftUI's update**, by its next layout, in the same frame
  (`AfterUpdate`; the list of the rooms does the same). A layout within the update lays out what else is new in the
  window: the bar's title, which is SwiftUI, was asked for its size in the middle of its own update and went round in a
  circle ("AttributeGraph: cycle detected"), in about one of ten runs of a link to another room. For the same reason the
  keyboard closes a turn later. The hosted tests of the room's page fail where SwiftUI tells of a circle. What a
  model has taken is therefore on the page a layout later, and a test asks for the keyboard by `RoomStage.openKeyboard`,
  which waits until a finger would find the field: one that is given the cursor before it can be written in gives it up.
- What stands above the messages is SwiftUI and lies over the page: strip, bar, note, and what stands in place of the
  messages, which ends where the composer begins and takes no touch of it. The page is told the height of the lines above and
  of a short message (`cover`), adds composer and keyboard itself, and tells of itself after its layout (`ComposerPlace`).
- `LayoutRules.roomColumn` divides what the composer leaves (`ComposerPlace.least`). The strip, the bar over unread
  messages and the note are shown only while the list keeps 44 points times the text's scale, the first of them with the
  first right to the room; with less than that there is no list at all, and nothing counts as read. The page hides
  the lines too where they would cover the list (`isTopOptional`): the bar over unread messages is there only while the list
  is, and a list that is covered by the bar would come and go within one layout, for ever. So whether the list has its row
  is decided once, by `ComposerView.fit` (`leavesList`), as if nothing lay over it, and not asked again of the places on
  screen, which are rounded.
- A line without room keeps its place in the page, without height or opacity: VoiceOver does not meet it. A UI test
  finds it in its tree all the same, with a frame over the messages, so a walk goes by the picture there.
- The bar and the button to the newest message lie over the list, and no line moves for them. One thing does:
  the message that the list has just gone to stays whole when the bar goes by that. The bar is shown once
  its height is known, or a line under it would count as seen. The button is no inset: the row under it is still on
  screen. It has a ground of its own, since rows can have any colour.
- Known: where a short message leaves less room than the button is high, the button waits until the message is gone;
  at the largest text a turned phone less than about 394 points high (404 in Thai) has no room for the bar. At that
  size a short message can lie over the bar.
- Known: the bar goes while the page slides under a swipe back or Notification Center is pulled down, and is
  there again afterwards: the room does not count as shown then.
- Known: a room whose encryption is locked and that has only older messages is not told as open and keeps its mark
  (`RoomArea`, `.locked`), since nothing of it is seen.
- The typing line has its height also when nobody types, one line, or two at accessibility sizes on an upright
  phone: no row moves for it. It is not announced.
- `room.bottom` stands in place of the field and says why nothing can be written (`ComposerLine.closed`), and behind
  it the note beside what was typed (`ComposerNote`). At
  accessibility sizes it stands at the list's end, with the note on encryption, which nobody would see above the oldest
  message, and the note beside what was typed is a line of its own below it, the list's last one (`room.note`).
- What this version cannot do stands at the start of the conversation and in "My account".
- VoiceOver reads the strip, the bar, the note, the messages, the button to the newest, the composer from top to bottom and a
  short message, in this order (`accessibilitySortPriority`): on screen the others lie over the list.
- Over saved messages the strip says so while the workspace is not online, as Android does; without a time, since the
  room does not know it.
- The key beside the room's name follows the room's own header (`encryption.marked`, `RowRules.marks`), not the list,
  which calls a room encrypted also while it asks before readable text and after a yes to it. Until the header is there
  the list's row says it. The other marks are always the list's, but for the draft's pencil: it is left out there, for
  the text stands in the field below.
- A room that is gone keeps its messages until its page has slid away. The short message says it.
- VoiceOver hears once why the room was not opened or a page did not come, and again when it fails again: the page goes
  by `RoomModel.failures`, not by the cell of the top line. What failed while nobody saw the page, since the app was not
  in front or another page lay over it, is told when it is seen again, if it still stands there
  (`RoomModel.isFailing`). So is why a message came back, and of both at once one announcement tells. Why the field has
  gone meanwhile is not told late: it stands in its place.
- Known: "Retry" goes away while it loads, and where the cursor of VoiceOver goes then is left to the system.
- Nothing that the list keeps may hold the page: the page's state keeps the list's acts, and with them every message
  of the room (`RoomTimeline.open`).
- The rows are made anew when the language, the zone, the form of times, the reader or the day changes.
- Before iOS 26 the bars of the rooms and of a room always have their ground (`barWithGround`). Not seen: there is no
  such simulator here.
- On iOS 26 whatever goes under a bar, in a page or in a sheet, has the system's hard edge there
  (`passesUnderBar`): by itself that system only dims what passes there, words could be read through the title, and a
  photo turned the title white. What stands in for that edge while the list is moved (`WritingController.upperCover`)
  has its colour there, or the bar would blink, and it stays where a strip stands below the bar: the system's edge ends
  above the strip, and words could be read between the two. iOS 27 is left as it is.
- Known: on a turned phone at the largest text the strip has no room and is not shown.
- The list's last lines can be higher than the screen. Where they leave the newest message no room at the list's end,
  the reason ends where the free area does, exactly as without the note, which is reached by scrolling; where the reason
  leaves it none either, the message ends there. A room opens so, and the button leads there (`TimelineController.newest`,
  `RevealPlace.showsNewestAtEnd`). A list that shows the newest message at its end goes on doing so whatever comes or
  grows (`FollowRules.follows`), also while the keyboard, a question or a short message leaves it no room at all.
  Whoever scrolls on to the list's end stays there and has the button again.
- Known: what has no room is below the screen then, and nothing says so but the scroll indicator.
- Known: whoever has scrolled so that the line below the newest message begins right at the list's upper end, to a point or two, is at the
  newest message again once something has taken all of the list's room and given it back.
- Known: while a phone is turned to landscape up to 198 points above the composer are empty, with the keyboard open
  415 in the first frame and then 94 (`WritingController`): UIKit moves the lines itself. At rest nothing is.

The page on which one writes (`Rustket/Composer/`; a room shows it, and the trial, `RUSTKET_UI_WRITING`):

- `WritingController` owns the keyboard, the composer and, while there is one, the list: `show(_:)` takes a
  `TimelineController` or nil, also while the keyboard moves. Field, text, cursor and keyboard know nothing of it.
- iOS 26.5 leaves the keyboard's guide wrong after a turn with the keyboard open, until that closes: 4 points of the
  composer's edge would lie under the turned keyboard. In the window of a hosted test, which is not the app's own, the
  composer would be off the screen and the list hidden. So before iOS 27 the page goes by the keyboard's own word there
  (`heedKeyboard`), and never by that of another app's.
- A page that slides in while the keyboard of another page is up, as a room does on the way back from its thread, has that
  keyboard's place in its guide until after the slide. It stands at the lower safe edge meanwhile (`isApart`), without
  the button that hides the keyboard, until the guide is down again or its own field has the focus: UIKit gives that
  back before the first frame to a field that had it, and then the page stands on the keyboard all the way.
  iOS 27.3 can leave that guide up for good when the phone is turned during the slide: the page stays at the edge then.
- `ComposerView` stands on the keyboard: hairline, who is typing, `composer.line`, the box of a thread, the row. What stands in it is one
  `ComposerValue` of words that are resolved already; for a room `RoomComposer.swift` makes it. Where the height is low the
  parts give way in this order: who is typing, a line that says so of itself (`givesWay`), the bars of the quotes but the
  first, that one down to 44 points, for the rest of it can be scrolled to, the list, what lies over the list, the line
  with those 44 points, the box "Also send to channel", and never field and buttons. All of it is decided by what the row has with one line (`least`),
  and a field that grows leaves the list the row that it has beside one line: were the list covered by a longer text, the
  bar over it would go with it, make room, and come again, for ever (`ComposerFitTests`). What was typed and stands over a
  question counts as the row while it has room under the question.
- No view keeps a text. `FieldLink` writes the model's text into the field and hears of each change, in the same turn; of
  two pages of a room, one sliding away, it does so for the newer one alone.
- Without a field its place holds nothing, or a question: what was typed, the question, one button. A text that stood in the
  field can still be read, chosen and copied (`composer.kept`). When there is a field again the keyboard stays closed. Before
  the header is known the place is kept empty: the page does not jump when it comes.
- The button under the question takes no tap in its first 800 ms before the person's eyes, nor in the 800 ms after a sheet,
  a menu, an alert, another page or the way out of the app stood over it (`QuestionGate`): a tap that was meant for "Send"
  is not the yes. A finger that comes down meanwhile makes it wait again. The same holds for VoiceOver's double tap. Known:
  the button looks the same while it waits.
- "Quote" gives the field the keyboard, as "Reply in thread" and "Edit" do (`RoomWriting.wantsField`): once the menu has
  gone, and not later when another page, something over the messages or the background came first.
- While a message or a saved edit is under way the button is off at once and says why by ear; the ring takes the arrow's
  or the tick's place only after 0.6 s (`OutLine.quick`), so a quick send does not blink.
- The quotes stand as bars under the line (`HostedLine`, `QuoteBar`), an author's name in at most two lines and by ear
  whole. Only what was before the person's eyes goes out: a tap on "Send" while the first bar was never in sight, by 24
  points at least, sends nothing, closes the keyboard and scrolls to that bar (`ComposerView.seenQuotes`, `showUnseen`),
  and the next tap sends. By ear the bar's words are told once it is in sight: nothing else says that nothing went out.
  The bars behind the first one count with it. The box of a thread is held to the same while it is on
  (`ComposerView.isAlsoSeen`): it says where the text goes, so it stands over the field and gives way only to it.
  It takes no tap in the first 800 ms after it has come, for the cross of an edit may have stood there.
- Once a question has gone, whatever took it away, "Send" is off for the same 800 ms: it stands where the yes was, and a
  second tap on the yes would send. The field takes keys at once, and Command-Return sends. "Retry" and "Discard" of the
  messages take no tap for as long after the button that hides the keyboard, the one to the newest message, and those of the
  bar over unread messages (`TimelineActs.linesMove`), and after a quote's bar has come or gone or the line with "Cancel"
  has gone, also by itself: the lines come under the finger. The button to the newest message rests with them. Known: they
  look the same meanwhile, and do not wait after the button that closes a short message, nor after an error line that
  comes by itself while the keyboard stays.
- When the field of the room on screen goes and no question comes in its place, VoiceOver hears why, once for each field
  that was there (`FieldEnd`). A room that is closed when it is opened says nothing, nor does another reason.
- After a message of one's own the list goes to its end and VoiceOver stays in the field (`ScrollTarget.isAsked`). While
  the list has no room or is not looked at, that waits until it is on screen again. What the person wished last holds
  (`ListWishes`), and a send is wished at the tap: whoever then drags the list or follows a link, a quote or the bar stays
  there when the message arrives, and whoever sends on the way to a message goes to the end. A refused message ends no way.
- By ear the page has an order of its own, list, button to the newest, composer, and says itself what is under a finger
  (`SpokenView`), for the list goes on under the others. iOS 17 asks nobody for the latter and by the order would find the
  message under "Send": there the page has no order and the system goes by what is seen. Not tried on iOS 17: there is no
  such simulator here.
- The list goes with the keyboard by copies of the composer's animations. They are made when the way begins, also while
  there is no list: one that comes on the way finds them. Known: one that comes after a list that stood at an older
  message, on the same way of the keyboard, can be some points beside the composer until both arrive.
- The list is moved on screen by a layer (`holder`). UIKit tells SwiftUI nothing of that, and SwiftUI keeps the places
  of a row's elements until it hears that a view over the row has moved. `putHolder`, the one place that moves the
  layer, says so when the list is back, or VoiceOver would find the messages where they stood on the way
  (`WritingEarTests`).
- An error that has no room above the keyboard closes it, once, when it comes: the person has sent and waits, and the text is
  in the field again. So does the line with "Cancel" while older pages load. Another wait or a note closes nothing.
  VoiceOver hears each error (`ComposerModel.failures`) that comes while the page is seen, and of a page that fails a
  message only the message's.
- What has no room in the field (`FieldRules.most`) is cut, and `composer.line` and VoiceOver say so each time, with
  `room_composer_cannot_send_too_long`: no text says it better yet. The line with "Cancel" stays all the same. The
  sentence stays until the text is shorter or has gone out, also after a tap that sent nothing. Why a message came back
  takes its place.
- When "Paste" brings no text, the system says nothing: `composer.line` and VoiceOver do, once for one paste, unless the
  person has stopped it. The line goes with the next change of the text.
- The buttons stand under the field at accessibility sizes, but not on a turned phone, where 100 points are left above the
  keyboard. The place of the button that hides the keyboard is always kept.
- Heights are asked for (`HostedView.size`), not waited for: a line that comes or goes moves the newest message in the
  same frame.
- The page tells its owner of itself (`stands`) after the layout, in a turn of its own.
- If the keyboard moves by an animation that cannot be copied, the list follows by the frame, one frame late, and the
  log says so once per page.

What the walks find on the pages by its identifier:

| Identifier | Where |
|---|---|
| `rooms.title`, `rooms.display`, `rooms.account`, `workspaces.menu` | the bar of the rooms |
| `room.<rid>`, `section.<id>`, `rooms.secrets` | the lines of the rooms |
| `rooms.searching`, `rooms.loading`, `rooms.empty`, `rooms.none` | in place of the rooms |
| `rooms.keys`, `rooms.keys.act`, `rooms.keys.later` | over the rooms: the banner on the encryption keys, its button and "Later" |
| `strip.<number>`, `strip.retry` | the strip, over the rooms and over a room |
| `room.title` | a room's name in the bar; its value: the kind, the marks, the presence. In a direct message it is a button to the card |
| `room.opening` | the ring before the first messages |
| `timeline.state` | the sentence in place of the messages, or the note on encryption above them |
| `timeline.retry` | "Retry": of a page of older messages, or of a room that was not opened |
| `timeline` | the list |
| `timeline.top`, `timeline.older` | its first line, and "Load older messages" in it |
| `day.<yyyy-MM-dd>`, `divider`, `row.<message id>` | its other lines |
| `row.<message id>.retry`, `row.<message id>.discard` | the buttons of a message that did not go out, within its row; a UI test still finds them under the ring: the end of the row's label tells |
| `row.<message id>.reaction.<n>`, `row.<message id>.reaction.more` | its reactions, from 0, and "+3" behind them, within its row |
| `row.<message id>.picture.<n>` | the place of a picture in its row, by the number of its attachment, for a walk alone |
| `viewer.page`, `viewer.picture` | the viewer; its picture, one element whose value tells place, state and zoom |
| `viewer.close`, `viewer.title`, `viewer.position`, `viewer.share`, `viewer.play` | its bars, not there while they are hidden; the button of a moving picture is named by what it does next |
| `viewer.said`, `viewer.retry`, `viewer.older`, `viewer.older.retry` | what is said of the picture, and of a page of older messages, each with its button |
| `row.<message id>.author` | the author's name in the head of its row; the row is one element, so a UI test may find it only by its place |
| `row.<message id>.busy` | the ring of a change that takes long, within its row |
| `row.<id>.file.<number>`, `row.<id>.file.<number>.state` | the line of a file, which is a button; what stands under its name. Not for VoiceOver, which has the row as one element |
| `row.<id>.file.<number>.player` | the player of a sound, for VoiceOver |
| `player.place`, `player.time` | the bar and the time of the one sound that is open, in its row or on its page |
| `file.page` | what shows a file over the room: the system's page, its player, a sheet |
| `file.said`, `file.share`, `file.close`, `player.play` | of that sheet: the sentence, its buttons, and the button of a sound |
| `sheet.menu`, `sheet.picker`, `sheet.reacted` | what lies over the messages: the menu of a message, the emoji, who reacted; each with `sheet.close` |
| `menu.<entry>` | an entry of the sheet, by its name in `MenuEntry` |
| `menu.shareFile.<number>` | "Share" of a file of the message, in the menu and in the sheet |
| `quick.<n>`, `quick.more` | the quick reactions in it, from 0, and the way to all emoji |
| `emoji.<group>.<n>` | an emoji to react with, both from 0 |
| `reacted.<n>`, `reacted.retry` | the head of a reaction in "who reacted", from 0, and "Retry" |
| `card.sheet` | the card of a person, with `sheet.close` |
| `card.ring`, `card.failure`, `card.retry` | while it is read; why it was not; "Retry" |
| `card.time`, `card.bio`, `card.message` | the local time, the text about oneself, "Message" |
| `card.said` | how the last thing that was done to the person has ended |
| `card.action.<action>` | what can be done, by its name in `mobile/rules/people.json`: `setOwner`, `mute`, `block`…; its value while it is under way: "Working…" |
| `card.report` | "Report user" |
| `report.sheet` | the sheet of a report; its "Cancel" is `sheet.close` |
| `report.field`, `report.left`, `report.said`, `report.send` | its field, how many characters are left (from 100 on), why it was not sent, "Report" |
| `bar.unread` | the bar over unread messages, its words `bar.jump`, or `bar.words` where nothing can be jumped to, and its ticks `bar.read` |
| `way` | the thin line while a link or a quote is followed, or a room is waited for under the page |
| `readrule.seen`, `readrule.open` | the two choices of "Mark rooms as read" in "My account" |
| `button.newest` | the way to the newest message; its label: how many are new |
| `room.typing` | who is typing; not there while nobody is |
| `room.bottom` | why nothing can be written, in place of the field; at accessibility sizes a line at the list's end |
| `timeline.unlock`, `room.unlock` | "Enter password", the first one also "Show password": in the panel or strip over the messages, and beside why nothing can be written |
| `unlock.sheet`, `unlock.later` | the page for the encryption password, and its "Later" |
| `unlock.field`, `unlock.show`, `unlock.words`, `unlock.words.hidden` | its field, "Show password", the words that are shown, and what stands there in a recording |
| `unlock.send`, `unlock.said`, `unlock.cleared`, `unlock.waits`, `keys.insecure` | its button; what went wrong, that the field was emptied, why the button is off, that the server has no HTTPS |
| `save.sheet`, `save.close`, `save.later` | the page with the password that this phone made, its bar's button, and "Later" |
| `save.words`, `save.words.hidden`, `save.waits`, `save.unread`, `save.again` | the words; what stands there in a recording; that the keys are loaded; that they could not be read, and "Retry" |
| `save.here`, `save.memory`, `save.memory.goes`, `save.stays`, `save.pictured` | that it is only on this device, or goes with the app; what a copy does; that a screenshot has it |
| `save.copy`, `save.copied`, `save.done`, `save.unsaved` | its buttons, and what came of them |
| `room.note` | at accessibility sizes the note beside what was typed, below `room.bottom` |
| `composer.field`, `composer.send`, `composer.keyboard` | the row; the last one hides the keyboard and is there with it |
| `room.attach`, `attach.photos`, `attach.camera`, `attach.files` | the button beside the field, and its menu; no camera on a simulator |
| `send.sheet`, `send.file.<number>`, `send.file.<number>.remove` | the sheet with the chosen files, from 1 |
| `send.words`, `send.note`, `send.warning`, `send.cancel`, `send.go` | its field, "only the first", that they go unencrypted, and its two buttons |
| `message.show` | the button of a short message that leads to a room; beside `message.close` |
| `uploads`, `upload.<number>` with `.cancel`, `.retry`, `.discard` | the files on their way, from 1; how much has gone is the line's value |
| `composer.line` | an error, a wait or a note over the field |
| `composer.also` | the box "Also send to channel" over the field of a thread, a switch by ear |
| `edit.bar`, `edit.words`, `edit.cancel` | the bar of the message that is edited, in place of the quotes: its words and its cross. "Save" is `composer.send` |
| `composer.kept` | what was typed, where there is no field |
| `composer.question`, `composer.agree` | the question in place of the field, and its button |
| `thread.bar`, `thread.bell` | the bar of a thread: its title, whose value is how many replies there are; whether one follows it, not there where nothing is offered |
| `room.threads` | the way to the list of the room's threads, in the bar of a room that has it; its value: how many are unread, and that a text waits |
| `threads.list` | the list of the threads |
| `threads.filter.all`, `threads.filter.following`, `threads.filter.unread` | the filters, its first line; the chosen one is selected |
| `threads.search`, `threads.search.clear`, `threads.block` | the search field below them and its cross, or why nobody searches here |
| `threads.row.<id>`, `threads.row.<id>.bell` | a thread, and its bell within its row; the row's value while the bell's change is on its way: "Working…" |
| `threads.loading`, `threads.empty`, `threads.retry` | what stands after the rows or in their place |
| `thread.parent.loading`, `thread.parent.retry` | in place of a thread's first message |
| `thread.replies` | the line with the number of the replies, under the first message; `timeline.retry` and `timeline.older` stand in it as in a room |
| `row.<message id>.thread`, `row.<message id>.inThread` | the ways to the thread, within a row of the room: "3 replies" under a message, and "Replied in a thread" over a reply |
| `home.version`, `home.build` | in "My account": the server's version, and at the end of the page the app's own with its build ("Rustket 0.7.0 (7)", `AppVersion`) |
| `home.missing` | in "My account": what this version cannot do |
| `home.keys`, `home.keys.act` | in "My account": the state of the encryption, and its button |
| `home.notices`, `notices.<n>`, `notices.loading` | the way to the third-party notices in "My account"; their blocks, from 0, and the ring of a file that takes long |

`room.title`, `room.opening`, `room.typing`, `room.bottom` and `room.note` begin like the row of a room: a walk that looks for
rows by `room.` does so on the page of the rooms.

### Notifications

`RustketKit/Push`, and in the app `PushCenter`, the only file that knows `UserNotifications`, and `AppDelegate`, to
which the system answers. The phone is registered with the servers, "My account" says how things stand, and a tap opens
the room of its notification. In the background the system shows what comes without asking the app.

- The system's question comes once in a process: after the first sign-in, over the rooms alone (`PushAskTests`). Not
  over the terms, a sign-in in the browser, a question or a warning of ours or the page "Select text…", nor while the app
  is not active; it comes when that is over. An app that ended under it asks again at its next start, since the system
  then still says that nobody was asked. Turning the switch on asks too, as long as that is so.
- The switch is one for all workspaces (`AppSettings.notifications` of the core). It holds at once, and the core has it
  before the registration follows it. The core writes it to the disk by itself and only logs a write that fails: on a full
  disk the next start finds the old switch.
- `PushRules.wanted` says whether the phone's token is wanted: the switch is on, the system allows it and somebody is
  signed in. It is not decided while an account is still restored or waits for the keychain: then nothing is asked and
  nothing cleared.
- Wanted: the system is asked for a token at the start, at each return to the front, when the switch is turned on, after
  the answer to the question and when the first account signs in. The question makes the scene only inactive, which is no
  return: `PushModel` looks again by itself. So does Notification Center up to iOS 26, where the person can forbid the
  notifications: a scene that is active again reads the permission, and a change of it is handled like a return. A token
  that comes is given to the core only if it is wanted still.
- Not wanted: the core forgets the token, which takes it from the servers, and the app unregisters with the system, which
  needs no server. Both once, also at the first look of a process: an earlier one may have registered.
- When the system gives no token the section says so, and the next return or another account's sign-in asks again. There is
  no timer.
- The token is in no model, no file and no line of the log (`PushToken` prints its type alone).
- The rules are Android's (`mobile/rules/push.json`, `PushRuleTableTests`).
- Apple has two services, one for builds with a development profile and one for TestFlight and the store, and a token does
  not say whose it is. So the name under which the phone is registered does: the bundle identifier, for a development
  build with `.sandbox` behind it (`PushEnvironment`). It is made of `RustketPushEnvironment` in the Info.plist, which
  is the build setting `APS_ENVIRONMENT`: `development` in Debug, `production` in Release. A Release build that Xcode puts
  on a phone over the cable gets no notifications: its development profile makes Apple's token one of the other service.
- The entitlement `aps-environment` (`Rustket/Rustket.entitlements`) has the same setting for its value, and only a build
  for a phone has it (`CODE_SIGN_ENTITLEMENTS[sdk=iphoneos*]`): a simulator with it would get an address from Apple too.
  The gateway sends to a Debug build only with a key for Apple's sandbox (`[apns.sandbox]`, `docs/push-setup.md`):
  without one "My account" says that the phone is registered, and nothing comes. With a key for production alone
  notifications are tried in TestFlight.
- A build whose setting is empty asks nothing and registers nothing, "My account" says that it cannot receive
  notifications, and the log has one line, "notifications: not in this build". One signed without a team or for an App ID
  that has no Push Notifications needs that: `APS_ENVIRONMENT= CODE_SIGN_ENTITLEMENTS=` on the command line.
- A notification that comes while the app is in front is shown only when it names no room, as the administrator's test,
  and the switch is on: the rooms themselves show what is new. Nothing is shown before the core has started, under the
  terms, or when the core reads nothing in it (`PushModel.arrived`).
- A tap waits in `PushInbox` until there is an app model: the system tells of the tap that starts the app, once, before
  the scene is active, and the core may not have been made then. The newest wins. The same identifier and date are the
  same tap; a push that the server repeats has the same identifier and a later date.
- From there a tap goes the way of a link from outside (`AppModel.tapped`): dropped under the terms and while a sign-in
  is in the browser, with a line in the log, and of links and taps the last one that leads somewhere wins. The core
  reads the notification and finds the account (`push_note_apple`); `PushRules.target` checks the ids. When it is of
  nobody here the app is only opened and nothing moves.
- Its room is looked for **in the list alone**. The server is never asked for it, unlike for a link's: whoever holds the
  phone's token can write a notification. A new conversation comes only with what the server tells after the return, so
  the room counts as not found only after 15 seconds. They begin when the core goes on and no question of ours stands,
  and anew after the background. Until then and after it what is open stays, as for a link, then with a sentence; where
  nobody is signed in its sign-in stays, without one. What the person does ends the wait as it ends a link's,
  and the line shows as there.
- A room that is on top already stays. A thread's notification opens the thread over its room; the message is not
  gone to. One that
  names no room, or one that cannot be (an id of more than 255 bytes or with a control character), opens the list of its
  workspace.
- What goes from the Notification Center by itself (`PushShelf`, `PushRules.isSeen` and `isNobodys`, `ReadElsewhere`):
  - everything, once the switch is off;
  - the notifications of a room, and of its threads, or before a thread only those of that thread, once that page has
    been before the person's eyes for half a second without a break, with nothing over it and no way to another room
    begun, and shows what the server has: the list of the rooms has caught up, the first page is the server's and not
    saved rows, and the reading is not catching up. Again when that comes true again;
  - the notifications of a room that was read on another device, all of them or none, by the newest list of the rooms
    when it is `caught_up` and has no filter: the room is read, nothing in it but the person's own is later than the
    reading, and no push was made after it (`PushNote.sent_ms`, by the server's clock as the reading is; the phone's
    clock counts for nothing). A call, an id-only push or a reply whose thread is not known keeps them all, as does a
    push without its time: from an older gateway, a server that sends to Apple itself, or one with no room for it. A
    thread's own stays. So they stay although the room was read there while a thread of it is unread, and after a call
    until the room is opened here. The list from before the background does not count at the return: the core says with
    the suspension that it is not caught up. The rule is Android's (`mobile/rules/read-elsewhere.json`,
    `ReadElsewhereTableTests`);
  - known: a message that waited here and goes out by itself marks its room read on the server. The core has the server
    mark it unread again; when that request fails or is cut off, the list says that the room is read, and the
    notifications of what nobody has seen go with it (`docs/mobile.md`, `rustket_core::unseen`);
  - what is of nobody here: it has an `ejson`, the core reads nothing in it, and its `userId` is that of no account
    here. The core also reads nothing for a workspace that was added under another address than its server names, so
    such a notification stays while its user is signed in. All of them stay while an account is restored, waits for the
    keychain or has failed. Without a `userId` it goes only when nobody is signed in.
  - An account that waits for a new sign-in, as after the keychain has lost its token, looks like one that was signed
    out: `AccountInfo.username` stays with both. Only the core still has the user of the first, and is asked by a
    payload made for it (`PushOrigin.asking`), or by `push_expected` where no user is named (`PushShelfFlowTests`).
  - One without an `ejson` (the administrator's test) goes only with the switch.
  - It is looked at after the start, at each return, when an account comes, goes or changes its phase or its user, when
    the switch goes off, for a room as above, and when a list says that a room was read until later than the list
    before did, not with every list. Nothing is looked at while the app is suspended. One look at a time.
- **The number on the icon** (`BadgeModel`, `BadgeRules`) is the sum of `unread_total` over the accounts that are signed
  in, at most 9,999; 0 with the switch off or with nobody signed in; without the permission it is never set.
  - An account counts while its list is `caught_up`. That does not depend on the search. It is false from the moment the
    connection is lost or the core is suspended until what was missed is in the list, so also for an account that is
    away or offline. Until then the icon keeps what it shows, which the last notification may have brought.
  - A server that does not answer holds the number back only until a try to connect has failed, at most 15 seconds from
    the return, the start or the loss of its connection. From then on its last list counts, or nothing when there was
    none. The loss itself is told as the first `reconnecting`, before any try, and is no failure.
  - An account that is still restored or waits for the keychain holds it back without a limit.
  - It is set when it changes, and once after each return, since the system sets it with every notification. What the
    icon shows is never read. The time in the background lasts until a number under way is set.
  - **There are two ways of counting.** The server writes into a push the unread of every room that is not archived. The
    app leaves out rooms that are closed, those whose unread status is hidden and service rooms. So the number can jump
    when the app is opened.
- **A sign-out that no server confirmed**: the server may go on sending to this phone. Where it may hold the phone's
  address (it was registered, on its way or refused) and the phone shows notifications, that is said in place of the
  sentence that the sign-out was not confirmed (`PushLeavingTests`). "Remove workspace" signs out first and waits for
  the server for at most 10 seconds, then removes whatever came of it, and says the same sentence once. After "Sign out"
  the sign-in is there before the server has answered: a removal from there waits for that same answer. A removal that
  fails says only that, and the next one says the sentence. Known: an app that ends within those 10 seconds still has the
  workspace, signed out, and what was typed in it.
- No line of the log holds anything of a notification (`PushTapFlowTests`).
- `RUSTKET_UI_PUSH_TOKEN` and `RUSTKET_UI_PUSH_FAIL` (The walks) stand for Apple's answer. A walk without them has no
  notifications at all, and "My account" says what it says on a phone. Passes 23 to 25 have them. No walk shows what
  goes through Apple, a locked phone, a tap on one of a room that comes late or never, a
  permission that is changed in the settings, or two workspaces that share the number; the Kit's tests have the last
  four.
- `check-push.sh`, the app's last build step, compares the entitlement and that word in a build for a phone: both
  absent, or both the same. Otherwise the build fails, since the phone would only stay silent. It reads the entitlements'
  file; what the signature holds in the end is read back by the release (`packaging/ios/sign.sh`).
- The core takes the token from a server only in a session that is ready, also when the notifications are forbidden in
  the system's settings: that is seen at the return, before the session goes on. Without a session it keeps the token
  in memory and removes it in the next one, and never writes it down. Known: when the app ends before that, or the
  notifications are forbidden while it does not run, the server keeps it and goes on sending until Rustket's gateway
  hears from Apple that the token is gone. The phone shows nothing: the app has unregistered.

### The keys of encrypted messages

The core has the keys and opens the messages; the app asks for the password (`RustketKit/Encryption`,
`Rustket/Encryption`).

- **What is said** is decided by `EncryptionRules` alone, by the tables of `mobile/rules/encryption.json`
  (`EncryptionTableTests`): the banner over the rooms, the row in "My account", the panel or strip of a room, the words of
  a locked message, and what a tap opens.
- **`EncryptionModel`**, one for each account, keeps the last state that was not `Loading`. The keys are loaded anew
  after each return of the app, which takes from 60 ms to many seconds: until then everything stays as it was, a tap
  does nothing, and only after half a second do the buttons look so. `HeldRoom` does the same for the header of a room,
  the key beside its name and the state of the room's own key included. "Later" takes the banner away until the state is
  another one; the row in "My account" stays.
- **"Retry"** takes a tap in every failure, and is off only while a retry of ours runs, as the table has it, and while
  any load of the keys lasts longer than half a second, the core's own tries too. After a failure of the server or the
  network the core tries by itself too, after 5 s, doubling to 5 minutes (`retrying`): a tap takes the place of that
  wait, and never doubles a try that is under way.
- **The page for the password** (`UnlockSheet`, `UnlockModel`) is one for the whole app (`AppModel.keysPage`), wherever
  it was opened: from the banner, "My account", the panel or strip of a room, the line in place of its field, or a
  locked message, all of which is one place for the finger. In a room it covers what a card covers (`KeysOverPage`). A
  link or a notification that leads elsewhere takes it away; so does a sign-out. When the keys cannot be loaded while it
  is open it stays, with what was typed, and says why its button is off. Closed while a password is checked, a short
  message says how that went, but nothing when the encryption was switched off in that moment. Over a typed password
  only "Later" and VoiceOver's gesture close it (`mayGo`): the pull that puts the keyboard away is the one that takes a
  sheet away.
- **The state decides how an unlock went** (`UnlockEnd`), not the answer: a session that ends in between answers "not
  connected" though the keys may be open. When neither tells, the page waits up to 10 s for the next state.
- **The password** stands in the field, in `Secret` (which prints nothing and is no `String`) and in the call. It goes when
  the page closes, when it was right or wrong, and when the app goes to the background, which the page says afterwards.
  - `SecretField` is UIKit's, since SwiftUI's makes a space of a line break at the end of a paste, and drops everything at
    the first letter after another tap. A paste loses the line breaks at its ends and nothing else. More than 1024
    UTF-16 units are not taken at all: a password that is cut is a wrong one. It has no content type, so that the system
    asks nobody to save it.
  - `SecretWords` shows it. It is taken away at `UIScene.willDeactivateNotification`, before the system takes its picture
    for the switcher, and stands for a sentence while the screen is recorded or mirrored. Known: a screenshot has it.
- **The password that this phone made.** Signed in with an account that has no keys yet, on a server with encryption
  on, the core makes keys and a password of twelve words, and keeps it until the person says that it is saved. The
  banner says so and cannot be put off, also for a password that an earlier test version made and never showed.
  Deleting the app loses it without a word.
  - **Its page** (`SaveSheet`, `SaveModel`) takes the place of the one above, by the same ways and the same rules, but
    for the locked messages, which no saving opens. It lies over the whole screen, and closes when the state is
    another one than `PassphraseToSave`, except `Loading`. To VoiceOver nothing is under it, and a search or a message
    under it gives the keyboard up first: UIKit would leave it over the page.
  - **The words** are asked for when the page is before the person's eyes and dropped when it is not: at
    `willDeactivateNotification` of its own scene, in `Loading`, with the page. Each return asks the core anew
    (`encryption_passphrase`), and only the answer to the last question counts. The empty box keeps their height. After
    half a second without them the page says that the keys are loaded, and its buttons look off.
  - **"Copy"** is `Clipboard.put(_:lasts:)`: on this device alone, and the system takes it away after 10 minutes, also
    when the app has ended. The app neither reads nor clears the clipboard, and says "Copied" no longer than that.
  - **"I saved my password"** works once the words were in sight on this page or were copied, and rests while the screen
    is recorded or shared and they are hidden. It asks once more, by `QuestionAlert`: at the largest text the yes lies
    where the button was, and works only after 0.8 s, so a second tap is none. Then the core forgets it, which it
    finishes whatever becomes of the page; the call belongs to `EncryptionModel`, so a page that is opened again
    meanwhile is busy too. "Later" and the close button wait for it 10 seconds. A failure stands over the button, which
    is "Retry" then, or is a short message once the page has gone.
  - A word that is wider than a line gets a hyphen from the system. So `SecretWords` takes the next smaller text size
    where the longest word needs it, which is on a phone 320 points wide at the largest text.
  - A screenshot with the words on it is told (`userDidTakeScreenshotNotification`), on the page and by voice; not when
    they are scrolled away or hidden.
  - When the keychain cannot be used the page says above the words that they stay only until the app is closed.
  - **Before leaving** the warning names it, and has a third button that opens the page instead, when it can be shown:
    the state is `PassphraseToSave` at that moment, in the workspace on screen. Nobody is signed out, and the way out
    begins anew. A link that waited behind the question is let go of then, as by every page that is opened by hand.
    Asked while the keys are loaded, the warning waits for them, no longer than the 5 s that the core has to answer.
    A workspace whose session has ended says that it is shown after the next sign-in; else the warning
    says that a password may go.
  - Known: on iOS 27 an alert of the system does not make the scene inactive, and the words stay beside it.
- **The room stays where it was read** when its messages open, which it does in several steps: the strip leaves, the
  messages wait for the room's key, the texts come. `TimelineController.keeps` holds one line by its upper edge through
  all of them: the message that was tapped, or the first one that was seen whole when the page was opened by a button.
  It lets go once no locked message is on screen (`keepsOn`), when the person scrolls, with a finger or without, or when
  the page has gone and nothing opens. A room that is encrypted no longer does not say whether its old messages will
  open: there the next new message or the keyboard ends it. A list that stood at its end stays there, unless a message
  above the newest one was tapped. VoiceOver goes back to the message that opened the page. Known: a room whose key
  comes from another member while it is read, with no page open, still holds a line anew at each step, and a message
  that the strip had covered can push down what is read. After other text sizes under the page the line is back where it
  was; after a phone that was turned there and back it is on screen, but not at the same place.

### Writing in a room

In `RustketKit/Composer/`; the page is above. `RoomModel.writing` is what a page needs of it: the room's composer,
"Retry" and "Discard" of a row, and what VoiceOver says.

A page is a `Chat`: a room, or a thread of it. Each has a composer, a line, an edit, texts, unsent messages and handles
of its own. By the room alone, for all its chats together, go the rights, whether it is encrypted, its end, its name,
its mark in the list and how long its texts are kept. Below, "room" stands for the page where it is about a field, a
line, a text or a handle. What is a thread's alone stands under "Threads".

- **Whether one may write** is decided by `ComposerLine.of` alone, with the newest header, in this order: the person's
  rights (no member, archived, muted, read-only, blocked) with their sentence; what the encryption waits for, the
  room's key also where the server would take readable text without it (`SendAvailability.keyBlock`); the question; an
  encrypted room where nothing is encrypted any more, which has no field yet; else the field. A message that is
  there can be quoted and edited only in a room that is not encrypted (`ComposerLine.ofRows`). `SendCall` alone calls
  `send`, `retrySend` and `writeUnencrypted`, and asks the line once more directly before.
- **The question.** A room whose encryption was switched off asks before anything readable goes out
  (`SendAvailability.askUnencrypted(roomOff)`): `ComposerLine.question` stands in place of the field, with
  `ComposerLine.text(of:)` and the button `L10n.e2e_ask_agree`. The yes is `RoomWriting.agree(why)`, one at a time
  (`isAgreeing`), and only while the newest header asks exactly this. It sends nothing: what was typed stays, and goes
  out by the next tap. Until then nobody can send or retry. A refused yes is told as a message, but not of a room that
  was left or has ended. The core remembers the yes until encryption is back. The empty field then says that it is not
  encrypted (`ComposerLine.placeholder`). The other two reasons belong to rooms that are encrypted: no field.
- **While the keys load**, as after each return to the app, the field is held (`ComposerLine.held`): nothing touches its
  text, cursor, composed word or the keyboard, and it takes letters. "Send" with its key, "Save", "Retry" and "Send now"
  are off. After a second online the line over it says so, and VoiceOver once. What is drawn is `DrawnLine`: a field that
  would close for the keys waits a second for them to come back, one that closes for a right of the person's does not,
  and a closed line is not opened by keys that only load. Each tap and each call asks the newest header all the same.
  The question, which is of a room that is not encrypted, gives way to the held field once the header says encrypted.
  A text or a "Retry" that had its tap before the keys went waits in the line (`OutLine.keysLoad`) and goes out once they
  are there, encrypted or not at all. After `OutLine.longest`, also when they load still, as without a network, or when
  the line closes for them, it does not go: the text is back in the field, and both say so.
- **The lock** in the field (`EncryptionRules.mark`) says that what is typed goes out encrypted. It is no element of its
  own: its words end the field's name. It stands before the text; where the buttons stand under the field it is among
  them, and the text has the whole width. Known: on a turned phone at the largest text it takes some 25 points of a wide
  field. When it goes while a text stands there, "Send" rests for 800 ms and VoiceOver says once what holds now. A field
  that was open to readable text and is held since shows no closed lock (`DrawnLine.isHeldOpen`) until the header says
  encrypted.
- **A tap counts for the lock that was seen.** `FieldTap.onlyEncrypted` goes with the text through everything that it
  waits in, and with "Retry" and "Send now", into the call; only another tap takes it away. The core refuses such a
  text where it would go out readable (`EncryptionChanged`): it is back in the field with that sentence, or its row stays.
- **What the field gives out** in an encrypted room, or of a text that was typed in one: "Copy" and "Cut" are this
  device's alone (`Clipboard.put`, without an end), and the text cannot be dragged. "Copy text" of a message of ours
  that the server has not given back is so too when it was typed in one: the core marks it as encrypted only
  afterwards (`RoomWriting.staysHere(unsent:)`). Undo is emptied after "Send", as everywhere, and when the field's
  text stops being a secret one (`RoomTexts.freed`), or shaking the phone would bring it back into a field that is
  none. Keyboards of other makers stay allowed there: who installs one trusts it with every text. The system's own
  menu of the field ("Look Up", "Translate", "Share") is not restricted either.
- **The field owns the text while somebody types.** It tells each change with the version it was written from last, and is
  written only with a greater one, in the same turn of the main actor. A new field is announced first
  (`ComposerModel.fieldIsNew`), or the first key in it would take a kept text away; what an older field still tells or
  sends counts no more. `ComposerText` does to a text that was told with an older version what the app has done since:
  what came back stays in front, what went out is cut off.
- **A word that is being composed** (Japanese, Pinyin, Hangul) is told with every change too, beside the text without it,
  by which the app's writes are merged. A new field takes it into the text (`fieldIsNew`), as does the end of a field
  without another one (`FieldLink.ends`); a text that came back and waits stands before it, on a line of its own. A
  write into the field, a send and the end of the word forget it. Where the field can no longer be written in, the word
  is ended first.
- **A text is in one place that a person can reach.** At the tap the field has emptied itself, and the model keeps the
  text until the call has returned: then it is a row, or stands in front of what was typed since. What may not go out,
  and what nobody has seen as a whole, comes back at once and makes no call.
- **Three endings.** Sent: the server gave the message back. "Not sent": it refused it, or it never left the phone. All
  else is "may have been sent" (`MessageRow.maybeSent`), and so is a call that ends without the core's own refusal
  (`SendFailure.isCertain`): its text comes back with that sentence, unless a new row of ours with these words is
  there. In doubt the text stands twice.
- **What waits goes out by itself** (`Delivery.waiting`; the core's rule, "Sent by itself" in `docs/mobile.md`):
  written without a connection, behind one that waits, or after a send that failed in passing. Its row says what it
  waits for, in grey and with a clock (`FailedLine.mark`), and offers "Send now" and "Discard"; no "Send now" while it
  waits for keys. Only where the person has agreed to readable text does one that waits for the room's key have it,
  for it goes out unencrypted then, and says so. A message that was to go out encrypted never goes out readable:
  "Retry" is refused with that sentence, and one that the core has given up for it says so and has no "Retry"
  (`isSealed`), as has one whose "Retry" the core has refused for it (`OutLine.sealed`), until the room is encrypted
  again. What waits holds up nothing in the line of the room. Only what the server refuses has failed, and what was
  tried in vain for minutes. By ear a message that waits is told of once, however often it is tried (`FailedSaid`).
- "Retry" and "Send now" are on only where there is a field, "Discard" always (`FailedAction.isOn`). A refused one is told
  only of a row that is still not sent.
- The ring of a retry stays until a timeline is drawn that shows what became of it (`OutLine.hasRing`), or until the
  retry has ended without being taken: its buttons never come between ring and "Sending…".
- After a "Discard" no other one takes a tap for 800 ms (`QuestionGate.delay`), by VoiceOver neither: the message before
  comes to the place of the discarded one, its "Discard" under the finger. "Retry" does not wait.
- Several messages are told by ear by their numbers, "not sent" first, then "may have been sent", then those that wait.
- **One line for each page** (`OutLine`): a send or a retry starts only when no message of ours is on its way in the
  newest timeline. For a new message the core has an order of its own by now: it puts one behind the one before it that
  is on its way or waits (`send_queue::ahead_of`). The line is still needed for a retry, which the core lets go beside a
  new message that is on its way; so that whether one may write is asked with what became of the message before; and to
  know what a room that is left still waits for. The place in the line is taken at the tap and given back when the row
  is known, so there is no gap before the first timeline that shows it. `SendCall` looks once more directly before the
  call. While the line is busy the button waits; a retry waits in it, in the order of the taps.
- **No tap that waits in the line acts hours later.** When its turn comes more than `OutLine.longest` (95 s) after the
  last start in the line, or after its own tap if that was later, no call is made. The row of a retry is as
  before, with its buttons, and a message says that it was not sent. A text comes back with that sentence. The clock decides at the moment of the
  turn. 95 s is what one retry can take in the core and a little more: 2 s for the disk, 10 s each to ask for the
  message and for its deletion, 60 s for the request, 10 s to look into a refusal.
- Known: on a bad network "Send" stays off until the message before has settled, for up to 95 s, although the core could
  take the next one at once. A later step.
- `Composers` holds a composer and a line for each `Chat` of an account: both outlive the page. `RoomExit` is the way
  out of one handle; a room that is left and opened again has two, in the same line.
- **A room that is left** while its line is busy keeps its handle (`LeftRooms`, by `RoomModel.handOver`) until its
  messages have settled, at most `OutLine.longest` after the last start: without the handle "Send" and at once Back
  would send nothing. One message then names the room if something was not sent or may have been, also a retry that
  was given up; none if the room is open again. That time runs out only while the app is in front and begins anew when
  it comes back there: in the pocket the core sleeps and the clock does not. It makes no old tap young. Of a message
  that waits to be sent by itself nothing is told, for the list says it of the room; the newest handle stays as long
  as it waits, so that its text is kept until the server has it, and a refusal is told. A text that came back is told
  of without waiting for that one, once nothing of the room is in the line (`LeftRooms.tellCameBack`).
- **A room under another page** keeps its page, but nobody sees its rows or its field: what fails or comes back there is
  told by the same message once nothing of the room is in the line (`RoomWriting.tellMissed`), also a text of an earlier
  handle or from before; and by ear by the row when the page is seen again. What happens in the background, or under a
  question, is told only if the room is not on top at the return.
- **A room that ends after it was left** takes its messages with it, those of its threads too: `mobile.room.left_gone`
  says so, once, if something of it was not known to be sent. So does a call that is answered with `UnknownRoom`, which
  mostly comes before the room's own word. Not when its page was open and has said that the room is gone, and not at the
  end of a session.
- A text that comes back while its room opens again a short message tells of too, although the field shows it already:
  the room may not open, or be left before it has.
- Known: a person who is removed from a room at the moment of the tap may read "Open the room to try again": for a moment
  the core refuses the message as in a room where they may not write, and says only then that the room is gone.
- `SendingTime` is the system's time in the background, one for each busy line. `App/SystemTime.swift` implements it with a
  background task for each start, apart from that of the suspension; a task ends once, also when iOS takes it back. Each
  start asks for it, but not after the system took it back, until the next tap or the return to the app.
- `AccountModel.end` empties the memory at once, composers and lines: at the tap on "Sign out", when a session ends,
  when a workspace is removed, and in `AppModel.close()`. A removal that fails takes nothing. A dropped composer takes no
  text and no room any more, whatever its field still tells; whoever comes next has another one. What it means for the
  disk is in "What was typed survives".
- `mobile/rules/composer.json` holds what the apps share, and `ComposerTable` reads all five lists. The iPhone departs from
  `older` in two places (`QuoteRules.needPages`, `QuoteRulesTests`). A tap on "Send" asks for older pages also after one
  that has failed: it is a new wish. And when one of the quotes is gone, no page is asked for the others, and the refusal
  says that it is gone, not that a message is not loaded: the core refuses the message anyway. Not in the table, since the
  apps differ: no connection, no session, a room whose handle is gone.
- Known: a refused text that comes back while the first word behind it is composed stands before that word without a line
  break: the field had nothing in it when it was written.
- Known: a text like `/word` cannot be sent, since commands do not run
  here. Nobody counts the letters: the limit is known only from the refusal. A row may change its place when it is
  sent, for it then has the server's time. A message that the server has stored and refused all the same reads "not
  sent" until its copy comes. The server marks a room as read when one writes in it, so the unread line may go.

### What is done with a message

In `RustketKit/Changes/`, on the room through `RoomModel+Changes.swift`.

- A change (a reaction, a pin, a star, "Delete", "Mark unread") belongs to its account: `AccountModel.changes`. The page,
  the background and another room end none. It is asked for once for each tap, one of a kind at a time for a message, a
  reaction by its key or its emoji. Its failure is told once, with the room's name when that room is not on top; a session
  that has ended tells nothing. A sign-out keeps the ends back until its answer, and tells them if it is refused. "Mark
  unread" is asked for each time, since the room was read again in between.
- **"Gone" is believed only of a message that is gone.** The core answers `MessageGone` for every message that its
  timeline does not hold, also for one that is only not loaded, as after a gap in the connection. The timeline tells the
  two apart (`TimelineSnapshot.standing`): a deletion of a deleted message is done; of one that is not loaded nothing is
  asked, and the person is told that it was not done.
- **A handle is not detached while a change of it is under way** (`HeldDetach`). The core refuses what is asked after
  `detach()`, and a Swift task that asks need not have run when the page goes: `beginChange()` comes before the task.
  The core is told all the same that the room is hidden (`ReadingModel.end`).
- Whether a failed change may have been made is asked only of `ChangeFailure.mayHaveHappened`.
- What is on its way of a message is a small object of its own, `MessageState`. The row holds it: all who ask for the same
  message get the same one, and only what reads it is drawn anew. The account keeps no strong reference but for a change.
- **The menu** (`RowMenu`). A long press asks the core once (`RoomModel.openMenu`); the system asks for the menu about
  half a second later and gets what has come by then. Nothing is added to an open menu: an entry could come under a finger
  on its way to another. Without the core's answer, or after an error, the row's own entries stand there with "More…" as
  the last one, which opens all of it as a sheet. Each opening gets its own answer or none, and `MenuOpening.whole` is
  always run. An answer that comes too late serves the sheet, and the next opening as long as the message is the same.
- The six quick reactions and "Add reaction" stand in two inline menus of small elements: in one the system draws only
  four beside each other, and a palette hides its end.
- **One thing lies over the messages at a time** (`RoomModel.over`): the sheet of the menu, the emoji, "who reacted", the
  question before a message is deleted, the page of "Select text…", or a question about an edit (`EditQuestion`), which
  waits until nothing else is there. `RoomOver` shows it with the room's page as its
  owner, and shows the next one once the last has left the screen: an entry of the sheet closes that first. All go with
  their message, and the sheet of the menu, the emoji and the question also with its row, for without that the core does
  nothing. They go with their room, another page over the room and the question about a link. The list under them counts as
  covered (`TimelineWitness`). Afterwards VoiceOver stands on the message's row, or at the bar of an edit that goes on.
- After "Delete" the row goes only with the server's answer. If VoiceOver stands on it still, or was sent to it within the
  last second, it goes to the neighbour, by the rule of "Discard" (`DiscardedLine`, `TimelineActs.stop`); when the row goes
  under the question, it goes there once that has closed.
- What stands in the sheet of the menu stays where it is: what comes once the sheet has arrived stands below
  (`MenuList`). "Who reacted" keeps the line at its upper edge when another answer comes. VoiceOver is told of what comes
  late: that "who reacted" has its list, by the first head, and why something has not come, in both sheets. Each once, and
  nothing when the sheet has gone (`seen` of `ReactedModel` and `MenuList`).
- What is chosen in the sheet of the menu is done once that has gone, also when the room has begun anew meanwhile and has no
  list: the model says of a message that is not loaded any more that it was not done (`RoomModel.saysLost` for the two
  entries that say nothing in the system's menu).
- **Reactions** are drawn at least 32 points high. Each takes the finger 6 points further up and down, and never beyond its
  row: the row has that much room under them. The one whose change is on its way is dimmed and does nothing, but keeps the
  finger: the row under it would uncover a spoiler. For half a second after a tap that has asked for something no tap on any
  reaction of the room does, in a row or in "who reacted": a double tap is one change, however quick the server is, and
  whatever has come under the finger (`RoomModel.tap`). A choice in the menu or among all emoji is not held back.
- A reaction is known by its key, never by its emoji or its place: `:+1:` and `:thumbsup:` are two that look the same, and
  a finger that lifts after the row has changed sends what it has pressed, or nothing.
- **The ring** of a change that takes longer than half a second (`MessageState.isSlow`) takes no room and moves nothing: at
  the lower corner of the picture; without one in the empty column at the first line; in the largest text, where there is
  no such column, in the row's right margin. A line of the system has none, for nothing can be done with it. VoiceOver
  hears it as the row's value.
- The end of a change that worked is only said (`ChangeDone.said`, once, in `HomeStack`; two that end in one turn in one sentence); one that failed is a short
  message. "Delete" in the question works once that was in sight for 0.8 s, as the question before a message is sent.
- "Mark unread" goes through `AppModel.markUnread`: nothing of the room counts as seen before the call is begun, so none of
  its notifications is taken away.
- A link goes from the core to the pasteboard and nowhere else, and not once its room was left. That there is none is told
  wherever the person is.

### Threads

In `RustketKit/Threads/`; the rules both apps share are in `ThreadRules` and held by `mobile/rules/threads.json`.

- **The page** is a `RoomModel` with the handle of a thread. It lies over its room (`PathRules.reaching`): a way to a
  chat that is on the path goes back to its page, a thread opened from a thread of the same room takes its place, a room
  opened from a thread stands above it. A thread without its room on the path brings the room along.
- **It is opened by a message**, the parent or a reply (`AppModel.openThread`, `ThreadRules.opening`); the core finds
  the thread. A handle that comes when the page is gone is let go of once. An opening that is refused closes the page
  and is told once. `UnknownRoom` and `NotSignedIn` it does not tell: the room's page does. An opening that the
  background breaks off takes its page with it; one from outside the app is asked for anew at the return.
- **How it ends.** `threadGone` closes the thread alone; the room, its other threads and what is on its way there stay.
  The end of the room closes both, and the room says it, once. If something in the thread was not known to be sent, the
  sentence about a left room says so with the room's name, once, whatever handles the thread had: the page tells for
  those that were left, whichever hears of the end first (`RoomSurroundings.lostByLeft`, `RoomWriting.losesWithThread`).
- **What was typed in a thread that is gone goes to its room**: once the core says `threadGone`, when an opening by the
  thread's own first message is refused since that is gone, and when the room has found it out (below). The core joins
  the texts (`Room.recover_thread`): its replies that failed, oldest first, then the draft, which is the thread's field,
  also when that is empty: the core's own draft may be older. They stand before what the room's composer has, on lines of
  their own, never in an open edit of the room. The quotes, the box and the edits of the thread go.
  - *Once, whenever the process ends* (`Composers.recovers`): until the core has answered everything stays with the
    thread, in memory and in the file; then one step takes it into the room's draft and one write replaces the file. The
    core throws its replies away with the answer, so it is not asked while it alone has one of them on the disk, unless
    the room is encrypted, nor in the background, where it writes nothing. A process that ends in between finds the
    texts in the file and the thread gone.
  - *When*: the room is open, now or later. Until then its mark in the list stays. After an error the next opening of
    the room asks again, or the next end of the thread, if it was there meanwhile; a call that nobody answers is not made
    twice in one process.
  - *Later ones*: a reply that the core still had on its way and gives up then (`KeptMessage.failed` with `tmid`) is
    asked for by the same call. A message at its call follows if it comes back. One that the core does not know after
    all the room asks the server for (`Unsent`), once the draft of the thread is in the room's field or the core has
    refused to give it: whichever came first would stand behind the other. A reply that was tried again in the room is
    the core's and stays there.
  - *What was typed meanwhile* keeps every letter: in the room it stands behind the texts; in the thread, also while it
    is tried once more, it stays there and follows when the page goes.
  - `restored` is always false: the core keeps no drafts on the disk for this app (`KeepUnsent.drafts`), so none that
    it has is of before the start.
- **A thread that goes while nobody has a handle of it** is found out by its room (`MissingThreads`), as long as the
  room is open, the app not in the background and the account online. When the first message of a thread in which a
  draft, an edit or a failed reply waits is not among the room's rows, `Room.thread_is_gone` asks for it: once for each
  opening of the room and once more each time that it leaves the rows, for they may only have moved on. Its "yes" alone
  counts; the page of the room then says that the thread is deleted. `locate` would not do: it says "message gone" also
  of a first message that was removed, whose thread lives on with its replies. After an error the next opening of the
  room asks again.
- **The parent** stands first and is no reply. While it is not there `RoomModel.parent` says so, loading or failed, in
  its place; `loadOlder` asks for it again.
- **Reading.** Each page reports the rows that are before the eyes, and only the page on top does. The app never calls
  `mark_read` for a thread: the core marks it by its rows. There is no divider, no bar of unread messages and no line
  for the beginning; there is the button to the newest reply. While a reply is looked for nothing counts as seen, or the
  newest replies, which stand there first, would mark the thread read. A finger ends that.
- **To a message elsewhere.** `MessagePlace.threadId` says where a message belongs: a reply goes on in its thread
  (`RoomSurroundings.elsewhere`), a message of the room in the room that lies under it. A link in a thread to a message
  of its own room is looked for from the thread's page, which stays unless the message stands elsewhere: nothing opens
  anew, and nothing of the room is read on the way. While threads are switched off on the server no page of one opens:
  a reply is looked for in the room then, or in its thread if that page is already there; where the room does not have it
  the app says that threads are off (`isOfThread`). From another room above it the way leads to the room first, and a
  reply's thread is opened anew.
- **Writing.** The composer is the thread's, with the box "Also send to channel" (`RoomModel.alsoToRoom`,
  `AlsoSendBox`): it follows the server's word until the person chooses. What goes with a message is read at the tap on
  "Send"; a choice made after that, before the call has returned, is for the next one. A message that comes back brings its box back.
  The box is not on the disk. A reply that the room shows too is told of by its thread, or by the room once it was tried
  again there, never by both (`ReplyTellers`), and by neither when it fails in a page that the person has before their
  eyes (`RoomWriting.showsFailure`). `RoomWriting.wantsField` says that one came to write, until the field has the focus
  (`fieldHasFocus`) or the app goes to the background.
- **The bell** (`RoomModel.bell`, `ring`) and "Follow" and "Unfollow" of the menu are changes of a message as above, one
  at a time for a thread.
- **The page** (`Screens/ThreadBar.swift`, `TimelineLineView`) is that of a room with another bar. The first message
  stands over `TimelineItem.replies`, one line with the count and, under it, what the page of older replies says. While
  "Retry" is on its way the line keeps its height; the core says neither an error nor a message then, as of a message
  that the room hides, and `ThreadParent` tells the two apart. What the person opened the thread from is remembered by the room's
  page (`RoomKeeper.opensThread`), and VoiceOver is sent there when the page is back; a sheet that goes under a thread
  sends it nowhere.
- **Marks.** A text that waits in a thread marks its room in the list and the thread's line under its first message
  (`TimelineLine.hasThreadText`), and the button of the list (`RoomModel.threadsButton`). So does a reply that the core
  has and did not send: the core marks the room and the line (`MessageRow.threadUnsent`), and `KeptMessage.failed` the
  button (`Composers.hasThreads`), also when no row of it is loaded. One that the core is still sending marks nothing
  here. It is one mark by the rule of the list (`RowRules.typedMark`), in place of "Last reply", also where the thread
  has no reply yet.
- An edit ends, and a deletion counts, on every page of the room: the same message can be shown in the room and its
  thread.
- Known: a first message that the room has not shown since it was opened and has asked for already can be deleted without
  the room noticing before it is opened again. A failed reply of which only the core has a copy is lost when the process
  ends between the core's answer (`Room.recover_thread`) and our write, which a full disk puts off.

### The list of a room's threads

`ThreadListModel` in `RustketKit/Threads/`, its rules in `ThreadListRules` (`mobile/rules/threads.json`: `button`,
`filters`, `list`), a row in `ThreadListRowValue`.

- **Its place** is `HomePlace.threads`, over the room (`PathRules.listing`) and under a thread that was chosen in it
  (`PathRules.choosing`): back leads to the list, then to the room. Every other way to a thread of the room takes the
  list's place, but one to the thread that already stands over the list. `OpenRooms` makes and closes the model with the
  place. The room under it is open and hidden.
- **One list of the core at a time.** Another filter, or other words once the typing pauses, are another list: the old
  one is detached as the new one is asked for, a late one when it comes. During the pause the old rows stay, then they
  go, as on Android. Only when the room has another handle the old rows stay until the new list has some, ask for no
  page, and nothing is said.
- **The view** names `number` when the end of the list is in view (`endReached`, after each layout), begins at the top
  with each `listNumber`, says each `outcome` once, and tells of the finger (`touch`) and the movement (`scroll`).
- **What waits unsent stands first**, over the rows of the filter, from `TextStore` alone (`waiting`): also without a
  network and for threads that the list has not loaded. A reply that was not sent is among them whether its thread is
  open, was left before or after the failure, or the app was started since; one that the core is still sending is not,
  once its thread is left. A thread that the filter shows too is one row, and while something is searched for each stands
  in its place. These rows come and go only while no finger is on the list and it stands still; the background ends a
  finger, as another page does. Nobody says "No threads" while such a row stands there.
- **The bell** of a row asks the list and not the room, which knows only the threads among its own rows and refuses one
  whose first message is deleted. It is a change of `MessageChanges`, so the thread's page, the menu and the row show
  the same one on its way.
- **The page** is one list (`ThreadCollection`, a `PlacedListController` as the list of the rooms): the filters and the
  field are its first line and scroll with it, what `footer` says is its last. The filters wrap: a segmented control
  cuts their names. The place is kept as in the list of the rooms; a new list begins at its top, but the field in which
  somebody types stays above the keyboard. While the bell's change is on its way it keeps the finger, or the row below
  it would open.
- `endReached` is told in the turn after `viewDidLayoutSubviews`, for a model must not change within SwiftUI's update;
  the finger is a gesture recognizer's (`TouchWatch`), the movement the delegate's of the scroll view.
- `UnknownRoom`, `NotSignedIn` and the end of the list close the page without a word: the room says what there is to
  say.

### People and reports

In `RustketKit/People/`, opened through `AppModel+People.swift`. What the rules say stands in
`mobile/rules/people.json`.

- **One card or one report at a time** (`People.over`, of the account): opening one takes away what lies over the messages
  (`RoomModel.over`), and a question about an edit waits under it. Both go when the page on top or the workspace changes, not
  when only a room under the page goes, and with the question about a link, a sign-out and the end of the session; the
  background closes neither. The question before somebody is muted,
  removed or blocked belongs to the card (`CardModel.question`) and goes with it.
- **A card is read, never made of the row**: when it opens, at "Retry" and after an action whose end says so. It is not
  live. An answer for a card that has gone is dropped.
- **What is asked for belongs to the account** (`PersonCalls`), with the contract of `MessageChanges` for a sign-out:
  nothing that has gone ends it, and nothing is asked again by itself. A closed card tells only a failure, a block that could
  not ignore, and that nobody knows, if nobody has heard it yet. Where nobody knows whether a block
  was done, the card that is read afterwards says it.
- "Message" (`AppModel.write(to:)`) is the only place that opens a direct message with a person. It has a call of its own
  (`AccountCalls.openPerson`), not a case of `AskedRoom`, so that no link can do it.
- The text of a report stands in `ReportModel` and in the call that sends it. It goes with the sheet, also while the report
  is on its way: then the end is told once.
- `PersonOverPage` (`Rustket/People`) shows `People.over` over the whole stack of the workspace, by UIKit as `RoomOver`
  does: a sheet that SwiftUI is asked for while another one leaves would get lost. So the menu, "who reacted" and the card
  under "Report user" are gone before the next one comes. A report that the system takes away while it is on its way
  comes again with its text. Afterwards VoiceOver goes to where the first of them was opened (`PersonStop.back`).
- **The ways to a card**: the picture and the name take the finger 44 points high (`AuthorPlaces`); a link or a button that
  lies there comes first, and a long press is the message's. An `@name` is a link of the text by `PersonLink`, which is
  made here, opens nothing outside the row and is no address that a message can hold. "Who reacted" knows no ids, so its
  people are asked for by their user names, and one without a name has no button.
- A button on a card rests for `QuestionGate.delay` once anything has come, gone or changed there, and "Report" after a
  report that failed: a second tap would do something else, or the same again. This rest and those of the viewer, the sheet
  with the files and an alert go by `RestClock`, and so does the second after which a wait is told by ear. A hosted test
  stops it (`stopRests`) while it looks "at once": on a slow machine that look comes after any rest.
- `ReportField` hands its text to `ReportModel.edit` only while no word is being composed; "Report" ends the word first,
  and sends nothing if its end had no room. That there is such a word the model knows (`isComposing`): "Report" is on with
  it alone. Like every field it does not open the keyboard by itself, and it changes nothing by itself: no smart quotes or
  dashes, no Writing Tools.
- **What was typed into a report goes only by the person's own "Cancel"**, without a question (`ReportModel.mayGo`): a drag
  leaves the sheet where it is, also for a word that is being composed, and any scroll puts the keyboard away (`.immediately`: with `.interactively` the
  field would scroll back to its cursor after each drag). An empty one goes by a
  drag. Android does the same. VoiceOver's escape is no slip of a finger, so it is "Cancel" (`SheetPage.escapes`); while the report is on its way
  it does nothing and says "Sending…".
- How something has ended comes into sight, at the accessibility sizes with its beginning at the top, for it can be higher
  than the screen; again when the phone is turned while it is in sight (`brings`, `comesIntoSight`).
- The grey buttons of a card have a ground of their own (`SecondaryButton.hasOwnGround`): on a sheet of half height the
  system draws none.
- The question of a card is `QuestionAlert`, as that before a message is deleted.
- The bar does not grow with the text and would cut a long title, so the report has its title in the text, and the card
  has none at the accessibility sizes. A sheet without a title gets a hard edge at its bar (`SheetFrame`).

### An edit

`Composer/MessageEdit.swift`, one for each page beside its composer (`RoomWriting.edit`), and `RoomModel+Edit.swift`.

- **The field has one owner at a time** (`FieldOwner`): the edit while it is open, else the composer, whose text and quotes
  stay as they are. The page's `RoomField` follows it. A new owner has a new `FieldLink`, whose first text goes through
  `replace` whatever stands in the field, since the two count their versions apart. A word that is being composed belongs
  whole to the one that it was typed for.
- **A tap counts only for what the button was drawn for.** `RoomWriting.button` is a `FieldTap`: whose text it is, the
  composer's or the edit's of that message, and how many failures the page has shown. A view draws "Send" and "Save" from
  it and hands it back with the tap (`RoomField.sent`, `RoomModel.saveEdit(for:)`). With another one the text stays in the
  field, nothing goes out and nothing is said, so "changed elsewhere" is overruled only by who has read it. After each
  change of owner and each failure, the composer's too, the button rests for `FieldTap.rest`: `RoomWriting.restsUntil` is
  set, and a view shows it switched off. The Kit refuses a tap meanwhile whatever the view does.
- `RoomModel.edit(_:)` asks `edit_source` once; an edit that comes back, from the desk or the disk, never asks again, for
  the core then would take the text of now for its beginning. The text of another message is asked for before anything is
  asked about an open edit, which stays when there is none.
- **A save** is one call through `MessageChanges`, so neither the page nor the background ends it. The text stays in the
  field, and what is typed since is a new change of the same edit, whose `base` is the saved text, trimmed as the core
  does. The first one would do in this process alone, where the core knows its own texts. "Changed meanwhile" sent
  nothing: the next save goes without a `base` and replaces whatever is there. An edit that comes back from the disk
  without one says the same sentence at once. After every other end the `base` stays, and an end that nobody knows says
  so. The answer to a save that was given up says nothing of the next edit; only that it may stand there all the same is
  told. `mobile/rules/save-button.json` holds this and which tap counts, for Android too.
- **A message above the loaded ones** is not known to the core, so a save asks for the older pages first, as a quote does
  (`QuotePages`, one of its own: `RoomWriting.editPages`). When they do not bring it the field says so, nothing was sent,
  and the text stays to be copied.
- A blank text is never saved: `MessageEdit.question` asks whether the message is to be deleted. The person's own deletion
  of the message ends its edit, also one that waits, but only with the text of when the question was asked: whoever puts
  that question calls `MessageEdit.deletionIsAsked` first, else the text of the yes counts. One that was deleted by
  somebody else keeps the text.
- No edit leaves for a room that is encrypted: `ComposerLine.refusesPlainText` is asked directly before the call. Where the
  room is encrypted under an edit "Save" is off, and over the field stands why (`ComposerNote.Kind.refused`), although
  new messages can be written there.
- An unchanged edit ends with the page. A changed one stays without a question, in the desk and in the file; `question` asks
  only before the person's own cancel, another edit or a quote, which is done after the yes, if
  it can be done still, or once a save that was under way is done.
- Of two edits of one page, as when the file is read after another one was begun, the second is open once the first has
  ended, or when the person chooses "Edit" of its message.
- **An edit from a file that is read late takes no field in which the person has typed.** It waits until the page is opened
  anew or they choose it; the room has its mark meanwhile, and the question before one leaves counts it.
- A message that comes back while an edit has the field is told with the room's name, and its note stands there once the
  edit has ended.
- **What the page shows** is one `ComposerValue`: with `edit` its bar stands in place of the quotes, the button is a tick
  and takes a blank text too. Its spoken name is "Save", and "Saving…" its value while it waits. The field's hint stays
  the draft's; by ear it is "Editing message".
- **The field gets the keyboard** with each choice (`MessageEdit.begun`), never for an edit from the disk. What was tapped
  lies over the page still then: `WritingController.awaitField` waits until a menu, a sheet or a question has gone, and
  VoiceOver goes to the field.
- "Save" leaves the text in the field as it stands (`MessageField.keepsSent`), with the cursor and what can be undone; a
  word that is being composed ends there.
- Why a save failed, and what the next one replaces, is told once on each page (`RoomModel.untoldOfEdit`): a sentence from
  before the page as well.
- After "Cancel editing" VoiceOver goes to the message's row if it was on the bar. The end of a save is said as "Saved".
- A page that slides away keeps what it has shown (`RoomModel.isLeft`), though an unchanged edit has ended with it. While a
  finger drags it the room is not left yet: let go near the edge, the edit goes on.

### Where a photo was taken

`PhotoPlace.clean(_:into:progress:)` in `RustketKit/Files/` takes the place out of a photo or a film that a person chose
from the photos, took or pasted, and gives a `CleanFile`: a new file with a name of its own, its type and ending, its
sides as it is shown. The caller decides what goes through it: a file from "Files" does not. `PlaceCleaner`
gives it to the app's model; a film that the system stopped behind another app is tried once more in front.

- The bytes say what a file is, never its name or a given type. The chosen file is not changed; the new one lies in the
  folder whole or not at all, and is called `<id>.new.<ending>` until then. Who is cancelled hears of it at once; what is
  still being written then is deleted when that ends, a moment later.
- **JPEG, PNG, GIF, WebP**: `PlaceWalk` copies the parts it knows and drops every other, also what stands behind the end.
  No compression; the pixels, the turn, the colours and the movement stay.

  | Kind | What stays |
  |---|---|
  | JPEG | tables, frame, scans, the size of a dot (JFIF), Adobe's colour mark, the whole colour profile |
  | PNG | pixels, palette, colours, measures, the time of the last change, movement |
  | GIF | frames, how often it runs, the colour profile |
  | WebP | pixels, alpha, the colour profile, movement |

  The turn, and the date in `DateTimeOriginal`, are written back in a small Exif of our own (`PictureNotes`), not in a
  GIF. All words go: a title or a comment can name a place. So do the small pictures, the light (HDR) and depth maps and
  further pictures behind a JPEG's end.
  More than 30,000 frames are `unclean` before the system sees them: it goes through all of a GIF whatever it is asked.
- **HEIC**: the system copies the pixels with the turn and the date alone (`SystemPicture.copied`), and with them the
  maps of light and depth and what is noted of those. Names there that are not Apple's: made anew.
- **Every other picture**, one of these that is broken or fails the check, and a HEIC with several pictures (a burst):
  made anew from the one picture that is shown, with its profile, as PNG if something in it is clear, else as JPEG. It
  moves no more and has no maps.
- **Memory** of a picture that is made anew: about 12 bytes for each dot, 23 with more than eight bits for a colour. What
  would take more than `mostMemory` (500 MB; an extension gives less) is made smaller, never refused: the longest side
  is the largest of 4096, 3072, 2048, 1024 and 512 that fits in. Measured on a Mac with pictures of 28 to 100
  megapixels: 41 whole megapixels 472 MB, a side of 4096 230 to 446 MB, 3072 with 16 bits 207 to 325 MB, 2048 with 16
  bits 122 to 177 MB; with `mostMemory` at 60 MB 12 to 41 MB. A broken interlaced PNG is read whole by the system all the
  same (100 megapixels with 16 bits: 883 MB). Pictures go one after the other.
- **Films** (MP4, MOV, M4V): the system's export without a compression, with words of our own alone: the date in the time
  of Greenwich, and in a QuickTime film the maker and the model. If a track is left that we do not know, or one with words
  of its own, once more with the pictures and the sound alone. Subtitles do not go along: drones write their place there.
  A film whose samples lie in another file is `unreadable` (the system would copy any file of the app into it), and so
  is one with a time scale beyond 1 to 10,000,000 (its export never ends).
- **The check** reads each finished file again: the walk of its kind finds nothing to leave out (for a HEIC `PlaceWords`
  finds no word for a place and no Exif with one; for a film `FilmWalk` goes over the boxes, never over the pictures, and
  finds no word but ours), the system names no place, and sides, turn and date are those that were to be written. What
  does not pass is not sent.
- `PlaceError`: `unreadable`, `unclean`, `noRoom`, `noFolder` (the caller's folder is missing or locked), `interrupted`
  (the system stopped the export of a film, as it does behind other apps: call once more). `Sentences.whyNotSent` has a
  text for the first only. A cancelled task throws `CancellationError`.
- Known: bytes hidden within the compressed pixels, or a place that can be seen in the picture, are not looked for, nor
  the samples of a track that a phone writes under one of Apple's names.

### What was typed survives

Also in `RustketKit/Composer/`. A draft, and a message between the tap on "Send" and the server's word, outlive the
process: `TextStore`, one for each account, keeps them in `<data>/composer/<server id>.json`.

- **A changed edit** is kept by the rules of a draft: the pause, the mark, the question before one leaves, whose it is,
  encrypted rooms, thirty days. In the file it is the optional part `edits`, `[{ rid, id, base?, text, at, atMs?,
  thread? }]` (`atMs`: when the message was sent), which an app of before leaves out. A damaged one is dropped by
  itself, as is one whose text or base is more than 1 MiB.
- **The file** holds `{ v, user, drafts, unsent, threadDrafts?, edits? }` (`KeptTexts`): for each room its draft, and
  the messages with their room and their id, which each has before its call (`new_message_id`). Each has its text and
  the messages that it quotes, by id and time: their words are somebody else's and are never written. After a start a
  bar names the time until its message is loaded. The file is out of the backup, readable once the phone was unlocked
  after its start, and replaced in one step (`TextFolder`). Only the app writes there. It exists for a quote alone too,
  and without a text or a quote there is none. `thread?` of an unsent message or an edit names the thread it belongs to;
  without it, it is the room's. `drafts` has one draft for a room, by its id, so those of threads stand in
  `threadDrafts`, `[{ rid, thread, text, quotes?, at }]`, which an app of before leaves out. Without a thread the file
  is as it always was.
- **It is written** at most half a second after a change, when the app is not in front any more (`.inactive`, and
  `.background`, whose time lasts until it is written), and around each send. A write takes the texts at its last moment
  (`LatestTexts`), so what may not be on the disk any more is not in a write that has waited.
- **A disk that refuses** (`TextStore.isRefused`): from the first look, read or write that fails until one succeeds, or
  until the file has the text anyway, what is typed lives only in memory, and the composers say so
  (`ComposerModel.keptNote`), but for a text that the file has as it is. A failed deletion is no reason for that.
  When the app comes to the front a read and a write are tried again, a write also with the next change.
- **Around a send** the message is written before its call, for which the call waits at most a second: a full or slow disk
  stops no message. A message that the store knows is in one of four states (`TextStore.State`): on its way; failed or
  waiting, in a room whose rows are heard; the core's, in a room that nobody has open; or left behind, for which nobody
  waits.
- **What the core has.** The core keeps the messages that it has taken over the end of the process (`set_keep_unsent`,
  messages only: the drafts are the app's), and sends them after the next start or lets them fail. The app's own copy
  stays until the core's end of it is known: the core keeps none of an encrypted room, nor beyond a limit, and a disk
  can refuse it. `CoreOutbox` asks which it has (`kept_messages`), of all rooms at once: with the first state of a
  session that says who is signed in, before our file is read and also when nothing is here, for the core sends at once
  what it has; and whenever a state has a higher `kept_revision` than the one before the last question. Besides it asks
  where no number tells: when nobody waits for a message any more, whose call may have returned after the question; when
  our disk refuses a message of which it was not asked; when the app comes back to the front, for the core may have
  written one by now; and after a removal that failed, which has forgotten the answers. `TextStore` remembers the ids of
  all that the core has named in the session. One that it named and names no more was sent or thrown away, and its copy
  goes, also when the file with it is read only later. So does the copy of one that it had at its start and names as over
  (`CoreMessage.isSettled`): it may have been sent before the first question. One that it never named was left behind, or
  is newer than the question. Before the first answer of a session nothing left behind comes back or is looked up, for
  the core may be about to send it; after 5 seconds without one, or an error, its room gets its mark all the same, and an
  error is asked again in 30 seconds, or with a higher number. An answer that comes after the end of its session, or
  during a removal, counts for nothing. The state read after the answer tells the end, and `CoreOutbox.session` the same
  person's next session: nobody can sign in here before the app has shown the end.
- **A room that is gone** takes its messages with it, and those of its threads. Whoever hears of it first tells it once:
  the page, the handle of a room that was left (`LeftRooms`), or the core's answer, which names the room
  (`CoreMessage.isRoomGone`, `Composers.onRoomGone`), also for a message of which there is no copy here. What was told
  of is not told again when the room is back, though the core names it on (`TextStore.saidLost`). A room that is only
  missing from the list may be hidden or archived: its messages stay, with their copies, and the core still sends one
  that waits. Without a page nothing is told then. An open page has to go and says only that the room is not available
  (`AccountModel.saysGone`). It names the message when the room itself has ended, or when the core's last answer says
  so. The plain sentence silences nobody: of a room that has really gone the list comes first as a rule, and the core's
  answer then names the message in a second sentence.
- **Whose it is.** `TextOwners` decides: the texts belong to a user id. Nothing of them is shown, marked or
  written over before the core has said who is signed in; only the question before leaving counts them. Another user
  id deletes the file. What was typed before the file was read stands behind what it holds. A deletion that the disk
  refuses is made up for when the app is in front and when somebody signs in, whoever it is. After every deletion what
  is theirs is written again.
- **After a start** a draft is in its field and has its mark in the room list. What the core has it sends by itself. A
  message that was left behind comes back only when somebody opens the room, has a connection and sees the first page
  (`Unsent`): if its row is there, that says what became of it; else the server is asked, once for each message and
  visit. If it has the message, nothing is said. If not, the text is in front of the draft with
  `mobile.composer.came_back`, and with `came_back_unsure` when the message has no id, for then nobody can ask. While
  there is no connection, and from the first question without an answer until there is one, the line says
  `unsent_waiting`; after an error of the server it is asked again in 30 seconds, after a limit when the server says,
  else with the next connection. The app sends none of these by itself.
- **The four ends.** Signing out deletes the file before the server is told, and nothing is written until somebody signs
  in. When the server ends the session, the file keeps everything for the same person. A removal writes, stops writing,
  and deletes once the core has removed the workspace; one that fails goes on as before. The end of the app writes and
  deletes nothing. `LeaveGuard` tells before the first and the third what would be lost (`LeaveAsk.losses`), without
  a room or a text. In doubt it tells: also when the server has ended the session, whose texts are kept; while the
  core has not said who is signed in and there is a file, for which the folder is asked once; and while the core has not
  said what it has ("Before one leaves" below).
- **An encrypted room** has nothing on the disk, nor in the core's draft: `RoomSecrecy` takes the word of the list or of
  the open room, whichever comes first, and the texts of the room and of its threads leave the file at once. When the
  write that takes them out fails, as on a full disk, the whole file is deleted and the write tried once more; if that
  fails too, the texts of the other rooms are in memory until the next try, and if the deletion fails it is made up for
  as the others are. What was typed in the encrypted room stays in memory. Over the field that is said only of a text that
  stood there when the room became encrypted, not at every letter of one that was encrypted all along. **A text that was
  typed under the lock stays off the disk also when the room is readable again**, after the person's yes too: the mark
  (`KeptTexts.Secret`) is a draft's, an edit's and a message's, goes with the text wherever it is handed on, and ends
  when the field was empty. Once such a text has been sent readable it is a message of a readable room, and the core
  keeps it as any other. While
  it is not known whether the room is encrypted nothing new of it is written; what was in the file stays there when it
  changes hands, as a draft that is sent or a message that comes back (`WrittenTexts`). That a room is less secret than
  it was counts only by a header taken fresh with `snapshot()`: one that comes with a timeline may be older, and
  `RoomExit` then looks at the room again.
- **What a person reads.** One sentence stands over the field, and `ComposerNote` says which when several apply: why the
  last message came back; else that the text stays only until the app is closed (`keptNote`: the room is encrypted, or
  the disk refuses); else what it waits for. Where nobody can
  write, it stands behind the reason, over the text that was typed (`composer.kept`); at accessibility sizes, where the
  reason stands at the list's end, it is the line below it (`RoomEnd.more`), and the list keeps its room. In a room that
  is not encrypted any more it stands behind the question that asks for a yes to that, at every text size: until the
  answer the text is only in memory. "Encrypted now" it says only while the room's header says so, else only how long
  the text stays (`kept_until_closed`). While nothing is known of the room there is no note, and once the session has
  ended none either. If it does not fit beside the field and its buttons, it is not shown; behind a question it has what
  the question's own words, what was typed and the answer leave, and the rest is reached by scrolling. One line of what
  was typed and the buttons never give way to the note; further lines do, as they do to the list. Behind a question what
  was typed gives way to the question's own words and the answer, not to the note. VoiceOver tells the note once when it
  comes (`NoteEar`), or, when the page is not seen then, as soon as it is and the sentence still stands there. That the
  text stays only until the app is closed it tells once for as long as that is so, not with each new message. Why a
  message came back is told with its failure, but once with why the field has gone when both are the same (`FieldEnd`).
  Known: at accessibility sizes, below a newest message that is too long to leave the reason room, whoever scrolled down
  to the reason loses it with the next message or a turn while a note stands below it; the button to the newest message
  is there, and scrolling brings it back.
- **A room opened again** has its text from the first frame on, with the cursor at the end and the keyboard closed. The
  text has the place and look of the field before the core has said whether one may write there, so nothing moves when it
  does. A text that the disk gives later than the page is there comes in one frame with its height.
- **Before one leaves** the question names what there is: drafts, unsent messages or both; both in doubt
  (`Composers.lostTexts`). What the core named last counts also when its room is hidden or no copy is here, for the core
  would send it; other texts of a room that is not in the list do not. Until the core has answered in this session each
  copy of a message counts, whatever its room. Its silence alone warns nobody who has nothing here, but its word that it
  cannot read what it has (`Storage`, `TextStore.isCoreUnread`) does, until it can: when its saved data takes longer than
  2 seconds after a start, or could not be opened, as on a full disk. A sign-out warns, with the sentence about the
  encryption password when that waits too. A removal says it in its own question, or in the warning about the password
  if there is one. Nothing is deleted that was not named: after the yes `LeaveGuard` looks again, at the texts always
  and at the password until it was named, and what came meanwhile has a warning of its own. What was told is not told
  again. One thing goes unnamed: a message that is still on its way at the last yes, which is not unsent yet. Each alert
  keeps its words while it goes (`LeaveDialogs`).
- **The mark** of a draft is in the room list where the core says so or the store has a draft, a message that failed or
  waits, or one that was left behind, of the room or of a thread of it; never for a message on its way, nor for one that
  the core has and marks itself. What the core says of a message goes before it (`RowRules.typedMark`): "Not sent", then
  that it waits. `CoreDraft` gives the core the field's text and never reads it.
- **How long.** The texts of a room that is missing from the whole list go 30 days after their last change, but for a
  message that the core has; before the core has answered no message goes. A file that is not understood is deleted, and
  the log says why; one that cannot be read stays, is not written over, and is read again when the app is in front. At a
  start the files of workspaces that the core does not know are deleted, unless it knows none.
- Known: when the file of a removed workspace cannot be deleted, it is tried again only at a start at which the core knows
  another workspace (`TextFolder.sweep`). The file of the only workspace stays until one is added, and goes at the start
  after that.
- Known: a message that may have been sent, was sent, and was deleted on another device before the server is asked comes
  back into the field with "This message is not in the room."
- Known: when the disk refuses the deletion at a sign-out and the app ends before it is made up for, nobody tries again
  after the start. The same person who signs in again finds the drafts; for somebody else the file is deleted unseen.
- Known: when the system kills the app with the field open, the last half second of typing may be gone.
- Known: a text in a room that is encrypted, or that was typed while it was, lives only until the app is closed, as does
  one of more than 1 MiB.
- **What no field tells of** when the disk refuses, a message that failed or waits and a draft of a room that is not on
  top, has a short message over any page (`Composers.onUnsaved`), unless the core has the message on its disk: after a
  try that has failed, once, until the disk takes something again, which also takes the message back. A draft whose
  field has said it is not told of again when the room is left; an error over the field says nothing of that.
- Known: a disk that refuses only when the app goes to the background is told of at the return. When the system ends the
  app before, what was not saved is lost without a word.
- Known: a draft that is in the file when the disk begins to refuse, and is sent then, stays in the file when something
  else is still to be kept. When the system ends the app before the disk takes anything, that draft is in its field again,
  and nothing says that it was sent, or that the core sends it by itself at the next start: a tap on "Send" sends it
  twice.
- Known: when the core cannot open its saved data at the start, as on a full disk, it tries again only when the app comes
  back to the front. Until then a message left behind stays out of reach. The room has its mark, the line over the field
  says that the server is waited for, which is wrong then, and the question every 30 seconds does not help.
- Known: while a search is on, a room that ends, comes back and ends again is told of once.
- Known: with unsaved texts on two workspaces the same short message comes twice.

## Build

```sh
mobile/ios/build-rust.sh                  # from any directory
cd mobile/ios
xcodegen generate                         # writes Rustket.xcodeproj and Rustket/Info.plist
xcodebuild -project Rustket.xcodeproj -scheme Rustket -configuration Debug \
  -destination 'generic/platform=iOS Simulator' build
```

`Package.swift` lies beside the project: every `xcodebuild` names its `-project`.

A Release build belongs to the checks before a merge (`-configuration Release`, nothing else changed): the
optimizer of Swift 6.4 once crashed on a file that every Debug build took.

`build-rust.sh` environment:

- `RUSTKET_IOS_SLICES`: `device sim` (default), or only `sim` or `device`. The simulator needs `sim`.
- `RUSTKET_MOBILE_PROFILE`: cargo profile, default `mobile` (root `Cargo.toml`).
- `RUSTKET_CARGO_FLAGS`: extra cargo flags, e.g. `--locked`.
- `CARGO_TARGET_DIR`: honoured.

With the device's slice it also writes `build/notices/THIRD-PARTY-NOTICES.txt` (`packaging/notices.py --ios`, needs
`python3`), which `project.yml` puts at the top of the app. Without that slice the folder is removed, and an app without
the file builds and runs: run `xcodegen generate` again after `build-rust.sh`, since the project names what was there.

It keeps a hash of the sources beside the library (`core-sources.sh`). `walks.sh` does nothing when the sources have
changed since, as after a merge: the app would be built and tested with the core of an earlier commit.

It exports `IPHONEOS_DEPLOYMENT_TARGET=17.0` and `AWS_LC_SYS_CMAKE_BUILDER=0`, and prints
the system libraries the static library needs (`rustc --print native-static-libs`); the
target `RustketCore` links them as `sdk:` dependencies in `project.yml`.

The app version comes from build settings: `MARKETING_VERSION` (default `0.7.0`, the
workspace version; CI fails when it differs from `[workspace.package] version` in the root
`Cargo.toml`, so a release bumps both) and `CURRENT_PROJECT_VERSION` (default `1`). Override both on the
command line, e.g. `xcodebuild … MARKETING_VERSION=0.7.0 CURRENT_PROJECT_VERSION=7`.

No signing team is set; simulator builds use Xcode's "Sign to Run Locally". For a phone the
team is given on the command line (`DEVELOPMENT_TEAM=…`), and the profile has to allow Push
Notifications. The app's other entitlement, two keychain groups, needs nothing in the portal.
Builds for TestFlight are made by `ios-release.yml` (`docs/mobile.md`, Releasing for iOS). The App ID is the Mac app's too: a change
of its capabilities makes the profile of the Mac App Store build invalid (`docs/app-store.md`).
Without a keychain entitlement the keychain may be unavailable, in which case the core keeps
secrets in memory only (`testAppleKeychain` prints what it got).

## Tests

```sh
dev/ios-kit.sh test                       # the Kit as a package, on this host, with a mock server; in CI, too
dev/ios-kit.sh lint                       # swift format over all Swift files here
mobile/ios/walks.sh all                   # the project, its tests and the walks, on a simulator
```

- `dev/ios-kit.sh test | build | ios | lint`: different commands may run side by side, not the
  same one twice. `RUSTKET_TEST_SERVER=http://localhost:3000 dev/ios-kit.sh test` runs the live flow
  too: it signs in as `alice` and out again on this device only. `test --filter` with a name that
  matches nothing exits 0: look at the number of tests.
- `walks.sh build | tests | pass <1..47> | all`. `build` generates the project and compiles it,
  `tests` runs `RustketKitTests` and `RustketTests`, `pass` one walk. It takes the simulator that
  `pick-simulator.sh` names (the first iPhone of the newest iOS that the selected Xcode's SDK
  supports) or `RUSTKET_SIMULATOR`, starts the mock server itself, and puts the simulator's
  appearance and text size back.
- `RustketTests`: `FacadeTests` (bindings, ping, the secret stores, `serverInfo`), `AccountTests` (a
  workspace without servers, and an account of a REST stub that runs inside the test), `HostFoldersTests`,
  people (`PersonWaysTests`: the ways to a card; `CardSheetTests`, `ReportSheetTests`; `PersonOverTests`: what lies below
  and what takes them away; `PeopleOverTests`: when one comes and goes; `PersonThreadTests`: over a thread's page;
  `PersonPicturesTests`, only with the folder of the pictures),
  the list of the rooms (`RoomCollectionTests`: changes; `RoomScrollTests`: touches, scrolls, a pulled list;
  `RoomPlaceTests`: its place, looked at in every frame; `RoomTextSizeTests` and `RoomLineTests`: its lines),
  a room's messages (`TimelineTests`: what stays in place, looked at in every frame; `RowViewTests`: rows made to
  do harm, in time and within themselves; `RowLooksTests`: contrast, actions; `RowThreadLinesTests`: the ways to a thread; `RowPictureTests`:
  the pictures of messages in a list; `OwnEmojiTests`: the server's own emoji in rows, their lines and places, and with
  the folder of the pictures a sheet of them; `RoomMessagePicturesTests`: the loaders of both in the app; `ViewerWaysTests`,
  `ViewerPageTests`, `ViewerShareTests`: the picture viewer; `ViewerMovingTests`: its moving pictures, and with
  `TEST_RUNNER_RUSTKET_MOVING_FILES=<folder>` those files in the player; `ViewerPictureSheetTests`: its states, only with
  that folder; `FileLineTests`, `FilePageTests`, `SoundRowTests`: the files of messages, what shows them, and the
  sounds, over the phone's own; `FilePictureSheetTests`: their states, only with that folder; `PictureQueueTests`;
  `RowPictureSheetTests`:
  all their states with that folder, and with
  `TEST_RUNNER_RUSTKET_MEASURE=1` what sixty of them cost; `RowPicturesTests`: no text is cut,
  and with `TEST_RUNNER_RUSTKET_ROW_PICTURES=<folder>` a picture of every kind of row; `RoomScreenTests`: the page
  around them over a core without a server; `RoomScreenPicturesTests`: its states, only with that folder;
  `LayoutRulesTests`: its heights; `KeptTextTests`: a room with a text from before, in its first frames, and the line
  beside the text; `SecretComposerTests`: the field of an encrypted room, its lock, the keys that load under it, and what
  is copied or dragged out of it), the list of a room's threads (`ThreadListPageTests`, and with the folder
  `ThreadListPicturesTests`), the questions before one leaves (`LeaveDialogsTests`, by the system's alerts),
  its dates (`RoomFormatsTests`), the touches (`TouchWatchTests`), and `CleanFirstStartTests` on the system's
  keychain. The last one deletes every secret of the app and is compiled for the simulator only.
- As the host of tests the app makes no core (`RUSTKET_UI_NO_CORE`, set in the scheme's test action):
  it would work on the same keychain beside them.
- The stub tests skip themselves when a proxy variable of the test process (a `TEST_RUNNER_`-prefixed
  one given to `xcodebuild`, not the shell's) would carry requests to 127.0.0.1.

## The walks

A walk starts the app as a person does, goes from screen to screen against the mock server and
leaves a picture and the accessibility tree of every state in
`build/shots/<pass>/<name>.png` and `.txt`, beside them `audit.txt`. What a walk that cannot go on saw
last is `stuck-<test>`.

| Pass | Look |
|---|---|
| `1-light-en` | light, English: the first start to an added workspace, restarts, the background |
| `2-dark-ru` | dark, Russian: every state of both screens |
| `3-largest-th` | light, Thai, the largest text: the same, and landscape |
| `4-signin-light-en` | light, English: signing in with refusals and codes, a restart, both ways out, two workspaces, what was typed and does not wander, an encryption password nobody has seen |
| `5-signin-dark-ru` | dark, Russian: every state of the sign-in, with its services, panel and confirmation, and of "My account" |
| `6-signin-largest-th` | light, Thai, the largest text: the same, and landscape |
| `7-browser-light-en` | light, English: the ways through the browser window (web app, CAS, SAML, OAuth), what follows when it is closed or refused, that it is not taken for closed while it is there, links from outside |
| `8-rooms-light-en` | light, English: the rooms from top to end, a fold, a room's page and back; rooms that move while the list stands still; the background, a lost network, a start without one, a first load, an empty workspace |
| `9-rooms-dark-ru` | dark, Russian: every state of the rooms, the strip in its forms, the keychain's sentence, 300 rooms, avatars, the search and the display's sheet |
| `10-rooms-largest-th` | light, Thai, the largest text: the same, and landscape |
| `11-find-light-en` | light, English: the search with a match, without one, cleared and cancelled; that a page, the sheet and the background leave it as it was; a search before the first load; every choice of the display, seen in the list; avatars and their change; links to rooms, over a search, the sheet, the menu and a question, of another workspace, and to a room that is not there |
| `12-room-light-en` | light, English: a room and back; the pages above under a finger, at rest and under flings, also with the app's animations and one that is empty; messages that come, change and go while the list is read; a short room; the background and a turn |
| `13-room-dark-ru` | dark, Russian: every kind of message, what stands in place of messages, the encrypted room, the rings, a page that failed, typing, the strip, the bar over unread messages with a number and without, the button to the newest |
| `14-room-largest-th` | light, Thai, the largest text: the same without the kinds of messages, and landscape |
| `15-room-taps-light-en` | light, English: a room without its server, "Retry" of a page and of the first one, a start without a server, a room that goes, "Show message", spoilers, links, a link beside a spoiler, a tap on each part of a quote and of the quote within it |
| `16-blocks-largest-th` | light, Thai, the largest text: every kind of message, the bar over unread ones, the button to the newest, the taps on quotes of pass 15 |
| `17-reading-light-en` | light, English: what marks a room as read and what does not: opening it, the way to the first unread message, flings, flicks and a finger, messages that come at the end, further up, after leaving, under Notification Center, Control Center, an alert, the menu of a message (the line over the unread ones stays) and the page of its text, over a lost connection; rooms with nothing to see; a server that refuses |
| `18-write-light-en` | light, English: writing in a room: the keyboard comes and goes by a finger and by its button, five lines, an answer meanwhile; the phone turned with the keyboard open, and back; in the middle of the messages; two messages one after the other; lost answers, refusals, messages that wait for a network and go out by themselves, "Send now" and "Discard"; the home screen and the way back right after "Send"; the first message of a room; a room that is closed for writing or loses its encryption while a text stands in the field |
| `19-write-dark-ru` | dark, Russian: every state of the lower end of a room: the field empty, with one line, five and three scripts, "Send" waiting, messages that wait and that failed, a message that waits still after a new start and its mark in the list, the questions before one leaves, the error, each sentence in place of the field, the question, who is typing, the button to the newest, the open lock, one quote over the field, three with one whose message is gone, the menu of a message |
| `20-write-largest-th` | light, Thai, the largest text: the same, and landscape |
| `21-drafts-light-en` | light, English: what was typed and is not sent: a draft and its mark over a new start; the app ended while a message is on its way, and after a lost one, which waits over a new start and goes out by itself after the next; "Send" and at once back; the questions before a sign-out and a removal, with and without an encryption password nobody has seen; signed in again, with nothing left |
| `22-quote-light-en` | light, English: the menu of a message and quotes: one with the keyboard open in the middle of the messages, no line moves; several, removed by one tap and by two quick ones, one whose message is deleted; a quote over a new start whose message has to be loaded, with "Cancel"; a long press on a link, a quote's card, a spoiler and "Discard", which opens the menu and does nothing else; "Copy text", the page of "Select text…" and a word chosen there; the menu goes with its room; a talk of two with a quote in it |
| `23-push-light-en` | light, English: notifications, from the system's question to the sign-out, and of a reply, which opens its thread (below) |
| `24-push-dark-ru` | dark, Russian: every state of "Notifications" in "My account" (below) |
| `25-push-largest-th` | light, Thai, the largest text: the same |
| `26-change-light-en` | light, English: what can be done with a message (below): reactions by the menu, a chip and the picker, two quick taps on a chip, a finger beside one; who reacted, also where one may not react and with "+N", with the server's own emoji as pictures there, in a text and in a reaction; pin, star, the link, "Delete" with its question; three changes under way with their rings; the sentence of each failure; the menu of every message of six rooms with different rights; on iOS 27 a row's actions for VoiceOver |
| `27-left-dark-ru` | dark, Russian: "Mark as unread", refused, and twice before the first answer; a change under way while one goes to the list, into another room and to the home screen; a message deleted after its room was left; the question, the picker and who reacted when their room or their message goes, or the message is only not loaded any more |
| `28-change-largest-ru` | dark, Russian (the longest words), the largest text: the menu from end to end, the question, the picker, who reacted, a ring, the sentence of a failure; all but the ring also on a turned phone |
| `29-edit-light-en` | light, English: the edit of a message (below): over a draft with a quote, which is back afterwards; in the middle of the messages, where no line moves; a blank text and its question; words typed while it is saved; the sentence of each failure, without a network and while the app catches up; the message changed elsewhere meanwhile; given up unchanged and changed, by the cross and for "Quote" and "Edit" of another one; a room left with it, over a new start; two quick taps on "Save" and on the cross, and fingers that come down as "Send" becomes "Save" and the other way round |
| `30-edit-largest-ru` | dark, Russian, the largest text: the edit's bar with the keyboard and without, of a long message too; changed elsewhere, under way and an answer that was lost; both questions; all also on a turned phone |
| `31-thread-light-en` | light, English: threads (below): the ways into one (the line under a message and the one over a reply, the menu, a link, a quote) and back to where the room stood; 120 replies from the newest up; what is read; answering, with the box and without, refused, the first reply of a thread; its text and the room's over a new start; the bell; a thread that is deleted while a refused reply and a text stand in it, open and left; the list: filters, search, both pages, into a thread and back, its bells, held, failed, encrypted, threads switched off, what waits in a thread stands first |
| `32-people-light-en` | light, English: the card of a person and reports (below): by an author's picture and name, an `@name`, who has reacted and the title of a direct message, and nothing by what lies near them; the cards of three people; one that is held, refused and tried again; each thing that can be done, counted at the mock; the question refused; an action refused, held and half done; "Message" with a direct message and without; a report of a message, its author and a person, sent, refused and held; a link and the background |
| `33-pictures-light-en` | light, English, each test on a server of its own: the pictures of messages (below): from the newest to the oldest and back, each asked for once and only near the screen; a tap on the one in a quote; places that stand before their pictures come; one that failed, by an error and by a broken connection, and a tap that brings it; what is no picture; the home screen and the way back, a server that goes away and comes back; on iOS 27 "Retry" for VoiceOver |
| `34-pictures-largest-ru` | dark, Russian (the longest words), the largest text: the same room from end to end; on a turned phone a picture that is there, one that is on its way, one that failed and one that can never be shown |
| `35-thread-largest-ru` | dark, Russian, the largest text: the lines that lead into a thread, a thread, its bell, its box with the keyboard, its first message on its way, refused, there and deleted; the list with every kind of row, held, failed, empty and encrypted; nearly all also on a turned phone |
| `36-people-largest-ru` | dark, Russian, the largest text: the cards from end to end, a card that is read and that failed, the question, an action under way, done and half done, a report empty, near its limit, on its way and without an answer; also on a turned phone |
| `37-viewer-light-en` | light, English, each test on a server of its own: the picture viewer (below): the ways into it (a picture there, on its way, one of two, in a thread, after "Show message") and what does not open it (a link beside it, a quote, a long press, a covered message); along the row to both ends, a new and a deleted message, an older page that fails, is asked for again and comes; two taps, two fingers, a finger over an enlarged one, a finger down; too large, missing, failed and tried again, no picture, a moving one; "Share": given up, drawn away, two quick taps, a file that is waited for; a turned phone, the home screen, a link from outside, signed out by the server |
| `38-viewer-largest-ru` | dark, Russian, the largest text: the bars over a white, a black, a very wide and a very high picture, and these without the bars; too large, failed, on its way, "Share" that waits, two failures at once, no picture, deleted; all also on a turned phone |
| `39-files-light-en` | light, English, each test on a server of its own: the files of messages: a PDF, a text, a table, one with a long name and a film on the system's pages, a sound in its row, others in the sheet for sharing, an empty one, one that is not there; stopped, failed and asked for again, two at once, how often each was asked for; a sound played, paused, moved, ended by another one, a film and the way out; "Share file" of one and of two; in a thread; a turned phone, a link from outside, a deleted message, signed out by the server |
| `40-send-light-en` | light, English, each test on a server of its own: files chosen on the system's pages and sent: two photos with words, no place in what arrived; "Cancel" and a finger down on both pages; one that is too large, one of a type that is not taken, one that fails, goes again and is thrown away; a failure told in another room, the question before signing out; the sheet under another room and a thread; in a thread, a pasted picture, a room that takes none; the app put away meanwhile |
| `41-files-largest-ru` | dark, Russian, the largest text: files in their rows, failed and on their way, a sound that waits, the page of one that cannot be shown, the sheet with one that cannot go, the strip with one on its way and one that has failed; all also on a turned phone |
| `42-keys-light-en` | light, English: the keys of encrypted messages (below): the page for the password from the banner over the rooms, "My account", a locked message in the middle of a room and the button over the messages; "Later"; a wrong password, the right one, shown, pasted with line breaks around it; the home screen, after which the field is empty; the room stays where it was read; a room whose key comes later; keys that the server does not give, and a return during which it does not answer. Each test ends with a look that nothing went readable into an encrypted room |
| `43-password-light-en` | light, English: the password that this phone made: the banner, its page, the pictures that iOS keeps of the app for the switcher (`kept-<n>`: the box, and no letter in it), the same words after the home screen, a copy, "I saved my password" and its question; signed out and in again, what was copied opens the keys; both ways out with "Show password"; a screen that is recorded (`RUSTKET_UI_CAPTURED`), and a phone that cannot keep the keys |
| `44-keys-gallery-largest-ru` | dark, Russian, the largest text: the banner, the page empty, with the words shown and after a wrong password, "My account", a locked room, the same one open, one that waits for its key, keys that could not be loaded; most also on a turned phone |
| `45-password-largest-ru` | dark, Russian, the largest text: the page with the password that this phone made, to its last button, also on a turned phone, its question and the warning before signing out; that page in Thai too, and in English, where two taps on "I saved my password" are no yes; two taps on "Sign out", which sign nobody out |
| `46-secret-light-en` | light, English: writing in an encrypted room: the lock, a message, an answer in a thread; one that is refused and goes by "Retry"; the encryption switched off while one message has failed and a text stands in the field, and on again under an edit; away and back with the keyboard up, also while the keys are not given, with letters typed meanwhile. Each test compares what the server got and whether it could open it, and ends with a look that nothing went readable into an encrypted room |
| `47-secret-gallery-dark-ru` | dark, Russian: the lock without a text, with one line and with three, in a thread and while the keys load; the sentences in place of the field: the password, the room's key, keys that could not be loaded, a server without encryption; a message that waits for the key, and one that failed encrypted in a room that is readable by now. The lock, the held field and that message also in Thai at the largest text (`Walk.textSize`) |

The passes of the notifications need what only the Mac can do. A walk writes a file into a folder of the run
(`RUSTKET_PUSHES`), a loop of `walks.sh` does it, once, and answers with the exit code in another (`Pushes.swift`): it
hands the mock's notification to the simulator (`simctl push`), deletes the app and installs it again, since the system
asks for the permission only once, or gives the simulator's launchd the walk's switches for an app that a tap starts,
which has none from the test. The loop ends with the script. Before and after such a pass the app is deleted and the
switches are taken back, also when a signal ends it, so that no other pass meets them. Nothing goes to Apple, and the
token is invented.

- Pass 23: the question over the rooms and "Allow"; the server knows the phone; a banner on the home screen and the
  number on the icon; the tap opens the room, and what else there was of it goes from Notification Center; the tap that
  starts an ended app opens it once. In front: nothing is shown for a room, on screen or not, but the administrator's
  test is. The line in place of an encrypted message, of two and of a group, and of a message named by its id alone,
  which opens its room or, as a server sends it, the list. After the sign-out nothing of ours is left.
- Passes 24 and 25: the section on, off, and on again; a server that sends none, one that sends to the official apps
  alone and one that fails; forbidden, with the way to the settings; no address from Apple; two workspaces. The system's
  line for an encrypted message is in English alone (pass 23): it follows the phone's language, not the app's,
  and a pass does not change the phone's.
- "Nothing was shown" is said only after `simctl push` has ended with 0 and the app has told of the arrival
  (`RUSTKET_UI_PUSH_LOG`), "nothing is left" and "no number" only where there was something before, seen the same way.
- What the system shows is looked for in a snapshot of its home screen (`Pushed.swift`), and no failure and no line has
  the words of a notification.

The tree is checked, and of the pixels only the numbers of rooms and folded sections and the letter of one's
own avatar, which has 4.5:1 on its ground as drawn: "I agree" can be reached by scrolling, a field and its
button lie above the keyboard (with the largest text the field alone), no control is smaller than 44 × 44
points, no answer opens the keyboard, the titles are in the pass's language, the app lives through the
background, and the system's accessibility audit finds no clipped text, no small target, no control without
a name and no text that ignores the text size. What else it finds stands in `audit.txt` and is judged beside
the picture, and so do two false alarms about clipped text: of every text field of the system (one line,
which scrolls), and of Russian texts that wrap at larger sizes and have a long word (it counts the lines
without the hyphens the system sets).

In the passes of the rooms also: every row and header is one element with the words of the texts' table, at
least 60 and 44 points high, none over another and the first not under the bar or the strip; the strip's
lines lie within the window, none over another; the title is in the pass's language; when rooms come from
below or above, the first row wholly seen has moved by 1 point at most; and where no room was opened, no request of
passes 8 and 11 marks anything as read or fetches messages.

Each walk that opens a room says at its end exactly which rooms the server was told are read, how often and in
which order (`expectOnlyRead`), and beside it why a room is not among them. In pass 12 it is as it is whether a
fling ends with the first unread message on screen: the frames tell, and the walk holds the server to that.
Pass 17 also compares the clocks: a frame that shows the message a read is about is earlier than the read
(`expectSeen`; lines `read` in `audit.txt` say by how much). A list at rest is told of only after three frames
that are alike. A line that goes with a finger counts in the frame that is being drawn, so that the read can leave
up to a sixtieth of a second before the screen shows it. Notification Center opened wholly sends the app to the
background; while a finger holds it halfway, and under Control Center, the app is on and its connection lives.

In the passes of a room also: the messages stand in their order without a gap, each is one element with words, no line
is wider than the window or over another, and nothing that lies over the list lies over something else or out of the
window. The tree does not have VoiceOver's order, so no walk checks that. "Nothing moved" is said of every frame that
the app drew: a Debug build writes where its lines stood (`RUSTKET_UI_FRAMES`), and in each frame every line is where
it was by 1 point (`expectStill`). First the walk sees that something came. While the list moves its lines go
together, as far as the finger, and after it as UIKit lets a list run out (`ListMotion`): from any point of a fling
the place where it will come to rest is the same, by 1 point, whatever hangs on the way, and each frame in time goes
as far as the one before it lets it. A fling in which no part is calm and at most 20 frames came in time proves
nothing. A list that could meet its upper end before a page was there was perhaps turned round there by UIKit: what it
goes after that is judged by itself, and `audit.txt` counts these flings. A fling may be 2 frames ahead of the clock
in the end, or 4 behind it. It cannot tell a shift forward by a frame's way or less in the last frames, which looks
like a frame that was skipped, nor a shift back where a list met its end. The frames of each start are
`frames/<test>-<n>.jsonl` beside the pictures: ids and numbers, no words. Lines `frames` in `audit.txt` have what was
measured. The audit changes the text size and may move the list by that: a walk measures after it, not over it. In the
end it puts the list back to the offset from before it (`_axAuditDereferenceCells…`), while the lines have got other
heights: that can be far above, past messages that were never on screen. The walk of all kinds of messages goes down
again for these, with a line `went back`.

A picture with avatars waits until the server was asked for each one that is seen and its colour and letter are
the server's (`needAvatars`, which knows the names of the mock's scene `rooms`). Pass 11 finds lines by their
identifiers and reads the whole list after each choice of the display.

Each test of passes 26 to 30 (`Changing.swift`, `MockChanges.swift`) starts on a server of its own and compares at its
end what that was asked to change (`expectChanges`): each change once for each tap, in their order, with its message and
whether it was done. The entries of the system's menu have no identifiers: they are found by their words, in their order
(`menu()`), and an entry with other words is counted and fails. The row's action "More…", which opens the menu as a
sheet, is there for VoiceOver alone. XCTest moves VoiceOver since iOS 27 (`Hearing.swift`: a tap puts it on the row,
flicks go through the actions, and what it says is read), but no two taps of XCTest do an action there: the walk holds
that the action is there, the hosted `MessageMenuTests` hold the sheet, and before iOS 27 the test is skipped. Who
reacted comes without the server: no walk sees that sheet wait or fail. VoiceOver is off again after the test, and a
walk that finds it on from a run that was cut off turns it off, with a line `voice`; until then it is on for everybody
else in that simulator.

The walks of threads (`Threading.swift`, `MockThreads.swift`) use the mock's room `roadmap`, scene `threads`, a server for
each test. Replies are compared as they came to the server: the thread, whether the room shows it too, whether it was
stored (`expectSent`); what was read by thread and room, in order (`expectReads`, which waits past the app's own delay,
so that one too many is seen). A tap on the bell is counted there as well: a second one that hides a lost first would
be two requests. The rows of the list are found by their ids, never by their words. Back in the room, or in the list, the
lines stand where they stood, by one point. The pass 23 holds a notification of a reply, since it needs the permission.

The mock tells an edit's text by its length and its digest, which the walks of passes 29 and 30 (`Editing.swift`)
compare with those of what they typed. The button between "Send" and "Save" rests for 0.8 seconds after each change of
its meaning. Two tests of pass 29 bring a finger down on it within 0.6 seconds of that, by the clock of the frames, and
try again, five times at most, with a line `button` each time that says how late it was. A third one does so with a
second finger on the edit's cross, whose place the cross of the draft's first quote takes. Where "Edit" has made the
change the app draws no animations: XCTest waits a second for their end before the next tap. A walk does not see where
VoiceOver was sent at the beginning and the end of an edit, nor what was said: `RoomEditTests` hold that.

The walks through the pictures (passes 33 and 34; `Picturing.swift`, `MockFiles.swift`) have a table of the room
`demo-pictures`: which file a row asks for, how large it stands there, and a point of it with its colour, which tells the
right picture, whole and in its place, from another one, a part of it and an empty place. A row is one element, but XCTest
has what is drawn in it: the symbol in a place tells whether a picture is on its way, failed or can never be shown, and
the row's label has to say the same. How often each file was asked for is counted by the mock (`filesAsked`), so that a
second request, one by the clock and one for a row far away are seen, and one that a repeated tap would hide.
Which files are asked for with nothing of their message on screen depends on how many rows the list makes ahead: none
that is further away than the list is high. XCTest does no action of VoiceOver: the walk holds that "Retry" is the row's
first one, `RowPictureTests` that it asks again.

The walks through the viewer (passes 37 and 38; `Viewing.swift`) know a picture by the viewer's own words: its name, its
place among all, its zoom; that the whole picture is drawn, and not an enlarged or a moved one, by its colours at the
places where the small one has them. The mock gives an older page, a picture in a thread, one of a user who is ignored,
one that is too large and one beside a link past the app (`MockFiles.swift`). A state that ends by itself is held at the
server. XCTest finds the buttons of the bars also while these are hidden, but calls them hittable only when they are
there. A finger that stops the list is not walked: XCTest waits until the
app is at rest before each touch, also one of the home screen's. The system's sheet follows only a slow finger on its
head, and no walk goes further than the sheet: nothing is saved, no permission asked.

The walks through files (passes 39 to 41; `Filing.swift`, `Sending.swift`, `PhoneFiles.swift`) go into pages of the
system: QuickLook, the player of films, the sheet for sharing, the photos, "Files". Their buttons are found by the bars'
identifiers and by their place in a bar, which iOS 26.5 and 27.3 both have, and no finger on them is in the app's record:
a tap counts by what comes of it, and a lost one is made again with a line in `audit.txt`. The photos are those that every
simulator has, and what arrived is read from the mock and searched for a place; that the phone's own ones have one is
asserted beside it. The files are put into "On My iPhone" by the test, through the folders of the simulator on the Mac, and
taken away at its end. `PassingWatch` looks into the app's `tmp` while a file is taken: the system's copy lies in
`<bundle id>-Inbox`, which `ChosenFiles.sweep` names. The pasted picture is put on the simulator's own pasteboard: with
Simulator.app open and its "Automatically Sync Pasteboard" on it would be the Mac's too. Nothing is saved, and no
permission asked. Not walked: the camera, which a simulator does not have, a file that is still being prepared, which ends
by itself, and what the system does with a file that was shared.

The walks that write (`Writing.swift`, `MockWriting.swift`) compare at the end of each test of passes 18, 21 and 22, and wherever
something was sent in 19 and 20, what the server was sent (`expectServer`): each request with its text and whether it was
stored, in their order, and the person's messages in the room as `rooms.history` gives them, by id, each once. `needSent`
goes by the row's words. With the keyboard they look at every frame (`expectNewestWhole`): the newest message ends above the
composer, no place between the lines is empty, and at rest the composer stands on the keyboard. In the middle of the
messages no line moves for it. What is typed is well spelt: a word that was sent as it was typed goes into the simulator's
own dictionary, which then corrects it no more. "Retry" that waits is told by the row's words, never by its buttons.

What a walk presses in the search: `app.searchFields.firstMatch` opens it, the button in the field clears it, and
the round one beside it cancels. The system gives none of them an identifier, and their names follow its
language: found by their place, the field in a tree by what it is (`Shown.swift`), since what is around it differs
from one iOS to the next. On a turned phone an open search leaves no bar: cancel first. At the largest text iOS
26.5 leaves 3 of the open field's 79 points under the keyboard: up to a tenth is only noted.

**Look at the pictures** after a change of a view: text cut off or over text, a control under the keyboard,
a wrong language, an empty screen, pale words in the dark.

Noted there with the reason beside them, and no failure either: lines of a menu (the system's height, 42
points), the system's alerts, the keyboard (an empty place for a suggestion by the bar it lies in), a workspace
that is called by its address, names and previews of rooms that end after their lines, the search field with its
two buttons, which the tree has with 28 or 38, 20 and 38 points (the system's sizes; only the field, what is in
it and the button right beside it, and only without an identifier of ours), "Close" of the page of a text and of
the display's sheet and those over a message, and the system's handle above it, 35 and 23 points high in the tree (pass 11 taps "Close" at both edges of those 35
points; since iOS 27 it takes a tap 20 points from its middle too, and before that a tap there is only noted),
links in the text of a message, which are as high as its lines (each is an action of the message as well), and
what does not grow with the text: the title and the buttons of the rooms' bar, "Close", the title of a room in
its bar and the letter of an avatar. The bar draws that title once more without an identifier: known by its
place and its words, so that a text cut off in the list still fails. Before iOS 27 the audit also says that a
field with the keyboard and a text in it ignores the text size, which it does not: the walks measure the field
instead. Nine more have a likely cause, not a proven one:

- The texts of the strip "Connection lost" that ignore the text size, before iOS 27 only: iOS 26.5 says so of all
  three at once in some audits and not in others. The strip's countdown draws them anew each second while the
  audit changes the size. On iOS 27 none of 100 audits did, also of an app slowed to three frames a second. A hosted
  test stands in for it: each text grows with each of the twelve sizes, and a strip that goes through them with its
  countdown running looks as one made anew.
- The number in the button to the newest message that ignores the text size, before iOS 27 only: iOS 26.5 said so
  three times. The button comes and goes with the text size, which the audit changes. A hosted test stands in for
  it: the number grows with each of the twelve sizes, and so does the button's place on the page, up to where it
  has no room.
- The line that says who is typing and ignores the text size, before iOS 27 only: iOS 26.5 says so in some audits and
  not in others. The line comes and goes while the audit changes the size. A hosted test stands in for it: its words
  grow with each of the twelve sizes and are whole in their line.
- The field for a message, also with the kept text of a closed room, the line over it, the one over unread messages and
  the question in the field's place with its button, whose size is "partially unsupported", before iOS 27 only: iOS 26.5
  on a slow Mac said so in some pictures and not in others with the same views. Likely the audit looks before they are
  drawn in the size that it has set. A hosted test stands in for it: each of them grows with each of the twelve sizes.
  "Unsupported" goes on failing.
- Any other element of which it says "partially", before iOS 27 only: the audit is asked up to twice more, for the text
  size alone, and it fails when the same element is named each time. What a view really does it says each time. So with
  one that is gone by then, in the same words: twice iOS 26.5 on GitHub's Mac said it of "this UILabel" in a room without
  a message, where no cell of a list can be meant.
- Clipped text and text that ignores the text size, both without an element, in a picture with lines of the
  list: the audit changes the text size, the list gives its cells to other lines meanwhile, and the element
  is gone. The same where the field over an open keyboard has left the list no place, as at the largest text on a
  turned phone: at the smaller sizes it has one. A hosted test stands in for it: at each text size every line looks
  as one made anew at that size, and each cell is as high as its content wants. A named element goes on failing, and
  so does a pass that has more clipped texts of them than this. The counts differ from run to run: these are the
  greatest ones seen and a fifth more, but at least nine, since one picture brings three to nine at once. Every other
  pass may have none, of the text size too.

  | Pass | Clipped text |
  |---|---|
  | 8 | 108 |
  | 9 | 92 |
  | 10 | 107 |
  | 11 | 104 |
  | 12 | 51 |
  | 13 | 114 |
  | 14 | 9 |
  | 15 | 45 |
  | 16 | 9 |
  | 17 | 17 |
  | 18 | 123 |
  | 19 | 201 |
  | 20 | 12 |
  | 21 | 74 |
  | 22 | 28 |
  | 23 | 9 |
  | 26 | 16 |
  | 27 | 20 |
  | 28 | 9 |
  | 29 | 56 |
  | 30 | 9 |
  | 31 | 18 |
  | 32 | 20 |
  | 33 | 9 |
  | 34 | 9 |
  | 35 | 9 |
  | 36 | 9 |
  | 37 | 9 |
  | 38 | 9 |
  | 39 | 71 |
  | 40 | 9 |
  | 41 | 9 |
  | 42 | 36 |
  | 43 | 9 |
  | 44 | 9 |
  | 45 | 9 |
  | 46 | 20 |
  | 47 | 32 |

  Text that ignores the text size has no limit in these passes, since the audit does not see it there: with the text of
  the messages held to one size on purpose, passes 12, 13 and 14 had 10, 15 and 2 such lines, no more than without that
  (up to 12, 21 and 6), and no element was named. What holds the rule is `testNoFontHasAFixedSize`, which reads the
  sources, and the hosted test.

- Clipped text of exactly two lines, in Thai only: "Loading rooms" and the keychain's sentence. They are whole
  in the pictures; the audit seems to break Thai lines elsewhere than the system does.
- Clipped text in the display's sheet, in every language. It is whole in the pictures, and each picture of the
  sheet holds the rows to the height of their words (`expectWholeChoices`). A header there that is said to
  ignore the text size at half height grows as well: at the largest text the audit has nothing to say of it.
- Clipped text in the card of a person and in a report. Over half the screen it is nearly every text there, and each is
  whole in the pictures. That no text has a limit of lines is held by `ViewSourcesTests`.
- Clipped text in the sheets over a message (its menu, the emoji, who reacted): an emoji, a name, the title of a group,
  not the same ones in each run. Each is whole in the pictures. That no text has a limit of lines is held by
  `ViewSourcesTests`.

The check of the contrast sometimes does not end (iOS 26 and 27; the same screen passes in other runs): after 15
seconds the audit runs without it, up to twice more, with a line that says so. The simulator's `testmanagerd` goes on
with it all the same, on a core of its own for each such check (a sample shows it in
`AXAuditContrastDetectionManager`, an hour later too). On GitHub's Mac with its three cores the third one left the
simulator without an answer to anybody. So the contrast is not asked for any more in the rest of that pass, with a
line at each picture, and `walks.sh` ends that program after the pass; the next test starts it anew. On a Mac under
load the whole audit can stay without an answer, while the app goes on drawing: after 80 seconds XCTest gives up, and
the audit is asked for once more, with a line `audit` that says so. The second time the whole test runs again, as
below.
A picture shows neither the dots of a password nor the keyboard while the cursor is in that field: iOS
leaves them out, the tree has both. When a half-typed password makes iOS ask whether to save it, the
walk answers "Not Now".

On a Mac under load a query of the app's elements can take longer than XCTest waits, three times 30 seconds, and so can
the audit and the turn of the phone. The test then runs a second time from its beginning (`WalkCase`), and `audit.txt`
has a line `a second try` with how many failures of the first one were left out. A pass has one such second try: an app
that hangs in both, or in another test, fails. Such a line is looked at as a failure is: the times in the log tell a slow
Mac from an app that hung.

iOS 26.5 at times says that the phone was turned and leaves the window as it is, for good. After 15 seconds the walk
turns the phone back and once more, with a line `turned-twice`. An app that does not turn fails. One cause is known:
Apple's automation for tests at times takes the simulator's home screen (SpringBoard) down when a pass begins, by a null
pointer in `XCTAutomationSession`, and after that no window turns until the simulator is booted afresh. So a failed run
tells the line of SpringBoard in `launchctl list` as `home screen:`, where `-11` stands for a crash. If that happened in
this pass, `walks.sh` boots the simulator afresh and runs once more those tests that failed by the turn and nothing
else, with a line `once more` in `audit.txt`; the first run's log stays, the second one's is `walks-<pass>-again.log`. A
test that fails again fails the pass. A crash from before the pass only costs a boot.

What lies over something else in the picture of a room is looked at in two snapshots: one can fall into a change of the
strip. What only the first one had is a line `in one snapshot` with the places.

The system may also refuse to start the program that holds the tests, or that program waits in vain for the
simulator's accessibility, or it hangs before it has answered to Xcode. When no test of a pass has begun for one of
these reasons, `walks.sh` boots the simulator afresh and starts the pass once more, with a line `a second start` in its
output and in `audit.txt`. The unit tests get none: the app itself is their program. A run that a signal cut off, as at
a step's time limit on GitHub, may leave its programs at work in the simulator: the next run boots it afresh too.

**Passes 32 and 36** count what is done to a person, and each report, at the mock (`Persons.swift`: `expectDeeds`,
`expectReports`): one for each tap. A tap on a person or on "Report" that seems lost is made again only after the mock was
asked, with a line `lost tap`. A card opens over half the screen, and the walk draws it up before it looks for what lies
further down. No walk holds a person whom the server does not know any more, since the mock cannot say so, nor a
notification's tap over a card; the hosted tests do.

Never reached by a walk: saving the acceptance and its failure, the start and a failed start, a
server being added, a refused "Add", a workspace being restored, removed, waiting for the keychain or
failed, a removal that fails, the warning that comes only after "Remove", "Load older messages" (the core follows
200 empty pages by itself first), another page over a room. The Kit's tests prove their logic.

The system's question before the window and the page in it are not ours: one picture each, no audit. A
tree file made while the page is open has no words, only kinds, places and lengths: an address with a
token could stand in it. The mock's page is tapped as a person does. Lines `page` in `audit.txt` say
that it took more than 15 seconds to come, lines `confirmation` that the machine was too slow to see its
"Sign in" off. Lines `typing`, in every pass, say that a field did not take at once what was typed; lines
`keyboard`, that a tap on a field opened none and was made again. One now and then is the simulator's; the same
field in several runs is a fault of the form.
The app writes down where every finger came down in it (`RUSTKET_UI_TOUCHES`). A tap by `Walk.tap` that left nothing
there after 10 seconds, nor after the app has answered a query, never came to the app: it is made again, with a line
`lost tap`, and is the simulator's. One that has come by then is not made again, unless the record says that the
finger was taken away (`cancelled`) and not lifted, and the button still stands under it: then once, with a line
`lost tap | the finger was taken away`. A walk that waits in vain has a line
`stuck-<test>` with the number of fingers so far and the place of the last. After `Walk.tap` that one is the tap's:
within the button in the tree of that name, the app lost the tap; beside it, the page moved between the walk's look and
the finger. Alerts, menus and a few buttons are tapped directly: there the last finger can be an earlier one. The
system's "Paste" is one of them: where its menu has gone and nothing has come into the field after 20 seconds, it is
chosen once more, with a line `paste | chosen again`. That happened on GitHub's slow Macs, once for both tries, with the
finger on the right place. The lines have the last steps to and from the pasteboard (`PasteNotes`): without "asked" the
finger has chosen nothing, "no text" has the pasteboard's error, "loaded" without "put in" is the field's own fault. A tap on the clock is the system's and not among the fingers: where the rooms have not moved at all after
it there is another, once, with a line `lost tap`. Where a covered message of `testHidden` stays covered after a tap
that came, the walk taps the same place once more, writes `second tap | answered` or `not answered`, and fails all the
same. A field that is not empty 5 seconds after as many deletes as its text is long gets more of them for what is left,
twice at most, each time with a line `lost key`: one now and then is the simulator's too. On iOS 27.3 the keys
of a test that come right after the return to the app are all lost, in a room without encryption as well (12 of 12
times at once, none of 12 a second later): pass 46 types them once more, with a line `lost keys`. Whether a finger on
an iPhone with iOS 27 loses them too has not been tried.
A walk's `tearDown` is not `async`: a tap or a typing that fails ends the test on the main thread, and an
`async` end waits there for itself, for as long as the step has time.
The line `return` in pass 8 says how often the walk looked before the strip was back: 0 means that the machine
was too slow, and that the walk proved nothing about old presence.
Lines `question` in pass 18 say how long after the question the first finger came down where "Send" had stood: later
than 0.6 seconds proves nothing, since the button works after 0.8, and the walk tries again, five times at most. A line
`button` in pass 29 says the same of the button between "Send" and "Save". A line `held | too slow` in pass 17 says that
the finger on Notification Center was lifted before the last look at the server: another message comes under a finger
that stays longer, three times at most, and numbers that were other than they should be stand in the line. After the
last try all say "this machine is too slow": pass 17 fails, passes 18 and 29 skip the test, with the times of all
fingers in the reason, for `EditButtonTests`, `RoomEditTests` and `RoomComposerTests` hold the rest by a clock of their
own. A line `message.close | too slow`, or with `message.show` or `message.text`, says that a message had gone, after
its 10 seconds, before the walk came to it: that button or its place was not tried there. After "Close" the same line
says that the message went when it may have been old enough to go by itself: that the button works is not shown there. A
walk tells `needMessage` when it did what brings the message (`since`), so that one which goes sooner is a failure. The
walk reads the words of a message in the look that finds it (`needMessage`) and taps its buttons by their place
(`tapMessage`), since a `tap()` that finds no button ends the test, and with `XCTExpectFailure` it ends it as passed. A
line `message.close | slow tap` says that the finger came more than a second after that look: it may have met what lies
under the message, a room in the list or the last message of a room. The app gives a request up after 60 seconds, and a
file after 30 without a piece of it: the mock sends half of a held file, and goes on with a large one alone, for about
100 seconds. Where audits or turns lie between the tap and the last look that needs the request or the file under way,
that look is `isUnderWay`: from five sixths of that time on it writes a line such as `saving-02-ring | too slow` where
it has ended, and before that it fails. `the page files | took one` says that the system's page for files went with the
first of several, as it does now and then: the walk closes the sheet and chooses again, three times at most.
`Control Center | lost drag` and `Notification Center | lost drag` say that it still lay over the app after the push
that closes it, as one does that is still loading, and was pushed once more: three times at most, and only while the app
says that it is covered. The app forgets who types after 15 seconds: while a picture or an audit of that line is made,
the mock goes on saying it (`whileTyping`), and where the line only says that everything told before has come, it goes
before the picture (`needToldBefore`).

Switches of a Debug build for the walks (environment of the app, `Debug/LaunchOptions.swift`):

- `RUSTKET_UI_STATE=<name>`: folders of its own; a new name is a fresh install, the same name a restart.
- `RUSTKET_UI_STILL=1`: no animations.
- `RUSTKET_UI_ADD=1`: "Add a workspace" is open from the start.
- `RUSTKET_UI_NO_CORE=1`: no core and an empty screen, for the hosted tests.
- `RUSTKET_UI_NOW=<ISO time>`: the clock of the rows' times stands still there, and their zone is UTC.
  Nothing else follows it, not the strip and not the time of saved rooms. A message that a walk sends gets
  a fixed time too, or the row would show another one in every run.
- `RUSTKET_UI_BACKGROUND=1`: once everything is saved on the way to the background, the app posts the Darwin
  notification `io.github.sokolcloud.rustket.ui.background-done`. Under a test iOS never suspends the app: a
  walk that ends it in the background waits for this.
- `RUSTKET_UI_FRAMES=<file>`: writes a line of JSON for each frame in which the list of a room looks different, and
  for every thirtieth: its number and time, how the list moves and where the finger is, whether the app is
  active, the part that nothing lies over, and the id, top and bottom of each line. In the simulator the file is one
  of the Mac's.
- `RUSTKET_UI_TOUCHES=<file>`: writes a line for each finger that comes down in a window of the app: its place, in
  points; and one when it goes, with the time it was down: `up`, `cancelled` when the system took it away, or `lost`
  when UIKit did so without a word. The line `stuck-<test>` ends with the last of these: `up` says that the whole tap
  came to the window, not that a view got it.
- `RUSTKET_UI_WRITING=uikit` or `=swiftui`, with `RUSTKET_UI_NO_CORE=1`: the list and the field over made messages,
  in a stack of UIKit or of SwiftUI (`WritingTrialWalk`). `RUSTKET_UI_FRAMES` then also tells where the composer and
  the keyboard are, and of the field numbers alone. `=plain`: a list and a field of the system's own, to see what of
  the keyboard's movement is not ours. Buttons in its bar change what stands in the composer and take the list away
  (`WritingComposerWalk`).
  `RUSTKET_UI_LETTERS=1`: its field corrects nothing. `RUSTKET_UI_ROOM_LEFT=<n>`: its field begins with a text that
  leaves room for n units. The walk needs the on-screen keyboard; after a boot the simulator hides it again until
  `simctl spawn <id> defaults write com.apple.keyboard.preferences AutomaticMinimizationEnabled -bool false`, and
  `HardwareKeyboardLastSeen` the same.
- `RUSTKET_UI_PUSH_TOKEN=<hex digits>`: the answer to a registration for notifications, in place of Apple's, a moment
  after it; the permission, its question and everything else are the system's. `RUSTKET_UI_PUSH_FAIL=1`: the answer is a
  failure, as it is for digits that are none. With `RUSTKET_UI_STATE` and neither of them the app has no notifications:
  no question comes over a walk, and no simulator is registered with Apple.
- `RUSTKET_UI_PUSH_LOG=<file>`: writes a line for each notification once it has happened: `arrived shown` and
  `arrived silent` (while the app was in front) and `tapped`; `removed <n>` when the app has taken so many from the
  Notification Center, and `badge <n>` when the icon has got that number; nothing of their content and no identifier. A
  walk that says that nothing was shown looks there whether the notification has come at all.
- `RUSTKET_UI_MEMORY=1`: the rooms, "My account" and the page with the new password say that the keychain cannot be
  used; nothing else changes.
- `RUSTKET_UI_CAPTURED=1`: the scene says that the screen is recorded, as no simulator does by itself.

The pictures may be public: only the mock's invented workspace appears in them.

## Accessibility

For VoiceOver, large text and a keyboard. What is said and where VoiceOver goes next is decided in
the Kit (`SpokenRules`, `SpokenRulesTests`); `ViewSourcesTests` reads the views' sources and holds
the rules below that can be read there.

- A message is one element. Its ways to a thread are actions with the words that are drawn. All that its menu offers is reached by its action "More…", and its reactions by "Who reacted" and
  "Add reaction" there.
- `App/Say.swift` is the only file that posts a notification. It gives a sentence the voice of the
  language the app shows; a phone in another language would read it with its own. Nothing spoken is
  logged.
- One way per event, never two. Where the pressed button goes away, VoiceOver is sent to the answer
  (`@AccessibilityFocusState`): the found server, "already added", a refused "Add"'s error, after
  "Back" and "Cancel" the field; what it reads there is the announcement. A sentence that appears
  while the finger stays elsewhere (the probe's error, a failed save) is announced once.
- `RootView` swaps whole screens without a navigation push: each new screen is told once and VoiceOver
  lands on its first element, the title. Headings are the screens' titles and the found server's name.
- Each screen of each workspace is a new screen. The title comes before the menu of the workspaces,
  so that VoiceOver lands on it. Restoring, waiting for the keychain and failed have their sentence as
  the title.
- Under the browser window nothing is said; when it is gone, VoiceOver goes to what stands there then.
  That "Sign in" of the confirmation has woken up is not said.
- The sign-in: a new panel sends VoiceOver to its heading, a refusal to the error's line. The refused
  field has the sentence as its hint until something is typed. "Signing in…" and "Checking the code…"
  are said after the return key only: by touch the finger is on the button that says it. That a mailed
  code has expired is said once, when the time is up.
- A field has its label twice: `TextField(text:prompt:) { Text(label) }` and the same `Text(label)` as
  its `accessibilityLabel`. SwiftUI gives the first to nobody, and VoiceOver would read only the
  prompt. Its help is its hint. Decorative symbols and rings are hidden.
- The address of a server is an `AddressText`: "Server address" is its label, the address its value.
- `SubmitButton` keeps its place and its identity while it works: another text in the same view, not
  disabled; it takes no tap then. No field takes the keyboard by itself.
- The address field keeps the system's keyboard for addresses. In Russian and Thai it opens with their
  letters, as on Android; the globe key is one tap away.
- What is read follows what is seen: an error stands directly under its field or above its button.
- A room is one element: presence, kind, name, marks, time and preview as its label, what is unread as its
  value. A header is a button and a heading, and says whether it is folded. The avatar and all symbols are
  hidden. VoiceOver's double tap goes the way of a finger's.
- The rooms' title says "Rooms" and the workspace, where the bar shows the workspace alone. VoiceOver is sent
  to it once, when the screen is new; a push and the way back are the system's.
- Text styles only, no fixed size; symbols grow with the text (`@ScaledMetric`). Everything scrolls. The one
  fixed font is the letter of an avatar, whose picture does not grow (`Screens/Avatar.swift`;
  `ViewSourcesTests` allows it there alone).
- No text is limited to one line. In a row the name and the preview end after two, at accessibility sizes the
  name after three; the room's page has the whole name. At those sizes the marks stand under the name, which
  would have no room beside them, and all five grow no further than fits a row. The bar does not grow: a long
  press shows its buttons large.
- A thread in the list is one element, as a room is; what its bell offers are actions. How a list ended is said once,
  each failure when it comes, or at the return to the page if it still stands there; that it loads once for a list that
  has no answer after a second, and never for its next page. What came under a thread is not said later. Back from a
  thread VoiceOver goes to its row, or to the first one; back from the list to the button in the room's bar.
- One's own avatar stands in the bar without the glass of iOS 26, which lightens it: in the dark its letter had
  3.1:1 to 3.8:1.
- Words have at least 4.5:1 on the ground they stand on, grey ones too (`SecondaryText`, not the
  system's secondary: about 3.4:1). `ErrorText` and `SecondaryText` have values of their own for
  "Increase Contrast", which a colour of the app does not follow by itself. An error has a symbol
  beside it: colour is never the only sign. The prompt of a field and a disabled button keep the
  system's grey.

## Differs from Android on purpose

- "Connect", "Add" and "I agree" fill the width, and the other button stands under them, not
  beside: they keep their place at every text size and in every language.
- The screen's title stands in the page, not in a bar, but for the rooms and what is pushed over them.
- The names of the address field and its help are above and under the field.
- The menu of the workspaces is a button beside the title, in the bar of the rooms apart from it, elsewhere
  scrolling with it; no drawer, and a tap on the title opens nothing. A workspace whose name is not unique is
  called by its address, which then does not stand a second time below.
- After the password the code's field does not take the keyboard by itself.
- While the login options are loaded again "Sign in" is off; it does not say "Signing in…".
- With VoiceOver a message stays until it is closed or another one waits. "Working…" before a sign-out shows only when the
  core takes longer than 0.3 seconds; taps are held at once.
- The confirmation is a panel of the screen and no dialog: a sheet over a window that closes gets lost,
  and an alert knows no button that waits.
- The page opens in a window over the app and closes by itself, also after CAS. When it ends and nothing
  can come any more, the sign-in is cancelled and says why, also when it could not open. Links from
  outside are dropped under it.
- A sign-in address that is no web address cannot open: iOS would end the app.
- Another workspace's sign-in does not take the person from a code or a confirmation. A refused link
  from outside ends a pending sign-in only when it was the only one there before the link and still is,
  and is not told while another one goes on.
- No presence before the first load and while the strip shows, neither a dot nor a word.
- The strip waits for the finger as the list does. At accessibility sizes it scrolls with the rooms.
- The name and the preview of a room may take two lines each.
- The cross of an edit works while the edit is saved; what is changed is asked about as ever.
- The search field stands at the lower edge, with the system's button to cancel. On a turned phone the bar goes
  while it is open.
- "Room list display" is a sheet, not a menu.
- The filters and the search field of the threads scroll with them.
- The menu of a message is the system's and fills no more once it is open; its "More…" opens the whole of it as a sheet.
- "Quote" opens the keyboard; Android leaves it closed.
- A file is shared from the menu of its message; Android has that in a menu on the file.
- A sound is held in the background and keeps its place.
- For half a second after a tap on a reaction no other tap on one counts.
- A picture that failed for its server's certificate or TLS is asked for again soon: it may have been the login
  page of a hotel's network.
- The keychain's sentence stands above the rooms, whatever the list shows.
- A long press on a room does nothing yet.
- The strip stands over a room at every lost connection, as over the rooms. Android shows it there only with the line
  about saved messages.
- A line of code that is too long is wrapped. Android scrolls it sideways.
- Which message goes on with the one above it is the facade's word (`followsPrevious`), with the time that the server
  sets. Android counts five minutes itself.
- Until the rooms are loaded a link in a message to its own server opens in the browser, as does one to a room without
  a message.
- A link to a room that lies under the one on screen goes back to it, and the pages over it are gone.
- A link or a quote that leads to a reply opens its thread, also when the room shows the reply too.
- A thread that cannot be opened closes its page and says why, whatever the reason; there is no "Retry" on it.
- There is no button to join a room that is only looked at.
- A failed message can also say that it may have been sent, and "Retry" is not offered where nobody may write.
- That "Copy text" has copied only the beginning of a text is said by ear alone. On the screen the row says that its text
  is cut.
- Without a connection a message waits and goes out by itself while the app is open; without a session it says "Not
  connected to the server: the message was not sent."
- An encrypted room has no button for files, and no field where Android asks before readable text goes into it.
- The messages and retries of a room go out one after the other, and a room that is left waits for its own and says when
  one was not sent.
- An international host is compared in ASCII: where a server's own address is set in other letters, its links open in
  the browser.
- An avatar that is a HEIC, an AVIF or a BMP stays a letter.
- iOS asks whether to save a password when somebody leaves the form with one half typed. That is the
  system's own question, about what stood in the field.
- The line "This workspace is already added." is not in the colour of an error.
- The language: without a choice in the app's settings the first of the system's preferred
  languages that the app has is taken. Android looks at the first language only
  (`docs/mobile.md`, Localisation).

## Generated, not committed

- `build/`: static libraries' XCFramework (`RustketCoreFFI.xcframework`, headers with
  `module.modulemap`), the Swift bindings (`build/generated/RustketCore.swift`) and the
  `native-static-libs` log, all from `build-rust.sh`.
- `build/kit/`: what `dev/ios-kit.sh` makes: the host's library, the bindings, Swift's build
  folder, the mock server's log.
- `build/derived`, `build/walks-*` and `build/shots`: the products, logs and pictures of `walks.sh`.
- `build/notices/THIRD-PARTY-NOTICES.txt`, from `build-rust.sh` with the device's slice.
- `Rustket.xcodeproj` and `Rustket/Info.plist`, from `xcodegen generate`.
- `Strings/*.json`, `RustketKit/Strings/L10n.swift`, `RustketKitTests/Generated` and
  `Rustket/Localizable` are generated too but committed: `cargo run -p rustket-l10n` writes them (`docs/mobile.md`, Localisation).
