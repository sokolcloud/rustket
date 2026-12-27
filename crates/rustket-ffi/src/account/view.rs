//! The room list of an account (design 3.7): computed with
//! `rustket_core::room_list::compute` only while an observer is set, and only
//! when a revision it depends on, the settings or the filter changed. When
//! only people's statuses moved, the partners' statuses in the list kept here
//! are read again instead, and when only `caught_up` did, that alone. The settings are the desktop's `UiPrefs` fields,
//! shared by every account.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use rustket_core::Dirty;
use rustket_core::config::UiPrefs;
use rustket_core::indicators::rc_workspace_signal;
use rustket_core::room_list;

use super::actor::Actor;
use super::{rooms, session};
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
    /// `ROOMS`, `SETTINGS`, `DRAFTS`, `ME`, `FLAGS`, each on its own:
    /// `Workspace::revision` of a combined mask is the maximum, which can miss
    /// a change.
    revisions: [u64; 5],
    /// `PRESENCE`, only with a filter: it also finds a partner by the name
    /// that comes with a status. Without one see [`ViewState::presence`].
    presence: Option<u64>,
    prefs_rev: u64,
    filter: String,
    epoch: u64,
    signed_in: bool,
    loaded: bool,
    kept_unread: Option<String>,
    unsent: std::collections::BTreeMap<String, dto::UnsentMark>,
}

