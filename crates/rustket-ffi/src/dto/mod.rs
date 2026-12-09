//! Records and enums that cross the UniFFI boundary, converted from the core's
//! types here so that `rustket-core` stays free of UniFFI.
//!
//! One file per area: `text` (localisable text and labels), `account` (servers,
//! login, account state), `room_list` (the room list), `timeline` (an open
//! room), `thread_list` (a room's thread list) and `rich` (message text). Errors as values (`ErrorInfo`, `ErrorKind`)
//! live in `crate::error`, next to `FfiError`, which they mirror.

pub mod account;
pub mod actions;
pub mod attachment;
pub mod rich;
pub mod room_list;
pub mod text;
pub mod thread_list;
pub mod timeline;

/// The bytes UniFFI writes for `v` when it crosses to the host: what the
/// weights of `rich` and `attachment` are checked against.
#[cfg(test)]
pub(crate) fn lowered<T: uniffi::Lower<crate::UniFfiTag>>(v: T) -> usize {
    let mut buf = Vec::new();
    T::write(v, &mut buf);
    buf.len()
}
