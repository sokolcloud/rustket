//! UI-agnostic client state for Rustket: configuration, secrets, the per-server
//! [`Workspace`](workspace::Workspace) store and its reducers, derived views
//! (room list, timelines, typing labels), permission checks, emoji tables,
//! notification filtering, REST-based sync, and the session handle, runner and
//! realtime-event dispatcher.
//!
//! Everything except [`sync`], [`session::runner`] and
//! [`secrets::open_default`] is synchronous, pure state. Realtime events are
//! applied by [`session::apply_event`] through fine-grained
//! `Workspace::apply_*` methods that take `rocketchat` model types.

pub mod admin;
pub mod bookmarks;
pub mod cache;
pub mod clock;
pub mod config;
pub mod e2e;
pub mod emoji;
pub mod flags;
pub mod highlight;
pub mod inbox;
pub mod indicators;
pub mod later;
pub mod mention_groups;
pub mod notify;
pub mod omnichannel;
pub mod permissions;
pub mod policy;
pub mod poll;
pub mod presence;
pub mod quiet;
pub mod reactions;
pub mod reads;
pub mod reminders;
pub mod room_list;
pub mod scheduled;
pub mod search;
pub mod secrets;
pub mod service_sync;
pub mod session;
pub mod settings;
pub mod sidebar_layout;
pub mod sync;
pub mod teams;
pub mod thread_index;
pub mod timeline;
pub mod typing;
pub mod uikit;
pub mod videoconf;
pub mod word_filter;
pub mod workspace;

pub use config::{AppConfig, ServerId};
pub use workspace::{Change, Dirty, Workspace};

#[cfg(test)]
pub(crate) mod test_util;
