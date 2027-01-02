# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Push gateway 0.2.0 (`rustket-push-gateway`, released separately, tags
  `push-gateway-v<version>`): it sends the pushes for Rustket on the iPhone
  to Apple itself, on a server whose administrator holds Apple's key for the
  app (table `[apns]`, `--check-apple` asks Apple whether it takes the key;
  `docs/push-setup.md`). Update the gateway first, then add the table: an
  older one does not start with it. Without a key such a push is refused and
  no longer passed to Rocket.Chat's gateway, which cannot deliver it. The
  official apps' pushes are passed on as before.

### Changed

- Android app: "Set as owner" on a person's card asks before it makes them an owner
  of the room. One tap was enough before.

### Fixed

- Android app: a second tap on "Save" of an edited message no longer sends the draft
  that was waiting behind the edit, and a text that somebody else changed meanwhile is
  replaced only by a tap after the app has said so.
- Android app: an edit that comes back after the app was closed, and whose first text
  could not be kept, says that saving it replaces a newer text.
- Desktop app: pressing Return twice while saving an edit no longer sends the draft that
  was waiting behind it.
- Android app: a file or picture you send now shows the newest messages, as a text does.
- Android app: a thread with an answer of yours that was not sent says so, in the room
  beside its count of replies and on the Threads page.
- Android app: when a thread is deleted while you write in it, your text and your
  replies there that could not be sent move into the room's field. They were out of
  reach before, and the room kept its mark of a message that was not sent.
- Android app: saving an edit while the newest messages are still loading says so,
  instead of "Not connected".
- Android app: a text that is cut at a field's limit no longer breaks an emoji, a flag
  or a letter with its accent.
- Desktop app: when you are removed from a room, or it is deleted, Rustket tells you
  about an edit there that was not saved and lets you copy its text. The edit was lost
  without a word before.
- Desktop app: the sign-in page asks a server that could not be reached again by itself,
  after 5 seconds at first and then once a minute, and the cursor is in the first empty
  field when the form appears.
- Android app: the sign-in page finds a server that was down by itself once it is back,
  and at once when the network returns, without a tap on "Retry".
- Android app: the mark of a room whose message is still to be sent by itself says
  "Waiting to be sent". It said "Waiting for the connection", also when there was one.
- Android app: a photo or video that you choose with "Photos and videos", take with the
  camera or share to Rustket, and a new profile picture, no longer carry the place where
  they were taken. Until now the newer versions of Android took it out only of what you
  chose. A file chosen with "Files" goes out as it is.
- Desktop and Android apps: a file whose sending ended without an answer from the server
  is no longer sent twice. "Retry" looks first whether it is in the room, and a file that
  turns up there by itself no longer stands as failed. The Android app now also says that
  such a file may have been sent all the same.
- Android app: a picture whose loading was cut off with the connection loads by itself
  once the connection is back. It could stay "The picture did not load" until a tap.
- Android and desktop app: a room opened right after the start, or from a notification,
  no longer stays unread after you have read its newest message. It could when the
  message was there before the server had said that it is unread.
- Android and desktop app: a direct chat or a mention that you open from a notification,
  read and leave within a few seconds is now marked as read. It could stay unread when
  the server's count came after the message was already on the screen.
- Android app: in a thread of a direct chat the box says "Also send to the chat". It
  spoke of a channel there.
- Android app: after "Retry" on a thread's first message that did not load, the page
  shows that it is loading. Its place was empty until the answer came.
- Desktop and Android apps: a deleted first message that still has replies says "Message
  removed" in the list of threads, as in the room. It said "System message" there.
- Android app: a report that you are writing is no longer lost by a drag down or a tap
  outside of its sheet. "Cancel" and Back close it.
- Android app: the same for "Send files" once you have typed a message there: the files
  and the message stay.
- Android app: a password, an address or a passphrase that you are typing is no longer lost
  by a drag down or a tap outside its sheet: the change of a password or an address (it has
  a "Cancel" now), the end-to-end encryption password, its change, and the deletion of
  your account.
- Android app: a sheet that must stay open while a call is started or files are handed
  over can no longer slip off the screen and leave a page that takes no taps.
- Android app: "Also send to channel", ticked or cleared while your last reply is still
  being sent, stays as you set it for the next one.
- Android app: with threads switched off on the server, a link to a reply that was also
  sent to the channel, or a quote of it, leads to it there. It opened a page that closed
  at once.
- Android app: the button to the newest reply counts new replies also in a thread that
  had none when you opened it.
- Desktop and Android apps: the first sign-in with end-to-end encryption no longer makes
  keys whose password it cannot keep. When the device's secret store refused the new
  password, the keys went to the server all the same, and after a restart the app asked for
  a password that you may never have seen. Now it says that the encryption keys could not be
  loaded, and "Retry" makes them. A new password is also no longer lost when the connection
  breaks off while the keys are on their way to the server. Where Rustket keeps secrets only
  in memory, save the new password before you close the app, as before.
- Desktop and Android apps: an encrypted room no longer says that it waits for another
  member while its key is still being set up on this device.
- Android app: with end-to-end encryption, the message field stays when you come back to
  the app, with your text and the keyboard, and you can type on while the keys load. It
  gave way to a line of text each time.
- Android app: a message that you send while the room shows the closed lock is never sent
  unencrypted. When the encryption ends at that moment, the text comes back into the
  field and the app says why.
- Android app: when you come back to the app, the newest messages of an encrypted room
  no longer close for a moment.
- Android app: an encrypted message that is not shown yet says "Enter your E2E password
  to read it" only when the app really needs the password. It said so also while the
  keys were loading.
- Desktop and Android apps: a message in the oldest encrypted format no longer carries the
  note that a part of it was not encrypted.
- Android app: when the encryption keys could not be loaded, "Retry" tries again at
  once. The button took no tap in the pause before the app's own next attempt, up to
  five minutes.
- Android app: when you come back to the app, an encrypted message that this device
  cannot open keeps its sentence while the keys load. It changed for a moment at every
  return, and what stood below it moved.
- Android app: a room that asks before a readable text goes out, because Rustket could
  not read yet which rooms were encrypted, stops asking as soon as it has read that. The
  question could stay until something else changed in the room.
- Android app: the second of two quick taps no longer answers a question that has just
  come up, such as the one before signing out, removing a server or deleting a message.
  Its button takes a tap only after the question has been there for a moment.
- Android app: when the phone's secure storage cannot be used, the page with your new
  encryption password says that the password is kept only until the app is closed.
- Desktop and Android apps: keeping a status that was to clear itself no longer takes
  its text away while you are online. The server clears the text of an online status
  that is set again without it.
- Desktop and Android apps: a name with brackets, a plus or a like sign finds its file
  in the list of a room's files. "photo (1)" did not find "photo (1).jpg" before, and
  "(1" was an error.

## [0.7.0] - 2026-12-30

### Added

- Desktop app: connections through a proxy. Rustket uses the one that is set on the
  computer, with its exceptions, also for live messages; Settings → General → Proxy
  shows it and sets another one by hand, with a user name and a password, or
  none. HTTP, HTTPS and SOCKS5 proxies work; configuration scripts (PAC) and
  Windows sign-in at the proxy do not. The password is kept in the system
  keyring, and a refused one is tried again only after growing pauses, so that
  it does not lock an account. The privacy policy now says what the operator of
  a proxy can see.
- Android app: "Select text…" in a message's menu opens its text on a page of
  its own, where any part can be selected, copied or shared.
- Android app: a message's menu can pin and star it, mark the room unread from it, and
  forward it to another room or person.
- Android app: a message written without a connection waits in its room and goes out by
  itself, once and in order, when the connection is back and the app is open, also after
  the app was closed and opened again (in an encrypted room only until the app is closed,
  and the message says so). While it waits it can be sent now or deleted, and the room list
  shows where a message waits or was not sent.
- Android app: a room can be muted from the room list's menu, and its notifications set
  from its details: what phones are told, @all and @here, the unread counter and the
  mention badges.
- Android app: a room's details list its discussions, and a team's main room the team's
  channels, with a search; a tap opens one, also one you have not joined. Start a
  discussion from that list or from a message's menu, with a name, people and a first
  message (none in an encrypted room, where the server could read it).
- Desktop app: "Reply in direct message" in a message's menu opens the direct message
  with its author and quotes the message there. A draft in it stays.
- Desktop and Android apps: the picture viewer goes on to the previous and the next
  picture of the room, the thread or the files list: with the arrow keys and buttons at
  the sides on the desktop, with a swipe, the arrow keys or a screen reader's actions on
  Android. Older pictures are loaded as you reach them.
- Android app: Rustket is in other apps' Share menu: share a text, a link or up to 10
  files, pick the workspace and the room, and it waits there for you to send. When the
  workspace cannot be loaded, the page says why and when it tries again, and offers
  "Retry now". A title that is too long is cut, and the app says so.
- Desktop app: a room or thread opens at once with its saved messages while the newer
  ones are loaded.
- Android app: a message can be answered and marked as read from its notification. A
  reply needs the unlocked phone; encrypted, read-only and omnichannel rooms offer none.

### Changed

- Android app: replies in a thread have a notification of their own, titled "Thread" and
  the room's name. Opening the thread takes it away; opening the room takes away the
  room's and those of all its threads.
- Android app: the bar over unread messages is one quiet line: its words jump to
  the first of them, the two ticks mark the room as read.
- Android app: the banner about your E2E password over the rooms is one row: a tap
  on its words opens it, the cross puts off entering the password.
- Desktop app: the window opens with the size it had, and maximized if it was.
- The privacy policy and the page on deleting your data say what this version
  does with unsent messages, replies from notifications, shared files and
  sign-outs that a server did not confirm, and what the operator of a proxy sees.

### Fixed

- Desktop and Android apps: a file sent in the moment in which an encrypted
  room's keys changed could, rarely, be uploaded unencrypted without the
  question that comes first on a server that does not encrypt files.
- A file sent as it is no longer reaches a room that began to encrypt while it
  was uploading, also while the app was in the background or reconnecting. It
  stays unsent, and sending it again encrypts it.
- Desktop and Android apps: the 401 page of a proxy or a guest network no longer
  signs you out.
- Desktop app: words typed into the search, the thread filter or the file name
  filter of an encrypted room are no longer sent to the server; the panel says why
  there is no field. The same holds for a room that was encrypted, until you agree to
  unencrypted text in it, and the search over all rooms leaves such rooms out.
- Android app: the same holds for a room's search, the filter of its threads and the
  names of its files: a sentence stands in place of the field where the words would leave
  the phone readable, also while the app does not know yet whether the room is encrypted.
  Where you may not write in a room that was encrypted, the button "Search unencrypted"
  stands under the sentence. After a lost connection the search over all rooms goes on
  only once the app knows again which rooms are encrypted.
- Android app: notifications also arrive for an account that was added under another
  address than the server's own. After the update, open the app once, so that it learns
  that address.
