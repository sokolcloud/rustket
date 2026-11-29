//! Records and enums that cross the UniFFI boundary, converted from the core's
//! types here so that `rustket-core` stays free of UniFFI.
//!
//! One file per area: `text` (localisable text and labels), `account` (servers,
//! login, account state), `room_list` (the room list). `timeline` and `rich`
//! are filled by the rooms slice. Errors as values (`ErrorInfo`, `ErrorKind`)
//! live in `crate::error`, next to `FfiError`, which they mirror.

pub mod account;
pub mod rich;
pub mod room_list;
pub mod text;
pub mod timeline;
