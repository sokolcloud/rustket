//! Records and enums that cross the UniFFI boundary, converted from the core's
//! types here so that `rustket-core` stays free of UniFFI.
//!
//! One file per area: `text` (localisable text and labels), `account` (servers,
//! login, account state), `calls` (video calls), `encryption` (end-to-end encrypted rooms and messages), `room_list` (the room list), `find` (finding people and rooms), `search` (searching a room's
//! messages), `details` (a room's details, members and files, a user's card), `discussions` (a room's discussions, a team's rooms), `own` (the own status), `people` (a member's actions, adding people, the invite link), `push` (push notifications), `suggest` (what the composer suggests while the user types), `timeline` (an open room), `thread_list` (a room's thread list), `upload` (sending a file) and `rich` (message text). Errors as values (`ErrorInfo`, `ErrorKind`)
//! live in `crate::error`, next to `FfiError`, which they mirror.

pub mod account;
pub mod actions;
pub mod app_settings;
pub mod attachment;
pub mod calls;
pub mod details;
pub mod discussions;
pub mod encryption;
pub mod find;
pub mod letter_avatar;
pub mod own;
pub mod people;
pub mod push;
pub mod rich;
pub mod room_list;
pub mod room_notify;
pub mod search;
pub mod settings;
pub mod suggest;
pub mod text;
pub mod thread_list;
pub mod timeline;
pub mod upload;

/// The bytes UniFFI writes for `v` when it crosses to the host: what the
/// weights of `rich` and `attachment` are checked against.
#[cfg(test)]
pub(crate) fn lowered<T: uniffi::Lower<crate::UniFfiTag>>(v: T) -> usize {
    let mut buf = Vec::new();
    T::write(v, &mut buf);
    buf.len()
}
