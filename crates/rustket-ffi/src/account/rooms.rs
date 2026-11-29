//! Open rooms (design 3.8, 3.9): opening, history, live messages, sending and
//! reading. Filled by slice S4; until then no room can be opened, and the
//! hooks the session and the actor call do nothing.

use rustket_core::workspace::Changes;

use super::actor::Actor;

/// Room commands (open, close, older pages, send, read): none yet.
pub(crate) enum RoomCmd {}

/// Results of spawned room work (watches, pages, sends, read marks): none yet.
pub(crate) enum RoomDone {}

/// The open rooms and their watches.
#[derive(Default)]
pub(super) struct RoomsState {}

pub(super) fn handle(_actor: &mut Actor, cmd: RoomCmd) {
    match cmd {}
}

pub(super) fn done(_actor: &mut Actor, done: RoomDone) {
    match done {}
}

/// The rids of the open rooms (a resync brings their timelines up to date).
pub(super) fn open_rids(_actor: &Actor) -> Vec<String> {
    Vec::new()
}

/// A session became ready, reconnected or finished a sync: open rooms check
/// their watch and first page.
pub(super) fn on_reconnect(_actor: &mut Actor) {}

/// The history of `rid` was replaced: an open room reloads its first page.
pub(super) fn room_reset(_actor: &mut Actor, _rid: &str) {}

/// After each batch: rooms that are gone close, visible rooms are marked read.
pub(super) fn after_changes(_actor: &mut Actor, _changes: &Changes) {}

/// The room kept in the Unread section after it was read (the most recently
/// opened visible room).
pub(super) fn kept_unread(_actor: &Actor) -> Option<String> {
    None
}