- Desktop and Android apps: a link beside a spoiler names the host it opens
  whether the spoiler is open or not, and the host stands on the same side of
  the spoiler as its link.
- Desktop and Android apps: the start is quicker with a large offline cache. The
  saved file is no longer read whole at every start but checked in the background,
  at most once a week. When it is damaged, or was written by a newer version,
  unsent and scheduled messages, drafts and the list of interrupted uploads are
  kept as far as they can still be read.
- Desktop and Android apps: Rustket starts and comes back after a lost connection
  with fewer round trips to the server. When a server refuses it for asking too
  often, it waits as long as the server says, and many apps no longer come back
  in the same moment.
- Desktop and Android apps: a slow answer of the server no longer brings back
  your earlier status, name or roles for a moment, and after the start "Busy" and
  "Invisible" are shown right away.
- Desktop and Android apps: loading older replies of a thread no longer skips
  one after a message only you can see, after a reply of yours that reached the
  server although sending it seemed to fail, or after a deletion the app had
  not heard of.
- When a server refuses every sign-in because of its own settings, Rustket says
  so at once and asks you to tell the server's administrator, instead of only
  "Connecting…".
- An encrypted room whose key is missing says to wait for a member, not to save
  your password.
- Desktop and Android apps: a server that limits requests at the start no longer costs
  the connection or holds back the saved rooms' updates and the waiting messages, and
  who chose "Busy" is not shown as offline meanwhile.
- Desktop and Android apps: a sign-out answered by a proxy's page is no longer taken as
  confirmed.
- Desktop and Android apps: the messages of a room go out one after the other, also when
  you retry an older one while a newer one is being sent.
- Desktop and Android apps: unsent messages keep their order when the clock is set back,
  and no longer wait for hours after a clock that was ahead is put right.
- Desktop and Android apps: with more than 100 direct messages, a failed request no
  longer discards the statuses that were already received.
- Desktop and Android apps: a message that was waiting and goes out by itself no longer
  marks its room as read: what others wrote meanwhile stays unread.
- Desktop app on the Mac: with Full Keyboard Access on, the space bar types a
  space in the message field instead of zooming the window.
- Writing a message on the desktop: a word or link wider than the field goes on
  in the next line instead of out of sight. The cursor stays in sight while you
  type and when the window changes its width, and a long text is shown whole
  again as soon as there is room for it.
- Desktop app: links, mentions and emoji under a closed spoiler are covered
  like the text around them, and a click on them opens the spoiler.
- Desktop app: a settings file that could not be read at the start is no longer
  replaced; it is kept beside the new one.
- Desktop app: the reason under an unsent message says what happened when it was
  sent, not that the server is unreachable now.
- Desktop app: without a system keyring, the notice says in your language where
  your sign-in is kept and what that means, instead of a technical error.
- Desktop app: quitting right after you sign out no longer leaves that sign-in
  valid on the server.
- Desktop app: a message that arrived without the app hearing of it, and was deleted on
  another device meanwhile, no longer comes back when the computer's clock is wrong.
- Desktop app: "Direct message" on a person's card opens the conversation with exactly
  that person, also after a change of the user name, and says so when the account no
  longer exists.
- Desktop app: started minimized, Rustket goes to the tray without showing its
  window for a moment, and no longer sometimes ends at the start under KDE on
  X11. When a link starts Rustket, its window is shown.
- Desktop app: going to an older message works also while an old message of yours
  waits to be sent.
- Desktop app: a thread whose replies could not be loaded loads them on the next
  connection.
- Desktop app: the emoji picker scrolls more lightly.
- Desktop app: people's pictures appear in search results and call cards as soon
  as they are loaded.
- Desktop app: All unreads, Activity and Later stay quick with many messages: a new
  message draws only its own row, and a room hidden behind such a page is no longer
  built.
- Desktop app: when the system keyring is locked or not ready at the start, Rustket no
  longer asks you to sign in again: your accounts wait and sign in once it is unlocked.
  If nothing happens, press "Try again" (always needed on macOS).
- Desktop app: a sign-out that could not reach the server, or was cut short by quitting,
  is finished later, for up to 30 days; if that never succeeds, Rustket tells you. This
  is not possible with secrets kept in memory only.
- Desktop app: a change of your permissions or roles shows in the open room at once; it
  could be missed after a change of the server's settings.
- Desktop app: many changes at once, such as "Mark all as read" in an account with
  thousands of rooms or a reconnect, no longer freeze the window: they are applied
  together.
- Desktop app: a message written before the rooms are loaded waits for them, and goes
  out encrypted if its room is encrypted. Edits and commands ask you to try again in a
  moment.
- Desktop app: an edit that could not be saved keeps its text, and an open edit is still
  there when you come back to its room. If the message can no longer be edited, the text
  is in the message field or can be copied below the messages. A reopened edit says when
  its message was changed elsewhere meanwhile.
- Desktop app: a failed upload stays with its file, name, description and message, with
  "Retry" and "Discard". "Retry" never sends a file readable that was to go out
  encrypted, and says when the file has changed.
- Desktop app: a slash command that fails gives its text back.
- Desktop app: when you are no longer in a room, Rustket says how many unsent messages
  were dropped.
- Desktop app: a proxy's page no longer signs you out when you press an app's button,
  and no longer stops flags, mention groups and Later from being saved on the server.
- Desktop app: a click into the search field takes the keyboard focus off the list
  beside it, so that Enter no longer also presses a button there.
- Desktop app: in All unreads the keyboard focus stays on its button when a room's badge
  appears or goes.
- Desktop app: pressing Enter twice on "Remove reminder" or "Remove from Later" no
  longer removes something else as well, and on "Send now" no longer sends the next
  scheduled message. "Delete all" for messages that were not sent on time is no longer
  confirmed by the second Enter.
- Desktop app: a deleted message leaves the open list of pinned or starred messages,
  files or search results at once, and loading more brings no row twice.
- Desktop app: when the picture shown from such a list is deleted, the viewer goes on to
  the next one, or closes after the last.
- Desktop app: the notice about a failed download shortens a long file name.
- Desktop app: signing out or removing a workspace while the system keyring is locked
  asks first if an encryption password that you have not saved may lie there. What could
  not be deleted goes once the keyring is unlocked.
- Desktop app: offline data that a sign-out or a removed workspace left behind is
  deleted at the next start.
- Desktop app: a settings folder shared by several computers no longer signs you out on
  the others.
- Desktop app: a settings file with a workspace that cannot be read is copied aside
  before it is repaired.
- Desktop app: messages that arrive while a picture or a dialog covers the room stay
  unread, and "Jump to latest" counts them.
- Desktop app: "Remove workspace" works for a workspace that your organization's policy
  suspends; before, nothing happened.
- Desktop app: pressing Enter to confirm the removal of one workspace can no longer
  remove another whose question has just taken its place.
- Desktop app: lists of files, threads and messages in the side panel no longer miss a
  row when something is deleted while they load.
- Desktop app: pressing Enter twice on the cross of a quote, of a poll's option or of a
  conversation's tag removes only that one.
- Android app: after a restart the app shows the workspace you used last.
- Android app: the question before signing out or removing a workspace names what
  will be deleted: drafts, unsent messages or unsent files.
- Android app: notices no longer cover the message field, and the button on the
  account screen says "Sign out", like its question.
- Android app on Android 8: the keyboard no longer opens by itself when you come
  back to a room or turn the phone, and the system's buttons stay visible beside
  the keyboard in landscape and, up to Android 9, over sheets.
- Android app: search results name mentioned people by their full names, as the
  room does.
- Android app: while the server cannot be reached, the strip over the rooms keeps
  its height from one attempt to the next, so the list no longer jumps under your
  finger, and "Retry now" does not break off an attempt that is under way.
- Android app: a reply that quotes a deleted message says at once that the
  message is no longer available, instead of loading older messages first, and a
  message that is too long only because of its quotes says so.
- Android app: a quick flick past unread messages no longer marks the room as
  read, and the "Unread messages" line stays where your reading began.
- Android app: a link to a message, opened right after you return to the app,
  shows its message.
- Android app: the reason under an unsent message or file says what happened
  when it was sent, not that the server is unreachable now.
- Android app: thread lists and the lines above thread replies name mentioned
  people by their full names, as the room does.
- Android app: with large fonts, a room's header, its encryption notice and the
  question before signing out can be read in full.
- Android app on Android 8: a picture that cannot be shown no longer brings up
  "Rustket has stopped".
- Android app: a sheet nearly as high as the screen, such as a long message menu, takes
  taps at once after it was pulled up.
- Android app: a room's notification also goes when the room was read on another device
  after a reply in one of its threads had arrived.
- Android app: opening one notification no longer takes away the others of the room the
  app was left in.
- Android app: when a server did not confirm a sign-out, or was removed, the device's
  push token is replaced.
- Android app: moving pictures (GIF, WebP) in the viewer are decoded in a separate, isolated
  process, as other pictures are, except HEIC and AVIF: a broken one can no longer end the app, and large
  ones play more smoothly.
- Android app: a command or an edit is no longer sent before the rooms are up to date.
- Android app: a reply from a notification is no longer lost when a proxy's page
  answers, and one to a room that was renamed or made private and is encrypted now is no
  longer saved unencrypted on the phone.
- Android app: a proxy's page no longer stops the registration for notifications.
- Android app: leaving a half-written discussion asks first; after a notification, a
  link or a share its words are still there while the app is running.
- Android app: a tapped notification or link shows its room, not the picture or text
  that was open over it, and after a restart the picture from before no longer covers
  what you opened meanwhile.
- Android app: without a connection, a room keeps its notification until it can show the
  message.
- Android app: notifications keep finding their workspace after an administrator changes
  the server's address while the app is connected.
- Android app: when a file could not be downloaded or saved, the message names the file.
- Android app, with a keyboard: a second Enter after taking a file out of "Send files",
  or after a refused change of the password or e-mail address, no longer closes the
  sheet.
- Android app: leaving or deleting a room from the room list while it is open beside the
  list no longer says first that the room is no longer available.
- Android app: pressing "Retry" twice, by keyboard or screen reader, in the room list's
  search or on the page for a new conversation no longer closes it with what was typed.
- Android app: notifications turned off without a connection are now also turned off on
  the server once it is reached again while the app runs.
- Android app: when a room is deleted, or you are removed from it, while a message of
  yours there still waits or was not sent, the app says so and names the room.
- Android app: when the server's answer to a reaction, an edit, a deletion, a pin, a
  star, following a thread or "Mark unread" is lost, the app says that it may have been
  done all the same, instead of that it failed. Deleting a message that is already gone
  closes the question.
- Android app: when a message you are editing was changed elsewhere meanwhile, on another
  device or by a moderator, the app says so and keeps your text instead of replacing that
  change without a word. Saving again replaces it.