pub(super) struct ViewState {
    filter: String,
    /// The workspace epoch whose first load was applied
    /// (`RoomListSnapshot.loaded`).
    loaded: Option<u64>,
    key: Option<Key>,
    /// The list last published, its `revision` 0.
    last: Option<RoomListSnapshot>,
    /// The rows of `last` that show a status.
    partners: Vec<dto::Partner>,
    /// The `PRESENCE` revision the statuses of `last` were read at.
    presence: u64,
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
            last: None,
            partners: Vec::new(),
            presence: 0,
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
/// something it depends on changed; a list equal to the last one is not
/// published again.
pub(super) fn publish(actor: &mut Actor) {
    if !actor.shared.observer.is_set() {
        return;
    }
    let Some(prefs_rev) = actor.with_app(|app| app.prefs_rev.load(Ordering::Acquire)) else {
        return;
    };
    let ws = &actor.ws;
    let presence = ws.revision(Dirty::PRESENCE);
    let key = Key {
        revisions: [
            Dirty::ROOMS,
            Dirty::SETTINGS,
            Dirty::DRAFTS,
            Dirty::ME,
            Dirty::FLAGS,
        ]
        .map(|area| ws.revision(area)),
        // Blank as the core reads it.
        presence: (!actor.view.filter.trim().is_empty()).then_some(presence),
        prefs_rev,
        filter: actor.view.filter.clone(),
        epoch: actor.epoch,
        signed_in: actor.is_signed_in(),
        loaded: actor.is_signed_in() && actor.view.loaded == Some(actor.epoch),
        kept_unread: rooms::kept_unread(actor),
        unsent: dto::unsent_marks(ws),
    };
    let caught_up = session::is_caught_up(actor);
    if actor.view.key.as_ref() == Some(&key) {
        let mut changed = false;
        if actor.view.presence != presence {
            actor.view.presence = presence;
            changed = read_statuses(actor);
        }
        if let Some(list) = actor.view.last.as_mut() {
            changed |= list.caught_up != caught_up;
            list.caught_up = caught_up;
            if changed {
                actor.shared.publish_room_list(list.clone());
            }
        }
        return;
    }
    let ui = ui_prefs(actor, prefs_rev);
    let (sections, partners) = if key.signed_in {
        let opts = dto::options(&ui, &actor.ws, key.kept_unread.clone());
        let mut computed = room_list::compute(&actor.ws, &opts, &key.filter);
        // The core's preview believes any marker of this process: an
        // encrypted last message this account has not decrypted stays the
        // placeholder. One lookup per row with an encrypted last message.
        for item in computed.iter_mut().flat_map(|s| s.items.iter_mut()) {
            let last = actor
                .ws
                .room(&item.rid)
                .and_then(|e| e.room.as_ref())
                .and_then(|r| r.last_message.as_deref());
            if let (Some(p), Some(m)) = (item.preview.as_mut(), last) {
                crate::dto::encryption::guard_preview(&actor.e2e.shown, m, p);
            }
        }
        (
            dto::sections(&computed, &actor.ws, &actor.url, ui.indicator_scheme),
            dto::partners(computed),
        )
    } else {
        (Vec::new(), Vec::new())
    };
    // `ROOMS` and `SETTINGS`, which it reads, are part of the key.
    let unread_total = if key.signed_in {
        rc_workspace_signal(&actor.ws).unread
    } else {
        0
    };
    let list = RoomListSnapshot {
        revision: 0,
        filter: key.filter.clone(),
        loaded: key.loaded,
        sections,
        unread_total,
        caught_up,
    };
    if actor.view.last.as_ref() != Some(&list) {
        actor.shared.publish_room_list(list.clone());
        actor.view.last = Some(list);
    }
    actor.view.partners = partners;
    actor.view.presence = presence;
    actor.view.key = Some(key);
}

/// Only statuses moved since the last list: reads its partners' statuses
/// again into it. Returns whether one of them changed.
fn read_statuses(actor: &mut Actor) -> bool {
    let view = &mut actor.view;
    let Some(list) = view.last.as_mut() else {
        return false;
    };
    let mut changed = false;
    for p in &view.partners {
        let Some(row) = list
            .sections
            .get_mut(p.section)
            .and_then(|s| s.rooms.get_mut(p.row))
        else {
            continue;
        };
        let status = Some(actor.ws.presence().status_by_username(&p.username).into());
        if row.dm_status != status {
            row.dm_status = status;
            changed = true;
        }
    }
    changed
}

/// The settings of `prefs_rev`, read from the config when they changed.
fn ui_prefs(actor: &mut Actor, prefs_rev: u64) -> UiPrefs {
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
    actor
        .view
        .prefs
        .as_ref()
        .map(|(_, ui)| ui)
        .cloned()
        .unwrap_or_default()
}

/// The core's room-list options as the room list uses them, without its
/// unread-first grouping (the quick switcher's: `Account.find`).
pub(super) fn find_options(actor: &mut Actor) -> room_list::RoomListOptions {
    let prefs_rev = actor
        .with_app(|app| app.prefs_rev.load(Ordering::Acquire))
        .unwrap_or_default();
    let ui = ui_prefs(actor, prefs_rev);
    let mut opts = dto::options(&ui, &actor.ws, None);
    opts.unread_on_top = false;
    opts
}

/// The first load of this sign-in was applied: the workspace holds the
/// rooms, settings and permissions.
pub(super) fn is_loaded(actor: &Actor) -> bool {
    actor.is_signed_in() && actor.view.loaded == Some(actor.epoch)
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::account::AccountObserver;
    use crate::account::actor::tests::{app, bare_actor};
    use crate::dto::account::{AccountNotice, AccountSnapshot};
    use crate::{FfiError, RoomListSnapshot};

    struct Ignore;

    impl AccountObserver for Ignore {
        fn on_state(&self, _: AccountSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_room_list(&self, _: RoomListSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_notice(&self, _: AccountNotice) -> Result<(), FfiError> {
            Ok(())
        }
    }

    /// A change the list does not show (a revision it is computed from moves,
    /// the rows do not) publishes nothing; one it shows does, also back to a
    /// list published before.
    #[test]
    fn an_equal_room_list_is_published_once() {
        let (_rk, app, _listener) = app();
        let sid = rustket_core::ServerId("s1".into());
        let (mut actor, _tx) = bare_actor(&app, sid, "http://127.0.0.1:1");
        actor.shared.observer.set(Some(Arc::new(Ignore)));
        let revision = |a: &Actor| a.shared.room_list.get().unwrap().revision;
        publish(&mut actor);
        let first = revision(&actor);
        let rooms = actor.ws.revision(Dirty::ROOMS);
        actor.ws.apply_initial(Default::default());
        assert!(actor.ws.revision(Dirty::ROOMS) > rooms);
        publish(&mut actor);
        assert_eq!(revision(&actor), first);
        for (n, filter) in ["dev", ""].into_iter().enumerate() {
            actor.view.filter = filter.into();
            publish(&mut actor);
            assert_eq!(revision(&actor), first + 1 + n as u64);
        }
    }

    use rocketchat::models::{Room, Subscription, User, UserStatus};
    use rustket_core::Change;
    use serde_json::{Value, json};

    fn revision(a: &Actor) -> u64 {
        a.shared.room_list.get().unwrap().revision
    }

    fn row(a: &Actor, rid: &str) -> Option<crate::RoomRow> {
        let list = a.shared.room_list.get().unwrap();
        list.sections
            .into_iter()
            .flat_map(|s| s.rooms)
            .find(|r| r.rid == rid)
    }

    fn status(a: &mut Actor, user: &str, status: UserStatus) {
        let uid = format!("u-{user}");
        a.ws.apply_user_status(&uid, Some(user), status, None);
    }

    fn put_sub(a: &mut Actor, rid: &str, t: &str, name: &str, more: Value) {
        let mut sub = json!({"_id": format!("s-{rid}"), "rid": rid, "t": t, "name": name,
                             "open": true, "u": {"_id": "me", "username": "me"}});
        for (k, v) in more.as_object().unwrap() {
            sub[k] = v.clone();
        }
        let sub = serde_json::from_value::<Subscription>(sub).unwrap();
        a.ws.apply_subscription(Change::Updated, sub);
    }

    fn put_room(a: &mut Actor, rid: &str, t: &str, name: &str) {
        let mut room = json!({"_id": rid, "t": t, "name": name});
        if t == "d" {
            room["usernames"] = json!(["me", name]);
        }
        let room = serde_json::from_value::<Room>(room).unwrap();
        a.ws.apply_room(Change::Updated, room);
        put_sub(a, rid, t, name, json!({}));
    }

    /// The user and their rooms: direct ones with ann, bob and cid, and two
    /// channels.
    fn fill(a: &mut Actor) {
        a.credentials = Some(rocketchat::Credentials::new("me", "token-1"));
        let me = json!({"_id": "me", "username": "me"});
        a.ws.apply_me(serde_json::from_value::<User>(me).unwrap());
        for u in ["ann", "bob", "cid"] {
            put_room(a, &format!("d-{u}"), "d", u);
        }
        put_room(a, "c-dev", "c", "dev");
        put_room(a, "c-ops", "c", "ops");
    }

    /// The published list is what a computation from nothing gives now.
    fn assert_fresh(a: &mut Actor, when: &str) {
        let before = a.shared.room_list.get().unwrap();
        let kept = a.view.last.take();
        a.view.key = None;
        publish(a);
        let mut now = a.shared.room_list.get().unwrap();
        now.revision = before.revision;
        assert_eq!(before, now, "{when}");
        assert_eq!(kept, a.view.last, "{when}");
    }

    #[test]
    fn only_a_partners_status_publishes_the_list() {
        let (_rk, app, _listener) = app();
        let sid = rustket_core::ServerId("s1".into());
        let (mut actor, _tx) = bare_actor(&app, sid, "http://127.0.0.1:1");
        let a = &mut actor;
        a.shared.observer.set(Some(Arc::new(Ignore)));
        fill(a);
        publish(a);
        let first = a.shared.room_list.get().unwrap();
        assert_eq!(
            first.sections.iter().map(|s| s.rooms.len()).sum::<usize>(),
            5
        );

        // An unchanged key: nothing was computed.
        let key = a.view.key.clone();
        for s in [UserStatus::Online, UserStatus::Away, UserStatus::Offline] {
            status(a, "stranger", s);
            publish(a);
        }
        assert_eq!(revision(a), first.revision, "a stranger's status");
        assert_eq!(a.view.key, key, "a stranger's status computed the list");

        status(a, "bob", UserStatus::Busy);
        publish(a);
        let mut expected = first.clone();
        expected.revision += 1;
        for r in expected.sections.iter_mut().flat_map(|s| &mut s.rooms) {
            if r.rid == "d-bob" {
                r.dm_status = Some(crate::PresenceStatus::Busy);
            }
        }
        assert_eq!(a.shared.room_list.get().unwrap(), expected);

        // There and back within one batch, and only a status text.
        status(a, "bob", UserStatus::Online);
        status(a, "bob", UserStatus::Busy);
        a.ws.apply_user_status("u-bob", Some("bob"), UserStatus::Busy, Some("lunch"));
        publish(a);
        assert_eq!(revision(a), expected.revision);
        assert_eq!(a.view.key, key, "a partner's status computed the list");
        assert_fresh(a, "after the statuses");
    }

    /// `caught_up` moves alone: the list is published with it, and nothing is
    /// computed. It is false from a loss to the end of the sync that follows,
    /// also between the connection and the sync's start, and while a sync
    /// runs or waits for its retry.
    #[test]
    fn caught_up_follows_the_catch_up() {
        use rustket_core::workspace::ConnectionState;
        let (_rk, app, _listener) = app();
        let sid = rustket_core::ServerId("s1".into());
        let (mut actor, _tx) = bare_actor(&app, sid, "http://127.0.0.1:1");
        let a = &mut actor;
        a.shared.observer.set(Some(Arc::new(Ignore)));
        fill(a);
        let caught_up = |a: &mut Actor| {
            publish(a);
            a.shared.room_list.get().unwrap().caught_up
        };
        a.ws.apply_connection(ConnectionState::Connected);
        assert!(!caught_up(a), "nothing was loaded");
        first_load_applied(a);
        assert!(caught_up(a));
        let (first, key) = (revision(a), a.view.key.clone());
        publish(a);
        assert_eq!(revision(a), first);

        // A sync that failed ended its catch-up: the retry alone says so.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let _in = rt.enter();
        session::set_retry_for_test(a);
        assert!(!caught_up(a), "a retry waits");
        session::clear_retry_for_test(a);
        assert!(caught_up(a));
        a.ws.apply_connection(ConnectionState::Disconnected);
        assert!(!caught_up(a), "offline, no catch-up started yet");
        let first = first + 3;
        rooms::start_catch_up(a);
        assert!(!caught_up(a), "offline");
        a.ws.apply_connection(ConnectionState::Connected);
        assert!(!caught_up(a), "online, before the sync");
        let started = rooms::sync_started(a);
        a.session.driver.syncing = true;
        assert!(!caught_up(a), "the sync runs");
        let before = rooms::before_sync(a, &[], &[], started);
        rooms::sync_filled(a, before);
        assert!(!caught_up(a), "its result is not in");
        assert_eq!(revision(a), first, "one list for the loss");
        a.session.driver.syncing = false;
        assert!(caught_up(a));
        assert_eq!(revision(a), first + 1, "and one for the end");
        assert_eq!(a.view.key, key, "computed for it");
        assert_fresh(a, "caught up");
        a.credentials = None;
        assert!(!caught_up(a), "signed out");
    }

    /// The filter finds a partner by the name that comes with a status; taken
    /// away, the list holds the statuses that moved meanwhile.
    #[test]
    fn a_status_counts_for_the_filter() {
        let (_rk, app, _listener) = app();
        let sid = rustket_core::ServerId("s1".into());
        let (mut actor, _tx) = bare_actor(&app, sid, "http://127.0.0.1:1");
        let a = &mut actor;
        a.shared.observer.set(Some(Arc::new(Ignore)));
        fill(a);
        a.view.filter = "marple".into();
        publish(a);
        assert!(row(a, "d-ann").is_none());
        let all = json!([{"_id": "u-ann", "username": "ann", "name": "Miss Marple",
                          "status": "away"}]);
        a.ws.apply_delta(rustket_core::sync::DeltaData {
            presence: serde_json::from_value(all).unwrap(),
            ..Default::default()
        });
        publish(a);
        assert!(row(a, "d-ann").is_some());
        assert!(row(a, "d-bob").is_none());
        status(a, "bob", UserStatus::Online);
        publish(a);
        for blank in ["", "  "] {
            a.view.filter = blank.into();
            status(a, "ann", UserStatus::Busy);
            publish(a);
            assert_eq!(a.shared.room_list.get().unwrap().filter, blank);
            let shown = |rid| row(a, rid).unwrap().dm_status;
            assert_eq!(shown("d-ann"), Some(crate::PresenceStatus::Busy));
            assert_eq!(shown("d-bob"), Some(crate::PresenceStatus::Online));
            let before = revision(a);
            status(a, "stranger", UserStatus::Online);
            status(a, "stranger", UserStatus::Away);
            publish(a);
            assert_eq!(revision(a), before, "a stranger with the filter {blank:?}");
        }
    }

    /// Statuses that move while no observer is set are in the list the next
    /// one gets; a restarted actor publishes its first list, equal or not;
    /// a replaced workspace leaves nothing of the old one.
    #[test]
    fn observers_restarts_and_workspaces_get_the_list() {
        let (_rk, app, _listener) = app();
        let sid = rustket_core::ServerId("s1".into());
        let (mut actor, _tx) = bare_actor(&app, sid, "http://127.0.0.1:1");
        let a = &mut actor;
        a.shared.observer.set(Some(Arc::new(Ignore)));
        fill(a);
        publish(a);
        let first = revision(a);
        a.shared.observer.set(None);
        status(a, "cid", UserStatus::Away);
        publish(a);
        assert_eq!(revision(a), first, "computed without an observer");
        a.shared.observer.set(Some(Arc::new(Ignore)));
        publish(a);
        assert_eq!(revision(a), first + 1);
        assert_eq!(
            row(a, "d-cid").unwrap().dm_status,
            Some(crate::PresenceStatus::Away)
        );

        a.view = ViewState::new(a.shared.filter());
        publish(a);
        assert_eq!(revision(a), first + 2, "the first list of a new actor");

        a.reset_workspace();
        publish(a);
        assert!(a.shared.room_list.get().unwrap().sections.is_empty());
        status(a, "cid", UserStatus::Busy);
        publish(a);
        assert!(a.shared.room_list.get().unwrap().sections.is_empty());
        fill(a);
        publish(a);
        assert_eq!(
            row(a, "d-cid").unwrap().dm_status,
            Some(crate::PresenceStatus::Busy)
        );
        assert_fresh(a, "the new workspace");
    }

    /// The held replies of a batch go out also when it publishes no list.
    #[test]
    fn a_call_answers_when_the_list_did_not_change() {
        let (_rk, app, _listener) = app();
        let sid = rustket_core::ServerId("s1".into());
        let (mut actor, _tx) = bare_actor(&app, sid, "http://127.0.0.1:1");
        let a = &mut actor;
        a.shared.observer.set(Some(Arc::new(Ignore)));
        fill(a);
        a.after_batch();
        let first = revision(a);
        let (tx, answered) = std::sync::mpsc::channel();
        for user in ["stranger", "nobody"] {
            status(a, user, UserStatus::Online);
            let tx = tx.clone();
            rooms::later(a, move || tx.send(()).unwrap());
            a.after_batch();
            assert!(answered.try_recv().is_ok());
        }
        let tx = tx.clone();
        rooms::later(a, move || tx.send(()).unwrap());
        a.after_batch();
        assert!(answered.try_recv().is_ok(), "a batch without a change");
        assert_eq!(revision(a), first);
    }

    /// Statuses among every other change of the list, several in a batch: the
    /// published list is always what a computation from nothing gives, and
    /// its revision grows only with a change.
    #[test]
    fn statuses_mixed_with_other_changes_leave_nothing_old() {
        let (_rk, app, _listener) = app();
        let sid = rustket_core::ServerId("s1".into());
        let (mut actor, _tx) = bare_actor(&app, sid, "http://127.0.0.1:1");
        let a = &mut actor;
        a.shared.observer.set(Some(Arc::new(Ignore)));
        fill(a);
        publish(a);
        let mut seed = 7u64;
        let mut next = |n: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695);
            (seed >> 33) % n
        };
        let users = ["ann", "bob", "cid", "eve", "stranger"];
        let statuses = [
            UserStatus::Online,
            UserStatus::Away,
            UserStatus::Busy,
            UserStatus::Offline,
        ];
        let (mut same, mut moved) = (0, 0);
        for step in 0..3000 {
            let before = a.shared.room_list.get().unwrap();
            let mut what = Vec::new();
            for _ in 0..=next(2) {
                let user = users[next(4) as usize];
                let rid = format!("d-{user}");
                let op = next(20);
                what.push((op, user));
                match op {
                    0 => put_sub(a, &rid, "d", user, json!({"alert": true, "unread": 2})),
                    1 => put_sub(a, &rid, "d", user, json!({"f": true})),
                    // Out of the list; every other subscription brings it back.
                    2 => put_sub(a, &rid, "d", user, json!({"open": false})),
                    3 => put_room(a, &rid, "d", user),
                    // Another partner in the same room.
                    4 => put_room(a, "d-ann", "d", users[next(5) as usize]),
                    5 => put_sub(a, "c-dev", "c", ["dev", "web"][next(2) as usize], json!({})),
                    6 => a.view.filter = ["", " ", "b", "dev"][next(4) as usize].into(),
                    _ => {
                        let who = users[next(5) as usize];
                        status(a, who, statuses[next(4) as usize]);
                    }
                }
            }
            publish(a);
            let after = a.shared.room_list.get().unwrap();
            let mut unmarked = after.clone();
            unmarked.revision = before.revision;
            if unmarked == before {
                assert_eq!(after.revision, before.revision, "step {step}: {what:?}");
                same += 1;
            } else {
                assert_eq!(after.revision, before.revision + 1, "step {step}: {what:?}");
                moved += 1;
            }
            // A copy of the state decides what is right, then goes on as it was.
            let kept = (a.view.key.clone(), a.view.partners.clone(), a.view.presence);
            assert_fresh(a, &format!("step {step}: {what:?}"));
            (a.view.key, a.view.partners, a.view.presence) = kept;
        }
        assert!(same > 300 && moved > 300, "{same} {moved}");
    }

    /// The same with what replaces much at once: resyncs, first loads, a new
    /// workspace, a time without an observer, a partner renamed by a status,
    /// changed settings; by `publish` and by a whole batch.
    #[test]
    fn statuses_mixed_with_resyncs_and_restarts_leave_nothing_old() {
        use rustket_core::sync::{DeltaData, InitialData};
        let (rk, app, _listener) = app();
        let sid = rustket_core::ServerId("s1".into());
        let (mut actor, _tx) = bare_actor(&app, sid, "http://127.0.0.1:1");
        let a = &mut actor;
        a.shared.observer.set(Some(Arc::new(Ignore)));
        fill(a);
        publish(a);
        let mut seed = 99u64;
        let mut next = |n: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695);
            (seed >> 33) % n
        };
        let users = ["ann", "bob", "cid", "eve", "bob2", "stranger", "me"];
        let st = ["online", "away", "busy", "offline"];
        let statuses = [
            UserStatus::Online,
            UserStatus::Away,
            UserStatus::Busy,
            UserStatus::Offline,
        ];
        // bob2 is bob under a new user name.
        let uid = |u: &str| format!("u-{}", if u == "bob2" { "bob" } else { u });
        let mut clock = 1_000i64;
        for step in 0..1500 {
            let mut what = Vec::new();
            let mut observed = true;
            for _ in 0..=next(4) {
                let op = next(24);
                let user = users[next(5) as usize];
                what.push((op, user));
                clock += 1000;
                let date = json!({"$date": clock});
                let sub = |rid: &str, t: &str, name: &str, unread: u64| {
                    serde_json::from_value::<Subscription>(json!({
                        "_id": format!("s-{rid}"), "rid": rid, "t": t, "name": name,
                        "fname": format!("Real {name}"), "open": true, "alert": unread > 0,
                        "unread": unread, "u": {"_id": "me", "username": "me"},
                        "_updatedAt": date}))
                    .unwrap()
                };
                let room = |rid: &str, t: &str, names: Value| {
                    serde_json::from_value::<Room>(json!({"_id": rid, "t": t, "usernames": names,
                        "_updatedAt": date}))
                    .unwrap()
                };
                let presence = |next: &mut dyn FnMut(u64) -> u64| {
                    let mut list = Vec::new();
                    for u in users {
                        if next(2) == 0 {
                            list.push(json!({"_id": uid(u), "username": u,
                                "status": st[next(4) as usize]}));
                        }
                    }
                    serde_json::from_value::<Vec<rocketchat::models::UserSummary>>(json!(list))
                        .unwrap()
                };
                match op {
                    // A resync: rooms and presence in one batch.
                    0 | 1 => {
                        let mut d = DeltaData {
                            presence: presence(&mut next),
                            presence_full: next(2) == 0,
                            ..Default::default()
                        };
                        if next(2) == 0 {
                            d.subscriptions.update.push(sub(
                                &format!("d-{user}"),
                                "d",
                                user,
                                next(3),
                            ));
                            d.rooms.update.push(room(
                                &format!("d-{user}"),
                                "d",
                                json!(["me", user]),
                            ));
                        }
                        a.ws.apply_delta(d);
                    }
                    2 => {
                        let mut d = InitialData {
                            presence: presence(&mut next),
                            ..Default::default()
                        };
                        d.me =
                            serde_json::from_value::<User>(json!({"_id": "me", "username": "me"}))
                                .unwrap();
                        for u in users {
                            if next(3) == 0 {
                                continue;
                            }
                            d.subscriptions
                                .push(sub(&format!("d-{u}"), "d", u, next(2)));
                            d.rooms.push(room(&format!("d-{u}"), "d", json!(["me", u])));
                        }
                        a.ws.apply_initial(d);
                    }
                    3 => {
                        a.reset_workspace();
                        if next(3) > 0 {
                            fill(a);
                        }
                    }
                    // Nobody listens, statuses and rooms go on.
                    4 => {
                        a.shared.observer.set(None);
                        observed = false;
                        publish(a);
                    }
                    5 => {
                        a.shared.observer.set(Some(Arc::new(Ignore)));
                        observed = true;
                        publish(a);
                    }
                    // A group, a room with oneself, a second room with one partner.
                    6 => {
                        a.ws.apply_room(
                            Change::Updated,
                            room("d-g", "d", json!(["me", "ann", user])),
                        );
                        a.ws.apply_subscription(
                            Change::Updated,
                            sub("d-g", "d", &format!("ann, {user}"), 0),
                        );
                    }
                    7 => {
                        a.ws.apply_room(Change::Updated, room("d-me", "d", json!(["me"])));
                        a.ws.apply_subscription(Change::Updated, sub("d-me", "d", "me", next(2)));
                    }
                    8 => {
                        a.ws.apply_room(Change::Updated, room("d-2", "d", json!([user, "me"])));
                        a.ws.apply_subscription(Change::Updated, sub("d-2", "d", user, 0));
                    }
                    // bob is renamed: the status may know it before the room.
                    9 => {
                        let n = ["bob", "bob2"][next(2) as usize];
                        a.ws.apply_user_status("u-bob", Some(n), statuses[next(4) as usize], None);
                    }
                    10 => {
                        a.ws.set_draft(&format!("d-{user}"), None, ["", "x"][next(2) as usize])
                    }
                    11 => {
                        let v = next(2) == 0;
                        a.ws.apply_setting(
                            Change::Updated,
                            serde_json::from_value(json!({"_id": "UI_Use_Real_Name", "value": v}))
                                .unwrap(),
                        );
                    }
                    12 => {
                        let mut p = rk.room_list_prefs();
                        p.unread_on_top = !p.unread_on_top;
                        rk.set_room_list_prefs(p);
                    }
                    13 => a.view.filter = ["", "", " ", "bo", "real"][next(5) as usize].into(),
                    14 => {
                        a.ws.apply_user_status(&uid(user), None, statuses[next(4) as usize], None)
                    }
                    _ => {
                        let u = users[next(7) as usize];
                        if u != "bob2" {
                            status(a, u, statuses[next(4) as usize])
                        }
                    }
                }
            }
            if !observed {
                a.shared.observer.set(Some(Arc::new(Ignore)));
            }
            let before = a.shared.room_list.get().unwrap();
            if next(2) == 0 {
                publish(a)
            } else {
                a.after_batch()
            }
            let after = a.shared.room_list.get().unwrap();
            let mut unmarked = after.clone();
            unmarked.revision = before.revision;
            assert_eq!(
                unmarked == before,
                after.revision == before.revision,
                "step {step}: {what:?}"
            );
            let kept = (a.view.key.clone(), a.view.partners.clone(), a.view.presence);
            assert_fresh(a, &format!("step {step}: {what:?}"));
            (a.view.key, a.view.partners, a.view.presence) = kept;
        }
    }
}
