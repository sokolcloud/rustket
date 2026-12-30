//! UI-agnostic client state for Rustket: configuration, secrets and the saved
//! accounts' tokens, the per-server [`Workspace`](workspace::Workspace) store
//! and its reducers, derived views (room list, timelines, typing labels),
//! permission checks, the E2E send gate, emoji tables, notification
//! filtering, REST-based sync, the server probe before sign-in and the
//! browser-login helpers (service URLs, SAML/CAS polling), the
//! `rocketchat://` link acceptance rules, system message texts as i18n keys
//! and arguments, and the session handle, runner and realtime-event
//! dispatcher.
//!
//! Most of it is synchronous, pure state. The exceptions do I/O: the async
//! functions (in [`sync`], [`posted_file`], [`session::runner`], [`login`], [`e2e`],
//! [`cache::CacheHandle`], [`flags`] and [`service_sync`]) and the calls
//! documented as blocking, among them the secret store
//! ([`secrets::open_default`], the [`secrets::SecretStore`] methods,
//! [`accounts::read_tokens`], [`accounts::purge_secrets`]), the E2E file
//! helpers in [`e2e`], [`cache::CacheDb`] and the load and save of
//! [`config::AppConfig`]: call those from `spawn_blocking`.
//!
//! Realtime events are applied by [`session::apply_event`] through
//! fine-grained `Workspace::apply_*` methods that take `rocketchat` model
//! types.

pub mod accounts;
pub mod actions;
pub mod admin;
pub mod bookmarks;
pub mod cache;
pub mod cleartext;
pub mod clock;
pub mod compose;
pub mod config;
pub mod create_room;
pub mod deeplink;
pub mod e2e;
pub mod emoji;
pub mod files;
pub mod find;
pub mod flags;
mod held;
pub mod highlight;
pub mod inbox;
pub mod indicators;
pub mod installation;
pub mod later;
pub mod legal;
pub mod link_preview;
pub mod links;
pub mod login;
pub mod markdown;
pub mod mention_groups;
pub mod moderation;
pub mod notify;
pub mod omnichannel;
pub mod open;
pub mod own_state;
pub mod own_status;
pub mod permissions;
pub mod policy;
pub mod poll;
pub mod posted_file;
pub mod presence;
pub mod profile;
pub mod quiet;
pub mod reactions;
pub mod reads;
pub mod receipts;
pub mod reminders;
pub mod room_admin;
pub mod room_details;
pub mod room_list;
pub mod room_notify;
pub mod scheduled;
pub mod search;
pub mod secrets;
pub mod send_queue;
pub mod service_sync;
pub mod session;
pub mod settings;
pub mod shown_text;
pub mod sidebar_layout;
pub mod sync;
pub mod system_text;
pub mod teams;
pub mod thread_index;
pub mod timeline;
pub mod typing;
pub mod uikit;
pub mod unseen;
pub mod videoconf;
pub mod word_filter;
pub mod workspace;

pub use config::{AppConfig, ServerId};
pub use workspace::{Change, Dirty, Workspace};

#[cfg(test)]
pub(crate) mod test_util;