- Android app: when a member action, a block or a report fails, the app says whether it may
  have been done all the same: no longer after too many requests, which it now names, and
  now also when the server failed or the answer broke off in the middle of a block. A block
  that found no connection no longer says that nothing was changed: an empty direct message
  made for it may stay.

## [0.6.0] - 2026-12-25

### Added

- Android app: video calls. A call in a room shows as a card with Join, and
  "Video call" starts one; it opens in your browser or in the call's own app.
  The phone does not ring for an incoming call yet.
- Android app: files go on being sent after you leave the app, on Android 14
  and later, also in encrypted rooms. A quiet notification shows how far they
  are and can cancel them.
- Android app: unsent messages and drafts of rooms that are not and were not
  encrypted stay on the device until you send or delete them or sign out. The
  app does not send them by itself.
- Android app: before you sign out or remove a workspace, the app warns you if
  something you have not sent would be deleted with it.
- Android app: report a message or a person to the workspace's moderators,
  and block a person from their card in any room, in the directory or in a
  search. Messages of people you ignore or blocked are collapsed to one line
  until you tap it.
- Android app: delete your own account, at the end of the profile screen.
  Where the workspace does not allow it, the screen says to ask its
  administrators.
- Android app: change your encryption passphrase, reset your own key, and
  switch a room's encryption or reset its key where the server allows it. A
  new private room can be created encrypted.
- Android app: before you pick a file in an encrypted room whose files go out
  unencrypted, the app says so. A received encrypted file carries a lock.
- Android app: on a wide screen (a tablet in landscape, a large foldable) the
  room list stays beside the open room.
- Android app: where a law asks for it, the app installed from Google Play
  asks Google Play for the age range and stays closed for people under 18, or
  until the age is confirmed there. The answer is not saved and not sent to
  anyone; accounts, drafts and unsent messages are kept.
- Android app: the terms of use, shown once before anything else. The settings
  link to them, to the privacy policy and to the support page.
- Android app: much easier to use with a screen reader and with a hardware
  keyboard. Messages are read as one item each, screens and results are
  announced, and the keyboard's focus is visible.
- Desktop app: text you typed and did not send, in rooms and threads, is still
  there after you quit, update or restart Rustket. Drafts of encrypted rooms
  are not written to the disk, and "Drafts & scheduled" says so.
- Desktop app: a message that waits says for what, with "Send now" and
  "Discard"; a refused one shows the reason. Rooms and threads with an unsent
  message carry a small grey mark.
- Desktop app: Rustket remembers which rooms were encrypted and asks once
  before it sends unencrypted text there.
- Android app: the same question before unencrypted text or a file
  goes into a room that was encrypted.
- Desktop and Android apps: a message that came unencrypted into an
  encrypted room carries an open lock.
- Desktop app: a crash leaves one line in `crash.log` in the log folder,
  without message text. Nothing is sent.

### Changed

- Desktop app: pictures and faces come by themselves after a
  lost connection, are there right at the start from the saved workspace, and
  stay visible offline.
- Desktop app: long rooms and threads scroll and take what you type without
  delay.
- Android app: it contacts Google's Firebase, which delivers notifications,
  only while you are signed in and notifications are on, and afterwards asks
  Google to delete the device's token and installation ID. The settings say
  when a server's notifications cannot reach Rustket.
- Android app: signing in through the browser opens in a sign-in tab that
  hands the result straight back to Rustket, where the default browser
  supports it.
- Android app: a notification goes away once you open the app if its message
  was already read on another device. With several workspaces, it names the one
  it comes from.
- Android app: open rooms do less work while people type and messages arrive,
  long rooms use less memory, and faces are there at once when you come back.
- Desktop app: the line with the replies under a message is blue only while
  the thread has unread replies, and grey once you have read it.
- Privacy policy: rewritten for the Android app. It names what is saved on the
  device, the notifications through Google's Firebase, the age check of Google
  Play and what you may ask of us. New is a page on how to delete your account.
- Desktop app: "Open file" opens documents, pictures, sound, video, archives
  and plain text; for other types it shows the folder. Saved files are marked
  as coming from the Internet on Windows and macOS.
- Desktop app: downloads from other sites end at 2 GB. Files of your own
  server are not limited.
- Desktop app: a server on plain `http://` is shown with a warning, and Rustket
  asks once before the first sign-in to it.
- Desktop app: the moderation console loads reports page by page, and says how
  many reports a question covers before you dismiss or delete them.
- Desktop app: long messages of apps continue behind "Show more", and long
  menus scroll.
- Desktop app, for administrators: Windows installations for all users only
  report new versions, also with `UpdateMode=prompt`. Roll out the new
  installer before you raise `MinimumVersion`.
- Desktop app, for administrators: run as root, as SYSTEM or elevated, the
  policy check scripts start only a copy that administrators alone can change
  (on Windows, one below Program Files). A check of a policy key fails for any
  other copy, for example a Mac app that a user dragged to Applications:
  deploy it owned by `root:wheel`. On macOS and Linux, start on login is not
  set up for a copy that belongs to another user or that everyone can change.

### Fixed

- Desktop and Android apps: after a reconnect the messages you missed appear
  sooner, and a server with an unreachable IPv6 address no longer keeps the
  app on "Connecting".
- Desktop and Android apps: rooms opened quickly one after
  another stay live, and the chat shown at the start no longer empties and
  loads twice.
- Desktop and Android apps: a room or thread is no longer marked read over
  messages you have not seen, such as those missed while the connection was
  down.
- Desktop and Android apps: lists of pinned, starred and mentioning messages
  and the room list load to their end also when their messages are very
  large.
- Desktop and Android apps: the line above a thread reply no longer quotes a
  message of someone you ignore or blocked.
- Desktop app: after you sign out, remove a workspace or sign in as someone
  else, a late answer to the earlier account no longer changes what you see.
  Another user of the same workspace finds none of its pictures.
- Desktop app: the administration opens the person you clicked last, and asks
  with the name before it makes an administrator, deletes, or resets a second
  factor or an encryption key.
- Desktop app: a message sent while the connection breaks waits and is sent
  again by itself, without arriving twice or being overtaken. In encrypted
  rooms it does not outlive a restart.
- Desktop app: after sleep or a change of the network it reconnects within
  seconds.
- Desktop app: the tray icon appears also when the desktop's tray starts late,
  and says "No connection" when an account has been offline for a minute. On
  Linux a window hidden in the tray comes back when the tray goes away, and
  notifications recover after a failure of the desktop's message service.
- Desktop app: a ringing group call no longer stops too early, and a passing
  server error no longer loses it.
- Desktop app: with software rendering, dialogs and menus no longer get darker
  while something moves, and no light squares stay in them.
- Desktop app: in lines that mix right-to-left and left-to-right text, the
  cursor, the selection, Home and End work as expected, and the app no longer
  ends there.
- Desktop and Android apps: photos stand upright in encrypted rooms and before
  they are sent.
- Desktop and Android apps: when the server signs you out, the login screen
  says how many unsent messages and drafts were deleted.
- Android app: signing in with a custom OAuth service in the style "Popup"
  works with the modern OAuth flow, and a sign-in that ran out of time says so.
- Android app: two-factor codes typed with Arabic, Persian, Hindi, Thai and
  other digits are accepted. When an e-mailed code no longer works, the app
  only offers to send a new one.
- Android app: a connection that breaks while a server is being added gives an
  error and "try again", where services were missing until a restart.
- Android app: notifications are no longer lost or held back when the app
  starts slowly, show when the message was sent, and are shown once.
- Android app: with the keyboard open in landscape or in a small window, the
  messages and the text you type stay readable.
- Android app: with a large font, names, buttons, sheets and the lists of
  members and files are no longer cut off.
- Android app: the back gesture over an open menu no longer closes the app
  with an error on Android 16.
- Android app: a reply that quotes a message is listed by its own text, not by
  the address of the quoted one.
- Android app: a paused video stays paused, and the typed user name is kept,
  when the phone is turned.
- Android app: Ultra HDR photos are shown right on Android 14.
- Android app: the message sent with a file no longer comes back in the next
  "Send files" sheet, where it could be sent a second time.

### Security

- Desktop and Android apps: better protection of the keys and files of
  encrypted rooms. In an encrypted room a quote shows the message it links
  to, and a quote of an unencrypted message is marked.
- Desktop app: a message written while the room encrypts is only ever sent
  encrypted. If encryption was switched off before it went out, it waits and
  says so.
- Desktop and Android apps: a link whose text reads like another address shows
  the site it opens. Links to rooms and messages open only the room they name.
- Desktop and Android apps: names, messages, code and notifications are shown
  without invisible characters that change how a line reads.
- Desktop and Android apps: answers of a server are limited by the memory they
  need.
- Desktop app: before a click on a button in a message goes to an app that did
  not write the message, Rustket asks and shows what is sent and to whom.
- Desktop app: stricter rules for where pictures of other sites are loaded
  from, also behind a proxy.
- Desktop app: updates and the start on login check more strictly which copy
  of Rustket they run, and log files hold less.
- Android app: pictures other people send are decoded in a process of their
  own, without access to the network or to the app's data. Photos in the HEIC
  and AVIF formats, and moving pictures opened full screen, are still decoded
  in the app itself.
- Android app: passwords and codes typed into a sheet are emptied when the app
  goes to the background, and "Save to phone" writes only to the place you
  chose.

## [0.5.4] - 2026-12-24

### Changed

- The rules of a video call's card, of reporting and blocking, of collapsed
  messages and of the terms of use moved into the shared core that the
  mobile apps use. The desktop app is meant to behave as before.
- The hint under the server address in "Add a workspace" says that you can
  leave out `https://`, and the warning about an encryption password that is
  not saved speaks of removing the workspace, as the rest of the app does.

### Fixed

- Messages, names and other texts on the screen with unusual direction marks,
  separators, very long syllables or characters that no installed font has no
  longer close or freeze the app.
- A long link or word in a text written from right to left, broken over
  several lines, keeps all its letters; some were left out at the first
  break.
- A key pressed in a long message being written, after the mouse wheel had
  turned the text away from the cursor, no longer closes the app. Nor does
  a change to a message whose lines end in the old Mac way, as some
  programs and bots send them.
- A letter typed into the filter of a list of choices in an app's message
  could close the app, when the list became shorter under the mouse.
- Signing in with a custom OAuth service whose login style is "Popup" now
  works on servers with the modern OAuth flow (and from Rocket.Chat 9.0 on):
  the server's web page opens, you press the service's button there, and the
  sign-in comes back to the app.
- When the connection broke halfway through loading a server's sign-in
  options, the sign-in screen showed only the password form, without the
  sign-in services or LDAP and without an error, until the app was
  restarted. It now shows the error with "Retry" and still offers "Sign in
  with browser" and the personal access token, also when the server answers
  that there were too many requests; then it asks again by itself once,
  about when the server's limit ends. Adding a server fails with that error
  instead of adding it under the name "Rocket.Chat".
