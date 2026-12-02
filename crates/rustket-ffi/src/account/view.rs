//! The room list of an account (design 3.7): computed with
//! `rustket_core::room_list::compute` only while an observer is set, and only
//! when a revision it depends on, the settings or the filter changed. The
//! settings are the desktop's `UiPrefs` fields, shared by every account.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use rustket_core::Dirty;
use rustket_core::config::UiPrefs;
use rustket_core::room_list;

use super::actor::Actor;
use super::rooms;
use crate::dto::room_list::{self as dto, RoomListPrefs, RoomListSnapshot};
use crate::{AppShared, Rustket};

pub(crate) enum ViewCmd {
    /// An observer was set or removed.
    ObserverChanged,
    /// `Rustket.set_room_list_prefs` changed the settings.
    PrefsChanged,
    Filter(String),
}

/// What the last room list was computed from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    /// `ROOMS`, `SETTINGS`, `PRESENCE`, `DRAFTS`, `ME`, each on its own:
    /// `Workspace::revision` of a combined mask is the maximum, which can miss
    /// a change.
    revisions: [u64; 5],
    prefs_rev: u64,
    filter: String,
    epoch: u64,
    signed_in: bool,
    loaded: bool,
    kept_unread: Option<String>,
}

pub(super) struct ViewState {
    filter: String,
    /// The workspace epoch whose first load was applied
    /// (`RoomListSnapshot.loaded`).
    loaded: Option<u64>,
    key: Option<Key>,
    /// The settings read for `prefs_rev`.
    prefs: Option<(u64, UiPrefs)>,
}

impl ViewState {
    /// With the filter an earlier actor of the account had (a restart).
    pub(super) fn new(filter: String) -> Self {
        Self {
            filter,
            loaded: None,
            key: None,
            prefs: None,
        }
    }
}

pub(super) fn handle(actor: &mut Actor, cmd: ViewCmd) {
    match cmd {
        // `publish` checks the observer after this batch.
        ViewCmd::ObserverChanged => {}
        ViewCmd::PrefsChanged => rooms::prefs_changed(actor),
        ViewCmd::Filter(filter) => {
            actor.shared.set_filter(&filter);
            actor.view.filter = filter;
        }
    }
}

/// The account's first load of this sign-in (this workspace) was applied:
/// from now on its room lists say `loaded`.
pub(super) fn first_load_applied(actor: &mut Actor) {
    actor.view.loaded = Some(actor.epoch);
}

/// Recomputes and publishes the room list when an observer is set and
/// something it depends on changed.
pub(super) fn publish(actor: &mut Actor) {
    if !actor.shared.observer.is_set() {
        return;
    }
    let Some(prefs_rev) = actor.with_app(|app| app.prefs_rev.load(Ordering::Acquire)) else {
        return;
    };
    let ws = &actor.ws;
    let key = Key {
        revisions: [
            Dirty::ROOMS,
            Dirty::SETTINGS,
            Dirty::PRESENCE,
            Dirty::DRAFTS,
            Dirty::ME,
        ]
        .map(|area| ws.revision(area)),
        prefs_rev,
        filter: actor.view.filter.clone(),
        epoch: actor.epoch,
        signed_in: actor.is_signed_in(),
        loaded: actor.is_signed_in() && actor.view.loaded == Some(actor.epoch),
        kept_unread: rooms::kept_unread(actor),
    };
    if actor.view.key.as_ref() == Some(&key) {
        return;
    }
    if actor
        .view
        .prefs
        .as_ref()
        .is_none_or(|(rev, _)| *rev != prefs_rev)
    {
        let ui = actor
            .with_app(|app| app.config.read(|c| c.ui.clone()).ok())
            .flatten()
            .unwrap_or_default();
        actor.view.prefs = Some((prefs_rev, ui));
    }
    let ui = actor
        .view
        .prefs
        .as_ref()
        .map(|(_, ui)| ui)
        .cloned()
        .unwrap_or_default();
    let sections = if key.signed_in {
        let opts = dto::options(&ui, &actor.ws, key.kept_unread.clone());
        let computed = room_list::compute(&actor.ws, &opts, &key.filter);
        dto::sections(&computed, &actor.url, ui.indicator_scheme)
    } else {
        Vec::new()
    };
    actor.shared.publish_room_list(RoomListSnapshot {
        revision: 0,
        filter: key.filter.clone(),
        loaded: key.loaded,
        sections,
    });
    actor.view.key = Some(key);
}

impl AppShared {
    fn room_list_prefs(&self) -> RoomListPrefs {
        self.config
            .read(|c| RoomListPrefs::from(&c.ui))
            .unwrap_or_else(|_| RoomListPrefs::from(&UiPrefs::default()))
    }

    fn set_room_list_prefs(self: &Arc<Self>, prefs: RoomListPrefs) {
        if let Err(e) = self.config.edit(|c| prefs.apply(&mut c.ui)) {
            tracing::debug!(error = %e, "room list settings not saved");
            return;
        }
        self.prefs_rev.fetch_add(1, Ordering::AcqRel);
        super::prefs_changed(self.account_handles());
    }
}

#[uniffi::export]
impl Rustket {
    /// The room-list settings (shared with every account); the defaults
    /// before `start`.
    pub fn room_list_prefs(&self) -> RoomListPrefs {
        self.shared.room_list_prefs()
    }

    /// Saves the room-list settings and recomputes every room list. Ignored
    /// before `start`.
    pub fn set_room_list_prefs(&self, prefs: RoomListPrefs) {
        self.shared.set_room_list_prefs(prefs);
    }
}
