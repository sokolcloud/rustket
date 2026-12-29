---
title: Delete your Rustket account or data
permalink: /delete-account/
---

# Delete your account or your data

This page is for users of **Rustket**, the chat app by
SOKOL CLOUD & PRODUCTION COMPANY LIMITED
(on Google Play: SOKOL CLOUD & PRODUCTION CO., LTD.).

## The short version

- Rustket has no accounts of its own. You sign in with an account of a
  chat server ("workspace") that your company or community runs.
- **With the app:** delete that account in Rustket, if the workspace allows
  it.
- **Without the app, or if the workspace does not allow it:** ask the
  workspace's administrators. If you cannot find them, write to
  [contact@sokolcloud.com](mailto:contact@sokolcloud.com?subject=Delete%20my%20account)
  and we help you find the right contact.
- **Accounts on our own demo workspace:** write to
  [contact@sokolcloud.com](mailto:contact@sokolcloud.com?subject=Delete%20my%20demo%20account)
  and we delete them.

## Delete your account in the app

On Android:

1. Tap your picture above the room list (My account).
2. Tap Edit profile.
3. Tap "Delete my account…" at the end of the page.
4. Confirm with your password, or with your user name if you sign in only
   through another service.

On a computer: My account, Security, Delete my account.

If you are the last owner of a room, Rustket first shows which rooms go to
another member and which are deleted.

If the app says "This workspace does not allow deleting your own account",
only the administrators can delete it.

## Ask without the app

Send the workspace's administrators a message like this:

> Please delete my account on our Rocket.Chat server and the data that
> belongs to it. Server address: … My user name: … Please tell me when it is
> done, and what is kept.

You find them where you got the account: usually your company's IT
department or the person who invited you. We cannot delete the account for
them: we have no access to workspaces that others run.

If you write to us instead, tell us the server's address and your user
name. Never send a password. We usually answer within 5 business days.

## What is deleted and what stays

| Data | Where | What happens |
|---|---|---|
| Your account, with its profile and sign-ins | your workspace's server | deleted with the account |
| Your messages and files | your workspace's server | depends on a setting of the workspace: they are deleted, or stay with your name, or stay without it. Direct conversations are removed in each case (Rocket.Chat 8.9) |
| Backups and logs of the server | the workspace's operator | the operator decides how long they are kept; ask the operator |
| Sign-in token, encryption key, saved messages, unsent messages, drafts and downloaded files | your device | deleted when you delete the account in the app, or sign out. On a computer, the token of a sign-out that your server did not confirm is kept for up to 30 days, only to tell the server |
| The server in the list with your user name, the list of rooms that were encrypted, the last five status texts you set | your device | stay after a sign-out. Removing the server deletes all but the status texts; clearing the app's storage deletes those too |
| Files you saved or shared | where you put them | stay; delete them yourself |
| Firebase installation ID and device token (Android, notifications) | Google, in our Firebase project | see below |
| Your e-mails to us | our mailbox | deleted at most one year after the last one, earlier if you ask |

## Delete only the data on your device

You can do this without deleting your account.

- On Android, sign out of the workspace, or remove its server. To delete
  everything the app stored, clear its storage in Android's settings or
  uninstall it. Sign out first, for the reason given below.
- On a computer, sign out or remove the server. After you uninstall
  Rustket, delete its folders.

## Data that Google holds for notifications

For notifications on Android, Google's Firebase holds a device token and
an installation ID of your copy of the app. They are not linked to your
name, e-mail address or server in our Firebase project.

- To delete them, turn notifications off in the app's settings, or sign out
  of your last account. The app then asks Google to delete both, and tries
  again until it succeeds.
- According to
  [Google's privacy information for Firebase](https://firebase.google.com/support/privacy),
  Google then removes the installation ID from its systems within 180 days.
- After you uninstall the app without signing out, the app can no longer
  ask. The ID then stays with Google, and we cannot tell whose it is: it
  comes to us without a name, an address or a server. So sign out first.

## For administrators of a workspace

- You delete an account in Rocket.Chat's administration, under Users.
- The setting "Allow Users to Delete Own Account" lets people do it
  themselves, in Rustket too.
- The setting "Message Erasure Type" decides what happens to the messages
  of a deleted account.
- An account that took part in federation with other servers can only be
  deactivated (Rocket.Chat 8.9).
- Deleting the account also ends its sign-ins, and with them the
  registration for notifications.
- We hold no copy of your workspace's accounts or messages.

## More

- [Privacy policy](https://sokolcloud.github.io/rustket/privacy/)
- [Support](https://sokolcloud.github.io/rustket/support/)

Rocket.Chat is a trademark of Rocket.Chat Technologies Corp. Rustket is an
independent client and is not affiliated with or endorsed by Rocket.Chat
Technologies Corp.