- A two-factor code typed with a keyboard whose digits are not 0 to 9
  (Arabic, Persian, Hindi, Thai and others) is accepted; the server refused
  it.
- A reply that quotes a message showed the address of the quoted message
  before its text in the room list, in thread titles and excerpts, in
  notifications and reminders, in search results, in "Drafts & scheduled",
  in the bar above the composer when you quote or forward it, and in the
  suggested name of a new discussion. Only its text is shown now. In the
  room list, thread titles, reminders and the name of a discussion, a
  message that only quotes, such as one forwarded without a comment, is
  shown by what it quotes; in search results, the bar above the composer and
  the reminder dialogs by that or by the address of the quoted message;
  "Drafts & scheduled" and notifications of encrypted rooms show the address.
- A thread whose first message has nothing to show as a title is called
  "Thread" in the sidebar, in the inbox and in the line above a mention,
  where the title was blank.
- The room list says "Video call" for a room whose last message is a started
  call, where it said "System message".
- When the connection breaks while an answer is being read, the app says
  that the server is unreachable; it showed a technical text with the
  address of the request.
- "Delete my account" reports the account as deleted only when the server
  says so. A person who alone owns more rooms than the app can read from the
  server's answer is asked to confirm without their names instead of seeing
  an error; the dialog says that each of them gets another owner or is
  deleted with its messages. The app also notices sooner that the server has ended the
  session because the account was deleted elsewhere. The Russian line about
  rooms that get a new owner says that plainly.

## [0.5.3] - 2026-12-21

### Added

- Android app (released separately, tags `android-v<version>-<build>`): push
  notifications (in the Android builds since 0.5.2+2; the server's
  administrator points its push gateway at `rustket-push-gateway`,
  `docs/push-setup.md`); files in end-to-end encrypted rooms: received files
  and pictures are decrypted on the device, files sent from it are encrypted
  before they leave it; and the app tells the server that the user is away
  when it goes to the background, so the server does not hold back the
  notifications of the next minutes. On a server whose administrator
  switched file encryption off and allows unencrypted messages, files of an
  encrypted room go out unencrypted, as in the other clients; the app does
  not warn about it yet (where unencrypted messages are not allowed, such
  files are refused).
  The screens for changing the passphrase, resetting keys and a room's
  encryption switch are not built there yet.

### Changed

- The rules of files in end-to-end encrypted rooms, of a new encryption
  passphrase and of a room's encryption menu moved into the shared core that
  the mobile apps use. The desktop app is meant to behave as before.

### Fixed

- End-to-end encryption: after a passphrase change that the server took but
  whose answer was lost, a generated passphrase that had not been confirmed
  as saved was still offered "to save", although it no longer opened the key
  backup on the server. The app now checks it against the backup when it
  starts and stops offering it.

## [0.5.2] - 2026-12-18

### Added

- Android app (released separately, tags `android-v<version>-<build>`): data
  saved on the device, so that a start without the server shows the account,
  the room list and recent messages; the own account's screens (status,
  profile and avatar, settings, changing the password and the e-mail); and
  end-to-end encrypted rooms: the passphrase, reading, and writing text
  (send, retry, edit, quote). Files, the room's encryption switch and key
  resets are not built there yet.

### Changed

- The decryption of shown messages and the decisions of sending and editing
  in end-to-end encrypted rooms, the offline cache's rules and the profile,
  password and status rules moved into the shared core that the mobile apps
  use. The desktop app is meant to behave as before.

### Fixed

- Changing the e-mail or the password in the profile asks for the second
  factor the server will check: the authenticator code only where the
  server's setting for it is on; an e-mailed code only with its setting on, a
  verified address and, for an OAuth user, the setting that allows it;
  otherwise the current password. Before, a user with e-mail two-factor and
  an unverified address was asked for a code the server never mailed, while
  the password would have worked.

## [0.5.1] - 2026-12-17

### Changed

- A realtime update whose content passes the reading limit (512 MiB of
  counted weight, at most about 1.4 GB of memory while it is read) is
  dropped as it is read instead of being read whole (a 16 MiB update of tiny
  values took up to 1.8 GB), and a request whose answer is that large fails
  at once. A room whose last message is that large is kept without its last
  message, in realtime updates and when rooms are loaded; before, such a
  room was left out of a full load. A message that large only in its
  formatting data or in a structured part of an attachment is shown without
  that part (its text and captions kept), and a message quoting or pinning
  it keeps the quote or notice without the copied part, however that part is
  sized: a part is kept only when a reserve (1/32 of the limit, 16 MiB) is
  still left after it. A message, notice or room is not shown only when its
  own content passes the limit, or passes the reserve after a part that was
  kept (a message quoting or pinning a message sized for it can still be
  refused this way if tens of thousands of reactions or thread followers are
  then added to it); a message that large elsewhere is not shown, as in
  history.
- The third-party notices of the packages name the Rust standard library,
  which every build links, with its notice; the MIT and Apache-2.0 texts at
  their end come with the package on every system.
- The notice about a message that is too long uses the right plural form of
  "characters" for its limit. An external locale file that translated it
  needs the new keys `room_composer.too_long_one`, `_few` and `_many` (with
  `%{count}`) in place of `room_composer.too_long`; until then that notice
  shows the bundled text.
- In an encrypted room, a message whose encrypted form is over 1 MiB (about
  770,000 Latin letters, 390,000 Cyrillic ones or 260,000 Chinese or Thai
  characters; only on servers that allow such messages) is refused before
  sending, and the text stays; before, it was sent and Rustket could show
  it only as too large.
- A message whose formatting data the server sent too large or too deeply
  nested is shown with its formatting (bold, links, code) parsed from its
  text when the text is at most 64 KiB; a longer one stays plain text as
  before. This is a display change, not a protection.
- Thread lists, Later, All unreads, the decrypted-message cache, the offline
  cache writes, the message blocks of apps and the incoming event queue are
  now limited by size, not only by count, so a few very large messages take
  far less memory than before. Past the limit a thread whose first message
  is very large shows as "Message unavailable" in the sidebar (it stays
  kept, starred, flagged and followed), and the oldest starred messages stay
  in Later without their text, where they can still be removed. Activity
  still loads every room that mentions you, each within its own limit.
- A server answer whose records would take more than 1 GiB of memory is
  refused as too large (a history page is then asked for in smaller pages).
- Your own profile, a room opened in administration, a call's details and
  the team suggestions are read within the same memory limit per record as
  messages and rooms: one past it is refused as too large instead of being
  read whole. A sign-in answer over 8 MiB is refused as too large (a real
  one is about 2 KB).
- Very large answers of server methods (the history and search of older
  servers) are read without holding up other requests.
- Flags that were removed in the last 30 days now count toward the space of
  synced data, and a new flag is refused (with a message) when that space is
  full; removed flags free it after 30 days. Removing a flag always works.

### Fixed

- When Rustket's sync room grows past what Rustket reads, flags, Later,
  reminders and mention groups stay visible after a restart (as they were
  last read; changes still cannot be stored until it can be read again).
- Changes to flags, Later, reminders or mention groups that could not be
  stored because the sync room could not be read are sent as soon as it can
  be read again, without a new change or a restart.
- A sync room grown past that size, mostly by removed flags (a removal is
  kept for 30 days so that your other devices learn of it), is repaired once
  per session: Rustket reads it with a larger limit (up to 4 MiB) and writes
  back what any change would write, which drops the removals older than 30
  days (90 for mention groups) and entries it cannot read, and keeps
  everything else it holds (also data of newer Rustket versions). The sync
  room then reads again and waiting changes go out.
- A very large message, room or profile that an earlier version stored in
  the offline cache is read within a fixed memory limit at start; one
  larger still is left out of what is shown offline until the server sends
  it again. When a saved Later message cannot be read, the starred messages
  of its room are checked with the server again, so its Later item is no
  longer taken for unstarred elsewhere and forgotten when Later is full.
- A desktop notification whose text, picture address, buttons or encrypted
  content the server sent very large is cut without a full copy being made
  first, and a live update whose event name is far longer than any the
  server uses is ignored.
- A message that mentions more than about 3,800 people with long names
  could lose the mention of you; it is now found in the text.
- A quote's link is built from the server's `Site_Url` setting only when
  that setting is an http(s) address, and from the address you connected to
  otherwise, as "Copy link" already did.
- A thread takes its parent message only from its own room: a message of
  another room that carries the same id no longer replaces it.
- Editing a file message that has a description starts from that
  description, which is what the server changes; before, the editor showed
  the message's text and saving replaced the description with it.
- Scrolling up through a room's history no longer stops early where a
  hundred or more messages share one millisecond (an import, a bot), on
  servers whose page limit is the default 100 or higher.
- Member names, status texts and room names in search, mention completion,
  member lists, video call cards and the administration screens are bounded
  as in the room list: a very long one is cut instead of being kept whole.
  The details of a user in administration show the first 12 of their rooms
  and say how many more there are.
- The administration editors of a room and of a user no longer save a text
  the client had to shorten: such a field is read-only with a note, as in
  room settings and your profile.
- Your status text past its limit that arrives as a live status change is
  shown by its beginning and never saved back from the status menu or your
  profile, as one loaded at sign-in already was; a whole text that arrives
  later makes it editable again.
- The moderation console shows the first 16,384 characters of a very long
  reported message instead of laying out all of it.
- A user in the directory who has no username no longer opens a direct
  message addressed to their display name.
- Video call details, read receipts, omnichannel visitors, contacts and
  agents, teams, the members an encrypted room's key is sent to and the
  moderation console bound what other people wrote, as the room list does:
  a very long call title, name, address, report or reason is cut or left
  out instead of being kept whole, a call lists at most its last 1,000
  members and a contact at most 64 channels. A visitor's e-mail address
  over 255 bytes is never used as a transcript recipient, a member whose
  public key is over 16 KiB gets no room key, and the moderation list shows
  the first 1,000 characters of a reported text.
- The call details list the first 20 participants and the number of the
  others.
- The directory bounds each row it shows: a very long room title or topic is
  cut, a very long name is left out (the row shows the username or the id),
  and a row with an over-long id is left out of its page, which then lists
  fewer rows than the server sent. A user whose username is left out opens
  nothing and shows the picture of their account, never one looked up by
  their display name.
- A thread in the sidebar whose id an earlier version stored at a length no
  server gives (over 255 bytes) is no longer restored from the offline
  cache or from the threads you keep, so it is never requested; the
  settings file is left as it is.
- The room's files list bounds each file it shows: a very long file name is
  cut (a decrypted one too), a very long type or download address is left
  out (a file left without them may not open or download from the list), and
  an encrypted file whose encryption data is over 64 KiB shows as a file
  that cannot be decrypted. A file with an over-long id, and a file or
  member too large to read on its own, is left out of its page of the files
  or members list, which then lists fewer than the server sent.

## [0.5.0] - 2026-12-09

### Added

