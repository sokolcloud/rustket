---
title: Rustket privacy policy
permalink: /privacy/
---

# Rustket privacy policy

Last updated: 3 December 2026.

## Who we are

Rustket is a chat client for computers and for Android phones and tablets,
developed and distributed by
SOKOL CLOUD & PRODUCTION COMPANY LIMITED ("we", "us").

- Address: No. 340/6, Moo 12, Nong Prue Subdistrict, Bang Lamung District, Chon Buri 20150, Thailand
- Email: [contact@sokolcloud.com](mailto:contact@sokolcloud.com)

## The short version

- We do not run chat servers for Rustket users.
- We do not collect, receive or store any of your data.
- Rustket has no analytics, telemetry, advertising, advertising ID or crash
  reporting.
- Your data goes only to the chat servers (workspaces) you add yourself.

## How Rustket works

Rustket is a client for team chat servers that run the Rocket.Chat server
software. Each server is operated by an organization or community (for
example your employer), not by us. When you add a server and sign in,
Rustket talks directly to that server: your messages, files, profile,
contacts and presence go to it and come from it. What that server does with
your data is governed by its operator's own privacy policy and terms. Ask
your workspace's administrators about them.

We have no access to the servers you use, to your account on them, or to
anything you send or receive.

## Data stored on your device

Rustket keeps some data on your device so it can work. This data never
leaves your device except to the server it belongs to.

### On a computer

- Settings: the servers you added, your preferences, the hidden words you
  chose and similar options, in Rustket's configuration folder.
- Sign-in tokens and end-to-end encryption keys: in the system's secure
  storage (the macOS keychain; on other systems the system keyring). Where
  no keyring is available, builds outside the Mac App Store (Linux, Windows
  and the downloadable macOS build) keep them in a file in Rustket's data
  folder in your user profile, unless you choose to keep them in memory only
  (Settings, Privacy & storage). The Mac App Store version keeps them in
  memory only in that case.
- Caches: images, avatars and recent messages, so the app opens quickly
  and works briefly offline. You can clear them in Settings, Privacy &
  storage.

If you uninstall Rustket, delete its folders to remove it; removing a server
in Rustket deletes its sign-in token.

### On Android

- Settings: the servers you added, the user name you sign in with on each,
  and your preferences, in a file in the app's private storage.
- Sign-in tokens: in the app's private storage, encrypted with a key that
  the Android Keystore creates and keeps on the device (in the device's
  secure hardware where it has one). The key cannot be copied off the
  device. Tokens are never kept in a plain file.
- Messages, pictures and unsent drafts are kept in memory only; the Android
  app does not save them to storage. If Android closes the app in the
  background, the system keeps the unsent draft of the room on screen so it
  is there when you return.
- The Android app does not decrypt end-to-end encrypted messages and keeps
  no end-to-end encryption keys.
- The app excludes all of its data from Android backups and from transfers
  to a new device, so none of it goes to a cloud backup.

Uninstalling the app, or clearing its storage in Android's settings,
deletes everything it stored. Signing out deletes that account's sign-in
token from the device; removing a server signs you out of it and deletes
it from the list.

## Permissions on Android

The Android app asks for no permission that needs your consent. It uses
only network access: the Internet, and the network state so it can
reconnect when the network changes. It does not use the contacts,
location, camera, microphone, photos or files on your device.

## Connections Rustket makes

- To the servers you add, and to services those servers point to (for
  example file storage or a single sign-on provider of your organization).
  The Android app connects to servers only over HTTPS, unless the server
  runs on the device itself.
- To your web browser, when you open a link, sign in with an external
  provider, or join a video call (on a computer). The website you open then
  has its own privacy policy.
- On a computer, to the websites that images and link previews in messages
  come from, when Rustket shows them; those sites see your IP address. The
  Android app makes no such connection: the only pictures it loads are
  avatars, custom emoji and images in messages, from your servers or the
  file storage they point to.
- Builds downloaded outside the Mac App Store can check GitHub for new
  versions when automatic update checks are on; GitHub sees only your IP
  address, the app version and the operating system. The Mac App Store
  version makes no such request; updates come from the App Store. The
  Android app makes no such request either.

## Children

Rustket is a tool for workplaces and communities and is not directed at
children. We do not knowingly collect data from anyone, including children.

## Your rights

Because we do not hold any personal data about you, there is nothing for us
to show, correct or delete. For data held by a chat server, contact that
server's operator. If the server allows it, you can delete your account
there from Rustket on a computer: My account, Security, Delete my account.

## Changes

If this policy changes, we will publish the new version on this page with a
new date. A change that affects how your data is handled will also be
announced in the app's release notes.

## Contact

Questions about this policy: [contact@sokolcloud.com](mailto:contact@sokolcloud.com), or the address above.
