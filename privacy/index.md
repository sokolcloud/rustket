---
title: Rustket privacy policy
permalink: /privacy/
---

# Rustket privacy policy

Last updated: 30 December 2026.

## Who we are

Rustket is a chat client for computers and for Android phones and tablets,
developed and distributed by
SOKOL CLOUD & PRODUCTION COMPANY LIMITED ("we", "us").

- Address: No. 340/6, Moo 12, Nong Prue Subdistrict, Bang Lamung District, Chon Buri 20150, Thailand
- Email: [contact@sokolcloud.com](mailto:contact@sokolcloud.com)

## The short version

- Your messages, files and account details go to the chat servers
  (workspaces) you add yourself. Rustket sends us none of them. The one
  exception is a demo workspace that we run for app store reviewers: what
  somebody writes there is on our server.
- On Android, when notifications are on, Google's Firebase delivers your
  servers' notifications to your device. Google then handles an ID of the
  installed app and the content of the notifications; see
  [Notifications on Android](#notifications-on-android).
- Rustket has no analytics, no advertising and no advertising ID, and it
  sends no crash reports.
- Rustket keeps some data on your device so that it can work.
  [Delete your account or your data](https://sokolcloud.github.io/rustket/delete-account/)
  says how to delete it.

## How Rustket works

Rustket is a client for team chat servers that run the Rocket.Chat server
software. Each server is operated by an organization or community (for
example your employer), not by us, except the demo workspace we run for
app store reviewers. When you add a server and sign in,
Rustket talks directly to that server, or on a computer through the proxy
that is set there or in Rustket: your messages, files, profile,
contacts there and presence go to it and come from it. What that server
does with your data is governed by its operator's own privacy policy and
terms. Ask your workspace's administrators about them.

Apart from that demo workspace, we have no access to the servers you use or
to your account on them.

## What leaves your Android device

Google Play calls data "collected" when an app sends it off the device, also
when it goes only to a server you chose. In that sense the Android app
collects the data in this table. The app uses it to do what you ask of it
and to run your account on the server, and for nothing else.

| Data | When it is sent | To whom |
|---|---|---|
| Your user name and account ID, your password and sign-in codes | when you sign in, when you confirm a change of your account, and (the account ID and a sign-in token) while you use the app | the server you sign in to |
| Your e-mail address and your name | when you sign in with the address, or change them in your profile | your server |
| Messages, and the text of a report | when you send or edit them | your server |
| Photos, videos, sound and other files | when you choose them and tap Send | your server |
| Your profile picture, status text and profile text | when you change them | your server |
| Words you search for | when you search for messages, people or rooms, or the app suggests them while you type a name | your server |
| What you do in rooms: reactions, joining and leaving, what you have read, whether you are online | while you use the app | your server |
| A Firebase installation ID and a device token, with technical data about the app and the device | while you are signed in and notifications are on | Google; the device token also goes to your servers |

In an end-to-end encrypted room, messages and files are encrypted on your
device before they are sent. There are two exceptions: the server has
encryption switched off, or this device lacks the room's key and the
server's settings let unencrypted messages through. Some servers also leave
files unencrypted; the app says so before you choose a file.
In a room that was encrypted before, the app asks you before the first
unencrypted message or file goes out.

A photo or video is sent as the file it is. It can contain what your camera
wrote into it, for example the place where it was taken. Rustket does not
remove that; some servers do.

## Data stored on your device

The data listed in this section leaves your device only to the server it
belongs to, or where you send it yourself.

### On a computer

- Settings: the servers you added, with your user name and account ID on
  each, your preferences, the hidden words you chose, the last five status
  texts you set and similar options, in Rustket's configuration folder.
- Sign-in tokens and end-to-end encryption keys: in the system's secure
  storage (the macOS keychain; on other systems the system keyring). Where
  no keyring is available, builds outside the Mac App Store (Linux, Windows
  and the downloadable macOS build) keep them in a file in Rustket's data
  folder in your user profile, unless you choose to keep them in memory only
  (Settings, Privacy & storage). The Mac App Store version keeps them in
  memory only in that case.
- A sign-out that your server did not confirm: when the server could not be
  reached, Rustket keeps that sign-in token in the same place for up to 30
  days, only to tell the server later that it must end the sign-in. After that
  it deletes the token and tells you. With tokens in memory only it tells you
  at once instead. What a locked keyring does not let Rustket delete is deleted
  once it is unlocked.
- The password of a proxy, if you enter one: in the same place as the
  sign-in tokens. It is sent only to that proxy. The proxy's address and
  your user name there are kept in the settings.
- Caches: images, avatars and recent messages, so the app opens quickly
  and works briefly offline. Encrypted messages are saved only in the
  encrypted form. Unencrypted messages in an encrypted room, for example
  from before it was encrypted, are saved as they are. You can clear the
  caches in Settings, Privacy & storage.
- On Windows, the pictures of senders shown in notifications: in the
  system's folder for temporary files, for about three days.
- Unsent messages, scheduled messages and drafts: kept until they are sent
  or you delete them, also when you clear the caches. Those of end-to-end
  encrypted rooms are not written to the disk. Signing out deletes them.
- Files you open in another app, decrypted ones of encrypted rooms too: a
  copy in the cache folder, which Rustket removes after 24 hours, when it
  runs.
- Which rooms were encrypted: a list of room IDs, and in which of them you
  agreed to write unencrypted, under the ID of your account, without names
  or text, so that Rustket can ask before anything unencrypted goes into
  such a room. It is kept when you sign out and deleted when you remove the
  server.
- A crash file: when Rustket crashes, it writes the time, its version, the
  system and the place in its code, sometimes with a fixed error text from
  that code, to the file crash.log in its log folder.
  A diagnostic log is kept there only if you turn it on (Settings, Privacy &
  storage). Neither is meant to hold passwords, tokens or message text, and
  Rustket sends them to nobody.

If you uninstall Rustket, delete its folders to remove what is left there.
Removing a server in Rustket deletes its sign-in token and its saved
messages; the token of a sign-out that the server did not confirm is kept as
described above.

### On Android

- Settings: the servers you added, the user name you sign in with on each,
  your preferences and the last five status texts you set, in a file in the
  app's private storage.
- Sign-in tokens and your end-to-end encryption key: in the app's private
  storage, encrypted with a key that the Android Keystore creates and keeps
  on the device (in the device's secure hardware where it has one). They are
  not kept in a plain file. An encryption passphrase that the app generated
  for you is kept the same way until you confirm that you saved it.
- Saved data for offline use: so that the app can show your rooms without
  a network, each signed-in account keeps a copy of what its server sent:
  your account, the server's settings, your rooms with their names,
  members' names and latest message, custom emoji, and the newest 100
  messages of the rooms and threads you opened (at most about 50 MB of
  messages per account; the least recently used go first). It is in the
  app's private storage, which other apps cannot read. Rustket does not
  encrypt it further, so it is protected by that storage and by your
  device's own encryption. Encrypted messages are saved only in the
  encrypted form the server sent. Unencrypted messages in an encrypted
  room, for example from before it was encrypted, are saved as they are.
- Unsent messages and drafts: a message that was not sent, and a text you
  began to write, stay in the app's private storage until they are sent or
  you delete them. A message you wrote without a connection, or whose sending
  was cut short, waits: the app sends it by itself once it is open and
  connected again, also after it was closed in between. The message says that
  it waits, and you can delete it until then. One that your server refused, or
  that failed again and again, is sent only when you tap Retry. When Android
  ended the app while a file was being sent, the app notes the room and the
  file's name until it has told you. For end-to-end encrypted rooms, and rooms
  that this app has seen encrypted before, neither messages, drafts nor file
  names are written down: a message that waits there is lost when the app is
  closed.
- When Android closes the app in the background, the system keeps, in its
  own memory, what you were typing on the screen you left (the draft of the
  room or thread, also of an encrypted one, a message you were editing and
  the messages you quoted, search texts and form fields, but not a password
  or code) so that it is there when you return.
- Which rooms were encrypted: a list of room IDs, and in which of them you
  agreed to write unencrypted, under the ID of your account, without names
  or text, so that the app can ask before anything unencrypted goes into
  such a room. It is kept when you sign out and deleted when you remove the
  server.
- Avatars, custom emoji and the pictures shown in your rooms are kept in
  memory only (the saved messages keep only the small preview a server
  attaches to a picture).
- End-to-end encryption: the keys of the rooms are kept in memory only. As
  the Rocket.Chat protocol works, your own key also goes to your server,
  encrypted with your encryption passphrase, so that your other devices can
  use it.
- Files you receive: a file or picture you open full screen, play, save or
  share is downloaded into the app's cache (a file of an end-to-end
  encrypted room is kept there decrypted). While you look at a picture full
  screen, the one next to it is downloaded too, unless your network counts the
  data you use. A downloaded file that has not
  been used for 24 hours is deleted when the app next starts. When you open
  or share a file, the app you choose gets that file from Rustket and can
  keep a copy. A file you save goes to the place you pick in Android's file
  picker, which may be a cloud storage service, and stays there; Rustket
  does not delete it.
- Files you send: a photo or file that you choose, or share to Rustket from
  another app, is copied into the app's cache first, as it is, also for an
  end-to-end encrypted room. The copy is deleted once the
  file is sent or you cancel or discard it. On Android 14 and later a file
  goes on being sent after you leave the app, and the copy stays until that
  ends. A copy left behind is deleted when an account is signed out or its
  server is removed, or at a start of the app once it is older than a day.
- The app excludes its data from Android backups and from transfers to a
  new device.

Signing out deletes that account's sign-in token, encryption key, saved
data, unsent messages and downloaded files from the device, and so does a
sign-out that the server makes. (A sign-out that the server makes keeps an
encryption passphrase the app generated and you have not yet confirmed, so
that you can still save it; your own sign-out deletes it.) Removing a server
signs you out of it and deletes it from the list. If a deletion cannot
finish at once, the app goes on with it when it starts again. The app has no
separate switch to clear the saved data; clearing the app's storage in
Android's settings, or uninstalling the app, deletes what it stored, except
files you saved elsewhere yourself. Deleting your account from the Android
app also deletes from the device what a sign-out deletes.

After a sign-out these stay on the device: the server in the list, with your
user name there, the list of rooms that were encrypted, and the last five
status texts you set. Removing the server deletes all but the status texts;
clearing the app's storage deletes those too.

## How your data is protected

- The Android app connects to your servers only over HTTPS, unless the
  server runs on the device itself, and Firebase's library sends its
  installation requests to Google over HTTPS.
- On Android, sign-in tokens and your end-to-end encryption key are
  encrypted with a key that the Android Keystore keeps on the device.
- The other data the Android app keeps is in its private storage, which
  other apps cannot read, and is excluded from Android backups and device
  transfers.
- In end-to-end encrypted rooms, encryption and decryption happen on your
  device, and encrypted messages stay encrypted when they are saved.

## Permissions on Android

The Android app asks for one permission: to show notifications, on Android
13 and later. It asks once, the first time it finds you signed in, and
again when you turn notifications on in the app's settings. If you
decline, the app works without notifications.

It also uses permissions that Android grants without asking: network
access (the Internet, and the network state so it can reconnect when the
network changes); on Android 14 and later, going on with files you are
sending after you leave the app; and the two that Firebase's messaging
library adds to receive notifications (receiving messages from Firebase
Cloud Messaging, and keeping the device awake briefly while one is handled).

While files go on being sent, a notification shows how many there are and
how far they are, with a Cancel button. It names no file, room or person.

The app does not ask for access to your contacts, location, camera,
microphone, photos or files. When you send a photo, video or file, or choose
a new profile picture, Android's own photo picker or file picker gives
Rustket only the items you choose. When you take a photo to send, Rustket
opens your camera app, which takes the photo and hands Rustket that one
picture. When you share a text or files to Rustket from another app, that app
hands over only what you shared, and nothing is sent before you choose a room
and tap Send. When you select a text in Rustket and tap another app's entry in
the menu that appears, for example a translator, that app gets the selected
text.

## Notifications on Android

Notifications of new messages reach the Android app through Google's
Firebase Cloud Messaging, in a Firebase project that we own for the app.
Google processes this data on our behalf.

- When the app contacts Firebase: only in a build with our Firebase
  project, and only for notifications. It does so while you are signed in
  to at least one server, notifications are on in the app's settings (they
  are on by default) and Android allows the app to show them. Firebase then
  creates a device token and an installation ID for this copy of the app.
  With these requests Google receives technical data: the version of the app
  and of Android, the name, brand, model and kind of your device, which app
  installed Rustket, and which versions of Firebase's components it uses.
  What Google does with this data is described in
  [Google's privacy information for Firebase](https://firebase.google.com/support/privacy).
- When it is deleted: when you sign out of your last account, remove it, or
  turn notifications off in the app, or when the
  [age check](#children-and-the-age-check-on-android) closes the app, the
  app asks Google to delete the token and the installation ID. When you remove
  a server, or a server did not confirm a sign-out, while you stay signed in to
  another one, the app asks Google to delete the token and registers a new one
  with the servers that are left, so that the old server can no longer reach
  this device. Without a
  connection it does so the next time you open it, and it tries again until
  it succeeds. If you block notifications in Android's settings, it does the
  same the next time you open it. After you uninstall the app or clear its
  data it can no longer ask: sign out or turn notifications off first.
- Where the token goes: Rustket registers the device token with each server
  you are signed in to that has notifications enabled and can deliver them
  to Rustket. A server that says it uses Rocket.Chat's own push gateway
  cannot: the app does not register the token there, it only asks that
  server to forget it. Your servers pass the token with each notification to
  their push gateway, which passes it to Firebase.
- How a notification travels: your server sends it to the push gateway set
  in its settings. If that is a gateway for Rustket, which your server's
  operator runs (we run one only for our demo workspace for app store
  reviewers), the gateway passes it to Firebase Cloud Messaging and
  Firebase delivers it to your device, where Rustket shows it. If your
  server still uses Rocket.Chat's own gateway, the app's settings say that
  the server sends notifications only to Rocket.Chat's official apps.
- What a notification carries, and what Google can therefore read while it
  delivers it: the message's text, the sender's names, the room's name, the
  IDs of the message, the room and the sender, and your server's address; it
  can also carry your user ID on that server. A server or gateway can be set
  to send message IDs only, and a notification too large for Firebase is
  sent in that short form too: then it carries no text, no names and no room
  name, and the app shows a general notice. For an end-to-end encrypted
  room, the server sends a placeholder instead of the message's text; names
  are sent as usual.
- If Rustket's gateway cannot find out whether a device token belongs to
  Rustket (for example when Google does not answer in time), it passes the
  notification to the gateway it forwards other apps' notifications to,
  which is Rocket.Chat's own gateway unless its operator set another.
- Turning notifications off in the app's settings also asks your servers to
  forget the device token, and while they are off the app shows none that
  still arrive.
- When you sign out and your server confirms it, the server forgets the
  device token of that sign-in. If your server cannot be reached then, it
  may go on sending that sign-in's notifications until it ends the sign-in
  itself. The app shows no notification for an account you signed out of.
- Android shows these notifications on your lock screen with their text
  unless you chose to hide sensitive content there, and keeps them in its
  notification history if you turned it on; apps you allowed to read
  notifications (for example for a watch) get them too, and can also press
  their buttons.
- When you answer a message or mark it as read from its notification, the app
  contacts that message's server at once, without being opened. The phone has
  to be unlocked for an answer. If the server cannot be reached, the answer
  waits in its room like any message written without a connection.
- Rustket does not send us the notifications or the device tokens, and it
  uses Firebase for nothing but notifications.

Builds of Rustket made without our Firebase project, for example ones you
build yourself from the source code, do not contact Firebase and cannot
receive notifications.

## Connections Rustket makes

- To the servers you add, and to services those servers point to (for
  example file storage or a single sign-on provider of your organization).
  While the Android app is open and connected,
  your servers see your IP address and show you as online (or with the
  status you chose), and when
  a room is on screen the app tells its server what you have read. When
  it goes to the background while your status is online, the Android app
  tells your servers that you are away. It does not tell anyone that you
  are typing; Rustket on a computer does. Your servers also see the app's
  version and the kind of system it runs on.
- On a computer, through a proxy, when one is set there or in Rustket. Its
  operator, for example your employer, sees your IP address and which
  servers and websites Rustket connects to. It can read what is sent only
  if the server is used without encryption (an `http://` address), or if
  your computer trusts a certificate of the operator that opens encrypted
  connections.
- To your web browser, when you open a link, sign in with an external
  provider, or start or join a video call. A call can also open in the
  calling service's own app. The website or app you open then has its own
  privacy policy, and it, not Rustket, uses your camera and microphone.
- On a computer, to the websites that images and link previews in messages
  come from, when Rustket shows them; those sites see your IP address.
  Before that, Rustket looks up the site's network address, on your computer
  also when you use a proxy, and does not load a picture whose address lies
  in your own network unless your workspace is there too.
- The Android app makes no such connection: the pictures it loads are
  avatars, custom emoji and images in messages, from your servers or the
  file storage they point to, and its link previews show only the text your
  server provides.
- When the Android app connects to a server, Android can ask the authority
  that issued the server's certificate whether the certificate was
  withdrawn. That authority then sees your IP address, and can see which
  certificate is checked.
- On Android, to Google's Firebase, as described under
  [Notifications on Android](#notifications-on-android). Separately, the
  emoji support built into the Android app asks the device's emoji font
  provider (Google Play services, where they are installed) for the current
  emoji font. That request goes to a service on the device and carries none
  of your data.
- The Android app installed from Google Play asks Google Play whether an age
  check applies to you, as described under
  [Children and the age check on Android](#children-and-the-age-check-on-android).
- Builds downloaded outside the Mac App Store can check GitHub for new
  versions when automatic update checks are on; GitHub sees only your IP
  address, the app version and the operating system. The Mac App Store
  version makes no such request; updates come from the App Store. The
  Android app makes no such request either.

## Children and the age check on Android

Rustket is a tool for workplaces and communities and is not directed at
children. On Google Play it is offered for people aged 18 and over. We run
no public chat service. If you think that a workspace
holds a child's data, contact its operator.

In some places, for example some states of the USA, the law asks apps to
take the age range that the app store knows. The Android app installed from
Google Play therefore asks Google Play whether such a law applies to you:
when it starts, and again when you return to it later, for example after a
day. Only if such a law applies, the app also asks for your age range. If
Google Play says that you are under 18, or that your age still has to be
confirmed there, the app stays closed. The app keeps the answer in memory
only while it runs, uses it for nothing else, and sends it to nobody, us
included. How Google Play knows your age is described by Google. Rustket
from other sources, for example GitHub, does not ask.

While the app is closed for this reason you stay signed in, and your data
stays on the device. The app then asks Google to delete the device token and
the installation ID, and shows no notifications. To delete the data, clear
the app's storage in Android's settings or uninstall the app.

## Your rights

Google's Firebase holds, in our Firebase project, the installation ID and
the device token of an Android device that has notifications on. When you
sign out of your last account or turn notifications off, the app asks
Google to delete both; according to
[Google's privacy information for Firebase](https://firebase.google.com/support/privacy),
Google then removes the installation ID from its systems within 180 days.
Uninstalling the app or clearing its storage removes both only from the
device, so sign out first. Apart from that, from the accounts on our demo
workspace for app store reviewers, and from e-mails you write to us, we hold
no personal data about you.

We delete e-mails you write to us at most one year after the last one, and
an account on the demo workspace when its holder asks us to.

You can ask us for a copy of the data we hold about you, and to correct or
delete it or to limit or stop its use. You can also complain to your data
protection authority; in Thailand this is the Personal Data Protection
Committee.

For data held by a chat server, contact that server's operator. If the
server allows it, you can delete your account there from Rustket: on a
computer, My account, Security, Delete my account; on Android, My account
(your picture above the room list), Edit profile, Delete my account. How to
ask for it without the app stands on
[Delete your account or your data](https://sokolcloud.github.io/rustket/delete-account/).

## Changes

If this policy changes, we will publish the new version on this page with a
new date. A change that affects how your data is handled will also be
announced in the app's release notes.

## Contact

Questions about this policy: [contact@sokolcloud.com](mailto:contact@sokolcloud.com), or the address above.