- Read receipts, on servers that keep them: a check at the right end of a
  message's first line, one while someone in the room has not read the
  message and two when everyone has (blue in the Rocket.Chat look), with a
  tooltip. Shown in a room's feed and its thread panels, not in
  omnichannel rooms.
- "Read receipts" in a message's menu, where the server keeps lists of
  readers: who has read the message and when, with a filter from 13
  readers on and 200 rows at a time. While not everyone has read it, a
  "Not yet" tab lists the members without a receipt, in rooms of up to 100
  members.
- Settings, Help: a "Read receipts" card with the server's two settings,
  the two marks and the rules.

### Changed

- In the quick switcher a user's avatar initials come from the display name
  alone, as in the directory.
- A click on a reaction sets what the message showed (add it, or take it
  back) instead of flipping whatever the server holds, so a second quick
  click no longer undoes the first. If the row was out of date and the
  server already holds that state, the click changes nothing until the
  message is updated.
- A message whose formatting is very large (20,001 to 24,576 parts, for
  example several thousand emoji) is shown formatted; it fell back to plain
  text. A link or image whose address is longer than 8 KiB shows its label
  as plain text, a mention longer than 255 bytes shows as plain `@name`,
  and an emoji with an over-long code shows as text.
- While the server keeps read receipts, Rustket reports your reading as
  the web client does: a room or a followed thread is reported read for
  each newer message from someone else that was on screen in the focused
  window with the view at the newest message, not only while it shows
  unread, so the marks your colleagues see follow what you have read. A
  room is still not marked before its first unread message was seen
  (unless "Mark rooms as read on open" is on). A room opened on such a
  server loads its first page once its live updates are subscribed, at
  most 3 seconds later. Without read receipts nothing changes.
- A message longer than 1 MiB is shown by its beginning with a note under
  it. Its "Edit" is not offered (an edit would replace the whole message
  with the beginning), and "Copy text" copies the beginning and says so.
  Very large or very numerous attachments, link previews, files and
  blocks of one message are shown up to a limit, with a note for what is
  not shown. Reactions show their true counts and "+N" when a message has
  more than 256 different ones.
- A text longer than 1 MiB is not sent: the editor says so and keeps the
  text (messages, edits, polls, captions, scheduled messages, a
  discussion's first message).
- A removed flag is remembered for 30 days; it was remembered for ever,
  and after a few thousand removed flags the flags, Later items,
  reminders and mention groups would have stopped syncing for good. A
  device that changed a flag while offline and comes back more than 30
  days after another device removed it can bring that flag back.
- Saving an omnichannel room's information sends its topic only when you
  changed it, so a topic another agent changed meanwhile is kept.

### Fixed

- The bar above the message editor that shows a quoted, forwarded or edited
  message keeps to one line: a first line or a user name too long for it is
  cut with "…", and the bar's close button always shows. Before, the text
  could run over the close button and past the bar's edge (in a thread
  panel, in a narrow room, or when editing a message with a long first
  line), and a long user name made the bar two lines high.
- Long names, file names and topics are cut with "…" instead of running
  over the controls beside them: results in the quick switcher (Ctrl+K),
  the file name of a running upload, a channel's topic and name in the
  directory, the room name in Drafts & scheduled and in the missed-messages
  dialog, a long section name in the sidebar (its counter and unread mark
  stay visible), names in the search From/In picker and its filter chips,
  mention suggestions, canned responses and omnichannel tags.
- In a narrow message column a long author name no longer pushes the time
  and the edited, pinned and starred marks out of the header: the name is
  cut first, and the badges after it get what is left.
- A word too long for its line (a file path, an e-mail address, a class
  name) breaks inside the word instead of running past the edge: in message
  text, notices, the upload dialog, draft previews and a certificate
  fingerprint.
- The unread bar and the connection strip put their buttons on a second
  line when the window is too narrow for one.
- A server or a proxy that answers a request with an endless or very large
  error page no longer makes Rustket hold it in memory until the request
  times out, and a failed download whose error page arrives a byte at a
  time ends within a minute instead of hanging: an error answer is read to
  at most 64 KiB.
- A very large answer from the server no longer has to fit in memory
  whole: lists of messages, rooms and users are read one entry at a time
  (an entry over 512 MiB is left out), and any other answer is read to at
  most 64 MiB (256 MiB for a method call). A request whose answer passes
  its limit ends with "The server's response is too large to load."
  instead of exhausting memory.
- A room's history continues past a page of messages that cannot be
  loaded; it stopped there. Lists that load in pages (the inbox feed, a
  thread's replies, the search in a room's panel, omnichannel history and
  contacts) no longer repeat entries or end early when an entry had to be
  left out.
- The quick switcher, mention and room suggestions, search and the list
  of who is online no longer come back empty because of one entry Rustket
  cannot read: that entry is left out.
- A message too large for the connection (over 16 MiB) no longer makes
  every Rustket in its room reconnect at once, again and again, each time
  someone reacts to it or replies in its thread: the pauses between such
  reconnects now grow up to 30 seconds until the connection has held for
  ten minutes. Within ten minutes after a connection problem, such a
  message can delay the reconnect by up to 30 seconds; Retry now
  reconnects at once.
- The notification for a very long end-to-end encrypted message carries at
  most 4 KiB of its text.
- A log line about a server record that could not be read no longer
  carries an identifier longer than 64 bytes.
- A message, a thread reply or a room preview of any size or shape no
  longer makes Rustket slow or short of memory: every message is brought
  to a bounded size when it arrives, from the server or from the local
  cache. A very long error text from the server is cut.
- An encrypted message too large to decrypt says so, in the room, in the
  room list and in its notification.
- The moderation console shows a reported message that cannot be loaded
  as a placeholder, with the actions on its author, instead of leaving
  the report out.
- In a large room the notification of an older-format encrypted message
  no longer shows its ciphertext.
- Enter in the "Upload file" dialog uploads the file shown, also right
  after a paste and from the File name and Description fields, where it
  did nothing. A held Enter uploads one file only (in the Message field
  it uploaded every queued file), and Shift, Ctrl, Alt or Cmd with Enter
  in the Message field no longer upload. In the "Notify everyone?" and
  "Notify everyone online?" questions Enter still does nothing until Tab
  or Shift+Tab reaches a button; a focused Upload button on the last or
  only file no longer passes its focus to that question's Send (a second
  Enter used to notify the room).
- With a thread open, only one message box shows a dialog at a time: a
  dialog of the room's message box waits until the thread's closes. A
  file dropped while the room's upload dialog is on screen joins its
  queue instead of opening a second dialog in the thread.
- A room, a subscription, a user, an omnichannel inquiry or a live event
  of any size or shape no longer makes Rustket slow or short of memory:
  each is brought to a bounded size when it arrives, from the server or
  from the local cache. A topic, announcement or description over 64 KiB,
  a name over 300 characters and a status text or bio past its limit are
  shown by their beginning. In the room's settings, your profile and an
  omnichannel room's information such a field is read-only and says "Too
  long to edit here" (saving it would replace the original with the
  beginning); every other field still saves. An omnichannel room with
  more than 256 tags cannot be saved from its form.
- When the flags, Later items, reminders and mention groups kept on the
  server are too large to load, Rustket leaves them as they are and stops
  syncing them instead of writing over them or creating a second hidden
  room for them.
- In a room whose list of muted members is too large to load whole, the
  message box stays enabled and the member list offers both Mute and
  Unmute: the server decides.
- An encrypted room whose key cannot be identified waits for its keys
  instead of creating a new key.
- A deletion of more than 10,000 messages at once reloads the room's
  history instead of removing the messages one by one.

## [0.4.1] - 2026-12-03

### Changed

- When a workspace cannot connect, its reconnecting banner says why from the
  second attempt on: the server unreachable, no answer in time, or a server
  that refuses the live connection with an HTTP status (for example 404
  from a proxy that passes only plain HTTP requests, not WebSocket
  connections). Rustket keeps retrying as before.
- A very long message is shown in steps. Its text, quotes, attachment texts
  and link previews together show at most 16,384 characters; where that
  ends, the part is cut with **Show more**, and what comes after it
  (further attachments and images included) waits behind one **Show more**
  at the end of the message. Each click shows up to 65,536 characters more,
  and **Show less** folds it again. Before, **Show more** showed the whole
  message at once, however long. Apart from the limits below, messages of
  ordinary length look as before.
- In a message of any length, until **Show more** is clicked, a table
  shows at most 50 rows and 1,024 characters of a cell, a line of code at
  most 1,024 characters and a formula at most 4,096; where something is
  cut, **Show more** shows the rest (**Copy** of a code block still copies
  all of it). In a past chat opened from **Contact history**, **Show
  more** cannot be clicked.
- A mention shows at most 64 characters of a user's or channel's name,
  followed by "…"; clicking it still opens that user or room.
- The tooltip of a reaction names at most 20 users, then "+N"; the dialog
  of who reacted lists at most 200 users per tab, then "+N".
- A link whose address is longer than 8 KiB is shown as plain text and
  opens nothing, and no image or avatar is loaded from such an address.
- A message shows at most 10 link previews.
- Text that the server marks as an emoji but that is not one, and an
  emoji followed by a long run of combining marks, are drawn as text
  instead of with the colour emoji font.
- A search result whose first match lies beyond the first 16,384 characters
  of the message shows the start of the message, without highlights.

### Fixed

- Messages, edits and deletions made while Rustket was disconnected (the
  computer asleep, the network away) are no longer missing from an open
  room after it reconnects. Before, a message sent or a page of history
  loaded right after waking, or a new message arriving at the moment of the
  reconnect, could make the room catch up only from that moment, and what
  was written during the outage stayed missing until the room was loaded
  again. A room whose catch-up fails is now loaded again instead of waiting
  for the next reconnect.
- A workspace no longer stops syncing when **Retry now** is clicked while
  it is offline and a sync it started earlier is still running; before,
  it did not sync again until Rustket was restarted.
- Ctrl+Z undoes and Ctrl+Shift+Z or Ctrl+Y redo in the message editor of a
  room and of a thread, also while editing a message (⌘Z and ⇧⌘Z on macOS),
  with a Russian or other non-Latin keyboard layout too. Typing is undone
  word by word; a paste, an autocomplete, an emoji or a format is undone in
  one step; a sent message does not come back.
- A starred thread opened from Favorites shows the room at the thread's
  first message, highlighted, next to the thread, also when that message is
  older than the loaded history; before, the room opened at its end. Any
  jump from the bottom of a room to an older message (search, Activity,
  Later, links) no longer falls back to the end of the room.
- The ID of a SAML sign-in request is now always a valid XML ID. About one
  request in six had an ID that started with a digit or a hyphen, which a
  strict identity provider may refuse.
- Signing out and back in quickly no longer loses the new sign-in, so the
  next start no longer asks to sign in again; and signing out right after
  signing in no longer leaves the token of that sign-in in the keyring.
- A malformed message or list from the server no longer puts part of its
  text into the log: errors about server data say what kind of value was
  expected, never the value.
- Any member of a room could send a message that made Rustket use tens of
  gigabytes of memory or freeze while the room was shown: a huge text or
  quote, a huge table cell, line of code or mention, or thousands of
  reactions. Rustket now lays out only about as much of such a message as
  it shows, in the room and in the pinned, starred, mentions and search
  panels, and only the start of a huge topic in the room's header. This is
  a first step: other data from a server can still make Rustket slow or
  use much memory.

## [0.4.0] - 2026-11-28

### Added

- Enterprise policy: an organization can enforce 15 settings of Rustket
  through Windows Group Policy or Intune, macOS configuration profiles, and
  JSON files under `/etc/rustket/policies/managed/` on Linux. They cover
  the workspaces every user has, whether users may add or remove
  workspaces, which servers may be used, https only,
  certificate exceptions, how updates are handled, the password and
  personal access token sign-in, keeping secrets in a file, notification
  previews, the renderer, launch at login, the organization's name and
  support link, and a minimum version. Changes are picked up while Rustket
  runs. The guide for administrators is
  [docs/enterprise.md](docs/enterprise.md), the reference of every setting
  [docs/policies.md](docs/policies.md).
- Settings → Policies lists the policy settings in force, where each one
  comes from and whether it applies, with **Copy report**; the tab is there
  only when there is something to show. A setting the policy enforces is
  marked "Managed by your organization" (or with the organization's name)
  and cannot be changed; when the policy goes away, your own choice is
  back. The login screen says when sign-in methods are turned off.
- A workspace the policy does not allow is suspended: it stays in the list,
  marked "Suspended by your organization's policy", keeps its sign-in and
  its data, and does not connect until the policy allows it again. Uploads
  to it that are still running are cancelled and named in a warning.
- When the policy does not let users add or remove workspaces, the add and
  remove actions are hidden, a link to a server that is not in the list is
  refused with a notice, and when no workspace is configured a plain screen
  says that the organization manages the list.
- When the policy cannot be read or requires a newer version of Rustket, a
  screen replaces the window and says why, with the organization's name
  and support link, the policy details and **Copy report**; for a required
  update it offers **Check for updates** where Rustket may install updates.
- `rustket --dump-policy [FILE]` writes the policy in effect as JSON to
  FILE (or to standard output) and exits.
- The release has `Rustket-<version>-policy-templates.zip` for
  administrators: the Group Policy templates (ADMX and ADML, English and
  Russian, also for Intune), a macOS configuration profile, an Intune
  preference file and a Jamf Pro schema, the JSON schema and an example
  file for Linux, the reference of every setting, and PowerShell and shell
  scripts that check the policy of a computer for inventory and compliance
  tools.
- The deb and rpm packages own the empty folder
  `/etc/rustket/policies/managed/` and install the Linux schema and example
  under `/usr/share/doc/rustket/policy/`.
- **Keep a diagnostic log file** in Settings → Privacy & storage (off by
  default): after a restart Rustket also writes its log to a file, which
  **Show log folder** opens. At 2 MiB the file is renamed and a new one is
  started; only the previous file is kept. The log holds no passwords,
  tokens or message text.

### Changed

- A Windows installation for all users reports new versions and no longer
  offers to install them, unless a policy says otherwise.
- Launch at login shows as off when you turned the entry off in the
  system's own startup settings: Task Manager or Settings → Apps → Startup
  on Windows, Startup Applications on GNOME. Turning it on in Rustket turns
  it on there again.
- The log on standard output no longer contains colour codes when it is
  redirected to a file.

## [0.3.2] - 2026-11-26

### Added

- Each thread in a room's Threads panel has a bell on the right, as in
  Rocket.Chat: it shows whether you follow the thread, and a click follows
  or unfollows it without opening the thread. The unread dot moved under
  the bell. Under the preview, the avatars of up to two followers and "+N"
  for the rest come before the reply count.

### Removed

- **Show avatars in the room list** in Settings → Appearance: it never
  changed anything.

## [0.3.1] - 2026-11-26

### Changed

- Opening a room no longer marks all its unread messages read at once. As
  in Rocket.Chat, the room stays unread until you have seen its first
  unread message, and is then marked read when you reach the bottom. While
  the first unread message is above the screen or not loaded yet, a bar at
  the top of the timeline shows the unread count with **Jump to first
  unread** and **Mark as read**; Escape marks the room read at once.
  **Settings → General → Messages → Mark rooms as read on open** brings
  back the old behaviour.
- The Threads panel of a room shows each thread's first message in at most
  two lines, ending with "…", as Rocket.Chat does.
- Sidebar search matches a thread by its own text only, not by the name of
  its room, and the section arrows collapse sections while you search.

### Fixed

- **Clear after** of your status follows the expiry kept by the server
  (Rocket.Chat 8.6 and later): a status set in Rocket.Chat web or mobile to
  clear "until Nov 28" shows that in Rustket instead of "Never", and the
  time you pick in Rustket is sent to the server. A status that expires
  while notifications are paused with **Busy while paused** goes back to
  busy, not online.

## [0.3.0] - 2026-11-25

### Added

- A terms of use screen ("Before you start") on the first launch, shown
  once to existing users too: what is not tolerated, how reports and
  moderation work, the tools you have, how your data is handled, and links
  to the full terms and the privacy policy. Rustket does not connect to
  your workspaces, show notifications or open links until you click
  **I agree**, and the window stays on screen until then even with
  **Start minimized**; **Quit** closes the app.
- Block and unblock in direct messages: **Block** / **Unblock** in the User
  info panel of the other member (Block asks first). Neither of you can
  send messages in that direct message, and their messages in it are
  collapsed behind "Message from a blocked user" (a click shows one).
- **Report user** sends a report about a person to the workspace's
  moderators, from the "…" menu of their message (next to Report) or from
  their User info panel.
- Hidden words, in Settings → Privacy & storage: messages from others that
  contain one of your words or phrases (in the text, a file's name or
  description, or a quoted message) are collapsed in every room behind
  "Hidden by your hidden words", and their notifications show "New message"
  instead of the text. **Whole words only** is on by default; case is
  always ignored.
- **Delete my account…** in My account → Security, when the workspace
  allows it. You confirm with your password (or your username for accounts
  without one); if you are the last owner of some rooms, Rustket lists which
  rooms get a new owner and which are removed, and asks again.
- **Import…** next to the theme picker (Settings → Appearance) and the
  language picker (Settings → General): copies the theme or locale `.toml`
  files you pick into the right folder, after checking them. Nothing is
  copied if one of them is not usable.
- Downloads you save to a place you choose: the "Download finished" toast
  has **Show in Finder** (macOS, the file is selected) or **Show in folder**
  (Linux, Windows).
- Settings → Help has a "Support and contact" card with links to the
  support page, the privacy policy and the terms of use.
- macOS: the menu bar follows the interface language, and Rustket adds its
  own items and menus to it.
  - **Rustket**: Settings… (⌘,); About Rustket now opens Settings → About.
  - **View**: Enter Full Screen.
  - **Window**: Minimize, Zoom, Close (⌘W, hides the window), Rustket (⌘0,
    brings it back, as does a click on the Dock icon) and Bring All to
    Front.
  - **Help**: Rustket Help (Settings → Help), Support, Privacy Policy and
    Terms of Use.
- macOS: when notifications are turned off for Rustket in System Settings,
  **Send test notification** says so instead of only playing the sound, and
  Settings → Notifications shows a row; both have **Open System Settings**,
  which opens Rustket's notification page there.
- macOS: a Mac App Store build of Rustket (in the App Store once Apple has
  reviewed it). It updates through the App Store instead of the built-in
  updater, runs in the App Sandbox, keeps login tokens only in the Keychain
  (or in memory), and "Launch at login" registers Rustket as a login item
  (macOS 13 and later), which macOS may ask you to allow in System
  Settings → General → Login Items. The dmg from the release page keeps
  the built-in updater.

### Changed

- About (Settings → About) shows the developer, links to support, the
  privacy policy and the terms of use, **Third-party notices** (where the
  package includes them; not in the .deb), the Rocket.Chat server
  documentation and a note that Rustket is an independent client, not
  affiliated with Rocket.Chat. The "Rocket.Chat website" link is gone and
  "Documentation" is now "Rocket.Chat server documentation"; the tagline
  no longer calls Rustket a Rocket.Chat client. On macOS the notices are a
  `.txt` file that opens as a read-only copy outside the app, so macOS does
  not ask for "App Management" permission.
- A file you download to a place you choose is written to Rustket's cache
  first and moved there when complete, so no `.part` file appears next to
  it while it downloads.
- macOS: the window keeps the native traffic-light buttons. Rustket's own
  title row (workspaces and the settings gear) runs next to them; with
  "Use system window title bar" on, the workspaces stay in the left column
  under a plain title strip.
- macOS: notifications go through the current macOS notification system.
  macOS asks once whether Rustket may send notifications, with the first
  one; you can change it later in System Settings → Notifications → Rustket.
- macOS: with Language set to "System" (Settings → General), the interface
  follows the macOS preferred languages (System Settings → General →
  Language & Region) when Rustket is started from Finder or the Dock.
- macOS: the app lists its five languages to the system, the local network
  permission prompt explains why Rustket asks, in those languages, and the
  app is in the Business category.
- macOS: sounds, idle detection (automatic away) and opening downloaded
  files, folders and the third-party notices no longer start helper
  programs.

### Fixed

- macOS: Quit Rustket (⌘Q) quits like the tray's Quit: settings are saved
  and unsaved administration settings are asked about first.

## [0.2.11] - 2026-11-25

### Added

- Two schemes for unread indicators, in Settings → Appearance → Unread
  indicators. **Rocket.Chat**, the new default (existing installs included),
  looks like the Rocket.Chat 8.9 web client and the official desktop app.
  **Rustket (original)** keeps the previous, quieter look unchanged.
  Notifications and sounds are the same in both.
- Under Rocket.Chat:
  - Room badges are red for mentions of you, blue for unread threads,
    orange for `@all`/`@here` and grey for everything else counted. They
    show full numbers and no dots. Unread room names are brighter, and a
    room's notification settings leave its badge alone, as in Rocket.Chat.
  - Collapsed sidebar sections show the summed counter, and their tooltip
    lists what is unread.
  - In a room:
    - The Threads button shows a counter.
    - An unread thread summary is filled blue.
    - Mentions are coloured text, without `@` unless your account's
      preferences show the symbol.
    - Highlight words are white on red.
    - A message you jump to is pale yellow for two seconds.
  - The window title, tray, Dock, menu bar and workspace icons count all
    unread messages, like Rocket.Chat. The tray, the Dock and the workspace
    icons show `•` when there are only alerts.
  - The tray icon and the window icon (X11 and Windows) get Rocket.Chat's
    red badge (1–9, `+9` or a dot). Workspace icons get a grey badge.
  - The colours come from new `rc_*` theme tokens that themes may override.
- Settings → Help, the README and the theme documentation describe both
  schemes.

### Fixed

- The "…" menu of a message in a room or thread no longer vanishes on the
  first mouse move when it opens above the message, and no longer blinks
  when it opens below it.

### Changed

- macOS: the dmg and the app are signed with a Developer ID certificate and
  notarized by Apple, so Gatekeeper no longer blocks the first start.
  Signing and notarization run in the release workflow (see
  `docs/release-signing.md`). The first start after updating from an
  unsigned version may ask once for access to the saved login in the
  keychain.

## [0.2.10] - 2026-11-24

### Fixed

- Links in messages open again. In a scrolled list, the slightest mouse
  movement during the click cancelled it, so links in the room timeline,
  in thread replies and in the Activity and All unreads feeds did nothing,
  and only links near the top of a list (such as a thread's first message)
  worked. Clickable rows in Activity and in the Pinned, Starred and
  Mentions panels missed clicks the same way.
- Jumping to a message (from Activity, All unreads, search, Later, a
  message link or the Pinned, Starred and Mentions panels) no longer shows
  a narrow coloured strip and an otherwise empty room for a few seconds;
  the highlighted message is shown at full width.

### Changed

- macOS: the menu bar icon is a monochrome glyph that follows the light or
  dark menu bar, like the system's own icons: a dot for mentions and
  `@all`/`@here`, a ring for other unread.
- macOS: the Dock icon shows the number of mentions (direct messages
  included) as a badge.
- macOS: the app icon is a rounded square on the system icon grid, so
  macOS 26 no longer puts it on a grey plate.
- Settings → Help describes the menu bar icon and the Dock badge on macOS.

## [0.2.9] - 2026-11-20

### Added

- Settings → Help, "Indicators and notifications": every kind of signal
  (mention, DM, @all/@here, highlight word, thread reply, reminder, call,
  room settings, pause, Busy, …) has a short code and live samples of how the
  sidebar, collapsed sections, workspace icon, window title, tray, toast,
  sound and feed show it, computed from your current settings. Also opened
  from the status menu and from Settings → Notifications.
- Rocket.Chat's own notification sounds are bundled and replace the system
  message sound: the room's sound wins, otherwise your account's New message
  sound (new omnichannel chats use the New room sound), at your account's
  volumes; picking a sound in Account → Preferences plays it. When the
  system shows the notification, it plays the sound itself so Do Not Disturb
  applies: GNOME gets the sound file, the macOS app a copy in
  `~/Library/Sounds` (files named `rustket-*`, old ones removed again), and
  Windows plays its own notification sound with the toast. When Rustket plays
  a sound itself, on Linux it first checks KDE Plasma's and GNOME's Do Not
  Disturb.
- Highlighted words (Account → Preferences) mark the message row and the word
  in rooms and threads, matched like Rocket.Chat does.
- The room's Threads button shows a dot when the room has unread threads (red
  or orange for mentions), and the Threads panel marks them.
- Mentions in rooms larger than the server's `Notifications_Max_Room_Members`
  now notify: the server sends no notification there, so Rustket shows it
  itself from the room's last message.

### Changed

- One unread ranking everywhere: mentions and unread direct messages (red) >
  @all/@here (orange) > new messages (muted blue) > thread replies only
  (slate) > muted rooms (grey). A room that only gets an unread dot for plain
  messages shows a blue dot, and room names are bold where Rocket.Chat makes
  them bold.
- Room notification settings apply in every view: with "Receive
  notifications" off the room is grey (direct mentions stay red; Activity
  lists only its direct mentions), "Mute @all and @here mentions" removes
  the orange and the feed highlight, and with "Show mention badges" off
  there is no red or orange (Rocket.Chat web keeps red there).
- The workspace icon and window title (`Rustket (N)` / `Rustket •`) count
  mentions (direct messages included) only, and the tray dot is red only for
  them; other unread shows as a dot (orange, blue or slate on the workspace
  icon; orange or a quiet dot in the tray). The tray tooltip starts with the
  mentions: "Mentions: N · unread rooms: M".
- The tooltip of a collapsed section counts the unread rows you see, thread
  rows included and muted rooms excluded.
- The account preference "Mute the conversation you are looking at"
  (Rocket.Chat's muteFocusedConversations) is honoured: turned off, messages
  of the conversation on screen notify too. A thread reply counts as on
  screen only when its thread is open (or the reply is also shown in the
  room), so other replies in the open room now notify; such a toast may come
  about half a second later.
- Reminders play your account's New message sound instead of the system alarm
  sound. They follow "Play a sound", the account's "None" and volumes, and
  Busy: the reminder still shows, silently.
- "Play a sound" (Settings → Notifications) works without desktop
  notifications. **Upgrade note:** if you had desktop notifications off and
  "Play a sound" on (the default; it was greyed out), message sounds now play;
  switch "Play a sound" off to keep the old behaviour (this also silences
  reminder sounds).

## [0.2.8] - 2026-11-17

### Added

- Scheduled messages: the clock button next to Send (or Ctrl+Shift+Enter)
  sends the message at a time you pick. Scheduled messages are kept on this
  device and sent while Rustket runs; ones that could not be sent on time
  (Rustket closed, offline, or refused by the server) are listed at the next
  start to send now, reschedule or delete. Not available in encrypted rooms
  or for slash commands.
- Drafts & scheduled (Ctrl+Shift+D, a pinned row in the sidebar): unsent
  composer text of every room and your scheduled messages in one place, to
  open, edit, send now, reschedule or delete.
- Pause notifications for 30 minutes, 1 or 2 hours, until tomorrow or a
  custom time, from the status menu or the tray. Unread counters still
  update. By default your status is set to Busy while paused (so the server
  sends no phone pushes either) and the previous status comes back
  afterwards, unless you changed it meanwhile.
- Working hours (Settings → Notifications): notifications pause outside the
  hours set per weekday; a range may end on the next day.
- A custom status can clear itself after 30 minutes, 1 or 4 hours, today or
  this week.
- Search across rooms (Ctrl+Shift+F): words plus filters for author, room,
  date range, links, starred, pinned and mentions, picked in the filter bar
  or typed (`from:`, `mention:`, `in:`, `has:link`, `is:pinned`,
  `after:`/`before:`, …). Uses the server-wide search when the server
  allows it, otherwise searches your rooms one after another within the
  server's rate limits; messages already on this device show up at once,
  including decrypted messages of encrypted rooms.
- Room bookmarks: links of the topic, announcement and description show as
  chips under the room header; people who can edit the room can add one
  (Settings → General can hide them).
- Polls: "Create poll" in the composer sends a question with up to ten
  numbered options and adds the option reactions, so people vote with one
  click in any Rocket.Chat app; Rustket shows such messages as a poll card
  with the counts. See `docs/polls.md`.

## [0.2.7] - 2026-11-16

### Added

- Slack-style keyboard shortcuts: Escape marks the open room as read when
  there is nothing left to close (can be turned off in Settings → General),
  Shift+Escape marks every room of the server as read after a confirmation,
  Ctrl+Shift+\ reacts to the last message, Ctrl+, opens the preferences, and
  the message field gets Ctrl+Shift+X / C / U / 9 and Ctrl+Alt+Shift+C for
  strikethrough, inline code, link, quote and code block (Cmd on macOS).
- A keyboard shortcuts overview: Ctrl+/ (Cmd+/ on macOS), the user menu or
  Settings → General. The formatting buttons show their shortcut.
- Marking many rooms read goes through one paced queue over the realtime
  connection (much faster than the per-request web route on servers with the
  default rate limits), falling back to the web API when needed.
- Long messages and code blocks longer than 15 lines are folded with
  "Show more"; Copy still copies the whole block.
- Who reacted: a button after the reactions and a "Who reacted" menu entry
  open a list of everyone per emoji; a click opens the person's profile.
- Sending `@all` or `@here` to a room with 5 or more other members (also as
  an upload's message) asks for a confirmation first, with the number of
  people it notifies (can be turned off in Settings → General).
- 1:1 direct messages show the other person's local time above the message
  field when it differs from yours ("It's 03:12 for Bob").
- Forward a message, or select up to 20 messages and forward them or copy
  their links: pick a room or person, add an optional comment and send. The
  old "forward" entry of 0.1 meant copying a link.
- All unreads (Ctrl+Shift+A): every room with unread messages in one list,
  direct mentions and DMs first, then @all/@here, then the rest, with the
  unread messages of each room; reply, reply in thread, show in the room,
  mark a room read or skip it. "Mark all as read" there marks the listed
  rooms and leaves unread threads for Activity. Catch up goes through the
  rooms one at a time (Enter: read and next, →: skip, ←: back).
- Activity (Ctrl+Shift+M): unread mentions, @all/@here and thread mentions,
  then unread threads across rooms. Both views have pinned rows at the top of
  the sidebar (Settings → Sidebar can hide them); only mentions get a loud
  badge.
- Mention groups: define groups of people per account in Settings →
  Mentions (synced between your Rustket devices). Typing `@backend` offers
  the group; when sent it becomes `@backend (@alice @bob)`, so every member
  is notified on any client, encrypted rooms included. Editing a message does
  not expand a group twice, and a real username always wins over a group.
- Message reminders: "Remind me…" in a message's menu (in 20 minutes, 1 or
  3 hours, tomorrow, next week or a custom time). Reminders are synced
  between your Rustket devices and show a desktop notification while
  Rustket runs (Open, Snooze 1 hour, Done); ones missed while it was closed
  are summed up at the next start. Settings → Notifications has their
  switches and the morning hour of "Tomorrow" and "Next week".
- Later (Ctrl+Shift+S, a third pinned sidebar row with a count of overdue
  reminders): your starred messages from every room as a to-do list with In
  progress, Reminders, Done and Archived tabs, due dates and "Remove done
  items". Stars that existed before go to Archived. Status, due dates and
  reminders sync through your hidden service room as ids and times only,
  never message text.

### Changed

- Like the web client, Rustket now stores your UTC offset on the server
  after sign-in so others see your local time; Settings → Privacy & storage
  can turn this off.
- Message menus are grouped with separators (respond, share, organise,
  delete).

## [0.2.6] - 2026-11-15

### Security

Fixes from a full security review of the code base.

- A message with an extreme date could crash the client whenever its room
  was shown; such dates are now rejected.
- A message with a crafted type, or an external translation file with a
  malformed placeholder, could corrupt text in memory and crash the app.
- End-to-end encryption: a server could set a username pattern that made
  the client send the text of encrypted messages in clear as "mentions";
  mentions are now found by the client itself and only short `@name` /
  `#channel` tokens can leave. Encrypted file uploads no longer reveal a
  hash of the real file name.
- For administrators, private server settings (passwords, secrets) that
  changed during a session were written to the offline cache; they no
  longer are, and settings cached by earlier versions are dropped once.
- Images from messages are no longer fetched from your own machine or
  local network addresses, nor over plain http when the server uses https;
  a crafted image path can no longer make the client send authenticated
  requests to other server endpoints behind a normalising proxy.
- Windows: sign-in links forwarded to the running instance are now
  authenticated, so another local user cannot intercept them.
- Synced flags only use the flag room bound to your own account; a room
  another user creates in your name is ignored.
- Opening a browser sign-in link with someone else's SAML token now always
  asks to confirm the account, also when two-factor authentication is on.
- Signing out reliably forgets the session even when the system keyring was
  unavailable at some start.
- App buttons in modals, side panels and banners can only reach the app
  that showed them; blocks and admin translations from one server can no
  longer appear in another server's views.
- Linux updates: the downloaded package is verified again by the privileged
  installer step itself, so it cannot be swapped while the password prompt
  is open.
- The untrusted-certificate dialog shows certificate names on one line,
  without control characters, so they cannot imitate the fingerprint.
- Server-supplied text is escaped in logs.

## [0.2.5] - 2026-11-13

### Added

- External themes: TOML files in the `themes` folder of the config
  directory, picked in Settings → Appearance → Theme (with "Open themes
  folder" and "Reload"). A theme sets a few palette seeds (accent,
  background, text, danger, success, warning) and/or exact colour tokens
  for a light and/or dark variant, and optionally fonts and a corner-radius
  scale. Problems and low-contrast colour pairs are listed as warnings.
  `rustket --dump-theme` prints a complete template; see
  `docs/themes/README.md` and the example themes Forest and Graphite.
- Languages: Spanish, Thai and Simplified Chinese join English and Russian,
  and translations can be added or fixed with TOML files in the `locales`
  folder of the config directory (a file named after a bundled language
  overrides it string by string; missing strings show in English).
  Settings → Language lists every language with "Open languages folder"
  and "Reload", shows how complete an external translation is and what is
  wrong with its file. Plural rules per language (one-other, east-slavic,
  none). The system language now also matches Spanish, Thai, Chinese and
  external languages. `rustket --dump-locale [CODE]` prints a complete
  template for translators; see `docs/locales/README.md`. Thai and Chinese
  text needs Thai/CJK fonts installed (on Linux).

### Changed

- The light/dark/system control in the settings is now called "Mode".
- The language setting is a list instead of a segmented control; the
  config stores a locale code (`ui.language`, old values keep working).
- The admin screen shows server setting labels in the interface language
  (not only English or Russian).

### Fixed

- Medium and semibold text in scripts whose installed fonts only have
  Regular and Bold (for example Chinese and Thai Noto fonts) no longer
  falls back to unrelated fonts.

## [0.2.4] - 2026-11-13

### Added

- A collapsed sidebar section shows a dot in the color of its most important
  unread item (rooms and threads) and their number in a tooltip, so you no
  longer have to expand every section to find what is new.
- Screenshots of the light and dark themes in the README.

### Changed

- Quieter unread colors: plain unread counters (no mention) use a muted blue,
  rooms where only threads are unread a darker slate, and thread rows with new
  replies a grey dot. Mentions and @all/@here keep their red and orange.
- A room whose only unread items are threads gets the thread color, not the
  unread one (its counter includes the thread replies).

### Fixed

- Rooms whose unread status is hidden in their notification preferences no
  longer show a thread or mention badge.

## [0.2.3] - 2026-11-12

### Added

- Self-update for the packages published on GitHub (deb, rpm, AppImage,
  Windows installer and portable zip, macOS app): checks for new releases,
  verifies the download against the release checksums and installs it the way
  Rustket was installed. Builds without the `self-update` Cargo feature (the
  default) contain no updater.
- Cap on the sidebar Threads section (5, 10, 20, 50, 100 or unlimited,
  20 by default), in Settings and the Threads header menu. Background
  loading stops once the cap is filled.
- Threads whose parent message you starred are listed in Favorites, in every
  Threads mode; star and unstar them from thread rows and the thread panel.
- Colored flags on rooms and threads: one of six colors with your own names,
  each used color gets its own sidebar section. Set them from the new room
  context menu in the sidebar, the room header menu, thread rows or the thread
  panel. Flags sync between your devices through a hidden private group on
  the server.

## [0.2.2] - 2026-11-12

### Added

- Threads section in the sidebar with the modes off, unread, unread and kept,
  and all followed threads. Followed threads are remembered in the offline
  cache and loaded in the background at a pace that stays within the server's
  rate limits.
- "Keep in sidebar" for threads, available from the thread panel, the message
  menu and thread rows; kept threads are stored per server and account.
- User-defined sidebar groups that combine room types (teams, discussions,
  channels, private groups, direct messages); omnichannel stays on top.
- Custom order of sidebar sections, set in Settings, from a section header's
  menu, or by dragging section headers.
- Per-section sorting (newest, oldest, A-Z) and "unread first", with a global
  default. The open room or thread keeps its place until another one is opened.
- Sidebar card in Settings (English and Russian).

### Fixed

- A cleared server setting is no longer restored when the configuration is
  saved.

## [0.2.1] - 2026-11-10

### Added

- Thread replies that are also sent to the room now show a "Replied in a
  thread" line that opens the thread.
- Active sessions list the operating system of Rustket sessions; the security
  screen labels the current session "Rustket <version>" and other unnamed
  ones "Unknown app".

### Fixed

- OAuth and OpenID sign-in on Rocket.Chat 9.0, which removed the legacy flow:
  the browser no longer ends on the server's home page without returning to
  the app.
- SAML sign-in on servers with the Rocket.Chat 8.9.1 security hotfix, which
  stores the login under a server-generated token. Where the server does not
  hand SAML logins to apps, the pending view offers to continue with the
  browser session.

## [0.2.0] - 2026-11-09

### Fixed

- Room history on Rocket.Chat 9.0 servers (for example open.rocket.chat):
  rooms no longer stay empty. Older servers keep working as before.
- The "Open browser again" button no longer overflows on the browser sign-in
  screen in Russian.

## [0.1.0] - 2026-11-09

First public release.

### Added

- Native Rocket.Chat desktop client written in Rust with iced: no Electron and
  no embedded web view. Tested against Rocket.Chat 8.9.
- Multiple workspaces (servers) side by side, with unread badges, a custom
  title bar (or the system one) and pinned certificates for self-signed
  servers.
- Sign-in with password, LDAP, two-factor authentication (TOTP and e-mail
  codes) and personal access tokens; OAuth, OpenID Connect, SAML and CAS
  through the default browser, returning via `rocketchat://` links.
- Sidebar with sections (unread, favorites, teams, discussions, channels,
  private groups, direct messages, omnichannel), presence, unread and mention
  counters, filter and a quick switcher (Ctrl+K).
- Rich message rendering: markdown, mentions, emoji and custom emoji,
  attachments with image previews, link previews, quotes, reactions, read
  receipts, system messages and mouse-selectable message text.
- Composer with autocomplete for users, channels, emoji and slash commands,
  an emoji picker, uploads (file picker, drag and drop, pasted images), edits,
  quotes and drafts.
- Message actions: reply in thread, react, pin, star, forward, copy link,
  mark unread, report, delete and start a discussion.
- Threads, discussions, and room panels: room info, members, pinned, starred,
  mentions, files, search, notification preferences, invites, prune and
  export.
- Rooms, directory and account: create channels, groups, direct messages,
  discussions and teams; directory of users, channels and teams; status menu
  with custom statuses; profile and avatar; 2FA setup; active sessions.
- Teams management and video conferences (started and joined in the
  browser, with incoming call popups).
- Omnichannel agent UI: queue, taking and closing chats, transfers, visitor
  info, canned responses, availability and on-hold.
- Apps (UIKit): blocks in messages, modals, contextual bars, banners and app
  action buttons.
- End-to-end encryption compatible with Rocket.Chat 8.9: key setup and
  backup, room keys, encrypted messages and uploads, key reset.
- Native administration panel: workspace info, users, rooms, invites, custom
  emoji, sounds and statuses, integrations, OAuth apps, permissions and roles,
  a settings editor, apps, email inboxes, LDAP and moderation.
- Desktop integration: notifications honouring server preferences, sounds,
  tray icon with unread badge, single instance with link forwarding, start on
  login, idle detection and proxy settings.
- Offline cache for instant start and offline reading, with an outgoing queue
  that sends messages written offline once the connection is back.
- Keyboard navigation: focus rings, Tab order, F6 region jumps, Escape and
  Alt+Up/Down room switching.
- Hardware acceleration toggle with a CPU renderer fallback.
- English and Russian interface; light and dark themes.
- Packages for Linux (.deb, .rpm, AppImage), Windows (installer and portable
  zip, x64 and ARM64) and macOS (universal .dmg).

### Security

- Auth tokens and end-to-end encryption keys are kept in the desktop keyring,
  with a warned-about private file fallback when no keyring is available.

[Unreleased]: https://github.com/sokolcloud/rustket/compare/v0.7.0...HEAD
[0.7.0]: https://github.com/sokolcloud/rustket/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/sokolcloud/rustket/compare/v0.5.4...v0.6.0
[0.5.4]: https://github.com/sokolcloud/rustket/compare/v0.5.3...v0.5.4
[0.5.3]: https://github.com/sokolcloud/rustket/compare/v0.5.2...v0.5.3
[0.5.2]: https://github.com/sokolcloud/rustket/compare/v0.5.1...v0.5.2
[0.5.1]: https://github.com/sokolcloud/rustket/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/sokolcloud/rustket/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/sokolcloud/rustket/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/sokolcloud/rustket/compare/v0.3.2...v0.4.0
[0.3.2]: https://github.com/sokolcloud/rustket/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/sokolcloud/rustket/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/sokolcloud/rustket/compare/v0.2.11...v0.3.0
[0.2.11]: https://github.com/sokolcloud/rustket/compare/v0.2.10...v0.2.11
[0.2.10]: https://github.com/sokolcloud/rustket/compare/v0.2.9...v0.2.10
[0.2.9]: https://github.com/sokolcloud/rustket/compare/v0.2.8...v0.2.9
[0.2.8]: https://github.com/sokolcloud/rustket/compare/v0.2.7...v0.2.8
[0.2.7]: https://github.com/sokolcloud/rustket/compare/v0.2.6...v0.2.7
[0.2.6]: https://github.com/sokolcloud/rustket/compare/v0.2.5...v0.2.6
[0.2.5]: https://github.com/sokolcloud/rustket/compare/v0.2.4...v0.2.5
[0.2.4]: https://github.com/sokolcloud/rustket/compare/v0.2.3...v0.2.4
[0.2.3]: https://github.com/sokolcloud/rustket/compare/v0.2.2...v0.2.3
[0.2.2]: https://github.com/sokolcloud/rustket/compare/v0.2.1...v0.2.2
[0.2.1]: https://github.com/sokolcloud/rustket/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/sokolcloud/rustket/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/sokolcloud/rustket/releases/tag/v0.1.0
