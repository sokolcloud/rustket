//! Per-server state and the workspace layout (rail + sidebar + room area).

pub mod flag_menu;
pub mod flags;
pub mod later_sync;
pub mod mention_groups;
pub mod rail;
pub mod service_sync;
pub mod sidebar;
pub mod status_menu;
pub mod threads;
pub mod titlebar;

use std::collections::HashMap;

use rocketchat::tls::Fingerprint;
use rocketchat::{Credentials, ServerUrl, TlsContext};
use rustket_core::config::ServerEntry;
use rustket_core::sync::driver::Run;
use rustket_core::sync::{OwedDriver, SyncDriver};
use rustket_core::{ServerId, Workspace};

use crate::room::RoomView;
use crate::screens::login::Login;
use crate::session::{SessionHandle, SessionSpec, tls_for};

/// Each synced key's part of a combined push ([`ServerState::service_pushed`]).
pub struct ServicePushed {
    pub flags: Option<flags::Msg>,
    pub mention_groups: Option<mention_groups::Msg>,
    pub later: Option<later_sync::LaterMsg>,
    pub reminders: Option<later_sync::ReminderMsg>,
}

/// A view shown in place of the room area (the active room stays open
/// behind it). Opening one closes the other and the contact center;
/// opening a room closes it.
#[derive(Debug)]
pub enum MainView {
    /// All unreads, Catch up or Activity (`crate::inbox`).
    Inbox(crate::inbox::InboxScreen),
    /// Starred messages and reminders (`crate::later`).
    Later(crate::later::LaterView),
    /// Scheduled messages and drafts (`crate::drafts`).
    Drafts(crate::drafts::DraftsView),
    /// Message search across the rooms (`crate::search`).
    Search(Box<crate::search::SearchView>),
}

impl MainView {
    pub fn inbox(&self) -> Option<&crate::inbox::InboxScreen> {
        match self {
            MainView::Inbox(i) => Some(i),
            _ => None,
        }
    }

    pub fn inbox_mut(&mut self) -> Option<&mut crate::inbox::InboxScreen> {
        match self {
            MainView::Inbox(i) => Some(i),
            _ => None,
        }
    }

    pub fn later(&self) -> Option<&crate::later::LaterView> {
        match self {
            MainView::Later(l) => Some(l),
            _ => None,
        }
    }

    pub fn later_mut(&mut self) -> Option<&mut crate::later::LaterView> {
        match self {
            MainView::Later(l) => Some(l),
            _ => None,
        }
    }

    pub fn drafts(&self) -> Option<&crate::drafts::DraftsView> {
        match self {
            MainView::Drafts(d) => Some(d),
            _ => None,
        }
    }

    pub fn search(&self) -> Option<&crate::search::SearchView> {
        match self {
            MainView::Search(v) => Some(v),
            _ => None,
        }
    }

    pub fn drafts_mut(&mut self) -> Option<&mut crate::drafts::DraftsView> {
        match self {
            MainView::Drafts(d) => Some(d),
            _ => None,
        }
    }

    pub fn search_mut(&mut self) -> Option<&mut crate::search::SearchView> {
        match self {
            MainView::Search(v) => Some(v),
            _ => None,
        }
    }
}

/// Everything the app keeps for one configured server.
pub struct ServerState {
    pub id: ServerId,
    pub url: ServerUrl,
    pub name: String,
    /// The certificate pins of the config entry (the user's data).
    pub stored_pins: Vec<(String, Fingerprint)>,
    /// The pins in effect: `stored_pins`, or none while the policy forbids
    /// certificate exceptions (docs/policy.md section 9.2). Decided while
    /// signed out and when a session is about to start; a session keeps
    /// the pins it started with ([`Self::set_pins_allowed`]).
    pub pins: Vec<(String, Fingerprint)>,
    /// Built from `pins`.
    pub tls: TlsContext,
    /// Whether the policy lets this server use its stored pins: certificate
    /// exceptions are allowed and the server is not managed
    /// (`crate::policy::servers::pins_allowed`).
    pins_allowed: bool,
    /// Set while logged in: the session subscription runs for these.
    pub credentials: Option<Credentials>,
    /// Bumped to force a session restart with the same credentials, and by
    /// every sign-in and sign-out.
    pub generation: u64,
    /// The generation the current sign-in (or login screen) began with:
    /// what was asked since belongs to it ([`Self::is_of_sign_in`]).
    sign_in: u64,
    pub session: Option<SessionHandle>,
    pub workspace: Workspace,
    /// Shown instead of the workspace while logged out.
    pub login: Option<Login>,
    pub sidebar: sidebar::Sidebar,
    pub status_menu: status_menu::StatusMenu,
    /// Omnichannel state and loads (`crate::omnichannel`).
    pub omni: crate::omnichannel::Omni,
    /// Loader of the sidebar's Threads section.
    pub threads: threads::SidebarThreads,
    /// Sync of the account's flags (`workspace::flags`).
    pub flags: flags::FlagSync,
    /// Sync of the account's mention groups (`workspace::mention_groups`).
    pub mention_groups: mention_groups::MentionGroupSync,
    /// Sync of the account's Later state (`workspace::later_sync`).
    pub later: later_sync::LaterSync,
    /// Sync of the account's reminders (`workspace::later_sync`).
    pub reminders: later_sync::ReminderSync,
    /// What the synced keys of the account share: the write lock
    /// (`workspace::service_sync`).
    pub service: service_sync::Shared,
    /// Open room views (currently only the active one is kept open).
    pub rooms: HashMap<String, RoomView>,
    pub active_room: Option<String>,
    pub syncing: bool,
    /// A resync was requested while a sync was running: run once more after it.
    pub resync_pending: bool,
    /// Consecutive failed syncs (backoff) and the last error (banner).
    pub sync_attempt: u32,
    /// The running sync's part of [`SyncDriver`], and its task.
    pub sync_run: Run,
    pub sync_task: Option<iced::task::Handle>,
    pub sync_error: Option<String>,
    /// The wait of a failed sync for its retry.
    pub sync_retry: Option<iced::task::Handle>,
    /// Retries of what the last sync did not bring (`Workspace::owed`).
    pub owed_sync: OwedDriver,
    /// A room deep link waiting for the initial load: (rid, path, stamp).
    pub pending_room: Option<(Option<String>, Option<String>, u64)>,
    /// The last session start failed with a non-auth error.
    pub start_error: Option<String>,
    /// While no session runs yet: how long its start waits for the next try.
    pub start_wait: Option<std::time::Duration>,
    /// When a focused window last ended a wait (`App::retry_waiting`).
    pub focus_retry: Option<std::time::Instant>,
    /// `true` until the token was looked up at startup.
    pub restoring: bool,
    /// Its saved sign-in waits for the system's keyring (`app::keyring`).
    pub keyring_wait: bool,
    /// UIKit widget state that holds iced types (modal editors).
    pub uikit: crate::uikit::Local,
    /// End-to-end encryption of this account.
    pub e2e: crate::e2e::ServerE2e,
    /// Offline cache of this account (`crate::cache`).
    pub cache: crate::cache::ServerCache,
    /// Read marks waiting to be sent (`crate::reads`).
    pub reads: crate::reads::Queue,
    /// The view in place of the room area, if any.
    pub main_view: Option<MainView>,
    /// What the inbox views keep while closed (skipped rooms, loader).
    pub inbox: crate::inbox::InboxState,
    /// What Later keeps while closed (the fetch of reminder copies).
    pub later_state: crate::later::LaterState,
    /// What the search keeps while closed (provider, last query).
    pub search: crate::search::SearchState,
}

impl ServerState {
    /// The state of config entry `entry`, under `policy`'s certificate rule.
    pub fn from_entry(
        entry: &ServerEntry,
        policy: &rustket_core::policy::Policy,
    ) -> Result<Self, rocketchat::Error> {
        let url = ServerUrl::parse(&entry.url)?;
        let pins_allowed = crate::policy::servers::pins_allowed(policy, &url);
        let pins = rustket_core::session::parse_pins(&entry.pinned_certificates);
        let in_effect = if pins_allowed {
            pins.clone()
        } else {
            Vec::new()
        };
        let tls = tls_for(&in_effect)?;
        Ok(Self {
            id: entry.id.clone(),
            name: if entry.display_name.is_empty() {
                url.host()
            } else {
                entry.display_name.clone()
            },
            url,
            stored_pins: pins,
            pins: in_effect,
            tls,
            pins_allowed,
            credentials: None,
            generation: 0,
            sign_in: 0,
            session: None,
            workspace: Workspace::new(),
            login: None,
            sidebar: sidebar::Sidebar::default(),
            status_menu: status_menu::StatusMenu::new(),
            omni: crate::omnichannel::Omni::default(),
            threads: threads::SidebarThreads::default(),
            flags: flags::FlagSync::default(),
            mention_groups: mention_groups::MentionGroupSync::default(),
            later: later_sync::LaterSync::default(),
            reminders: later_sync::ReminderSync::default(),
            service: service_sync::Shared::default(),
            rooms: HashMap::new(),
            active_room: None,
            syncing: false,
            resync_pending: false,
            sync_attempt: 0,
            sync_run: Run::default(),
            sync_task: None,
            sync_error: None,
            sync_retry: None,
            owed_sync: OwedDriver::default(),
            pending_room: None,
            start_error: None,
            start_wait: None,
            focus_retry: None,
            restoring: true,
            keyring_wait: false,
            uikit: crate::uikit::Local::default(),
            e2e: Default::default(),
            cache: Default::default(),
            reads: Default::default(),
            main_view: None,
            inbox: Default::default(),
            later_state: Default::default(),
            search: Default::default(),
        })
    }

    /// Records the policy's certificate rule (docs/policy.md section 9.2).
    /// Without credentials the pins in effect follow it at once, the login
    /// screen included. A session that exists or is starting with
    /// credentials keeps the pins it started with: they are part of its
    /// spec, and the rule applies when the next session is about to start
    /// ([`Self::reset`], [`Self::sync_pins`] at Retry). Returns whether the
    /// server stays signed in on pins the rule just took out of effect.
    pub fn set_pins_allowed(&mut self, allowed: bool) -> bool {
        let was_allowed = std::mem::replace(&mut self.pins_allowed, allowed);
        if self.credentials.is_some() {
            return was_allowed && !allowed && !self.pins.is_empty();
        }
        if self.sync_pins()
            && let Some(l) = self.login.as_mut()
            && let Err(e) = l.set_tls(self.tls.clone())
        {
            tracing::warn!(error = %e, "cannot rebuild the login client");
        }
        false
    }

    /// The pins the certificate rule wants in effect.
    fn wanted_pins(&self) -> Vec<(String, Fingerprint)> {
        if self.pins_allowed {
            self.stored_pins.clone()
        } else {
            Vec::new()
        }
    }

    /// Brings the pins in effect (and the TLS context) to the certificate
    /// rule; returns whether they changed. Only while no session runs.
    pub fn sync_pins(&mut self) -> bool {
        let want = self.wanted_pins();
        if want == self.pins {
            return false;
        }
        // A context that cannot be built changes nothing: the pins and
        // the context never diverge.
        match tls_for(&want) {
            Ok(tls) => self.tls = tls,
            Err(e) => {
                tracing::warn!(error = %e, "cannot rebuild the TLS context");
                return false;
            }
        }
        // Sessions build their own context from `pins` (`SessionSpec`).
        self.pins = want;
        true
    }

    pub fn spec(&self) -> Option<SessionSpec> {
        Some(SessionSpec {
            server_id: self.id.clone(),
            url: self.url.clone(),
            credentials: self.credentials.clone()?,
            pins: self.pins.clone(),
            generation: self.generation,
            config: Default::default(),
        })
    }

    /// Closes every room view; the returned task stops their typing
    /// indicators (sent through the current session; results are not needed).
    pub fn close_rooms(&mut self) -> iced::Task<crate::room::Message> {
        let rooms: Vec<_> = self.rooms.drain().collect();
        let mut tasks = Vec::new();
        for (_, rv) in rooms {
            tasks.push(rv.close(&mut self.workspace, self.session.as_ref()));
        }
        self.active_room = None;
        iced::Task::batch(tasks)
    }

    /// Drops the session, room views and workspace state (logout). Bumps the
    /// generation so late results of the old session are discarded. Call
    /// [`Self::close_rooms`] first to stop the typing indicators.
    pub fn reset(&mut self) {
        self.new_sign_in();
        crate::room::upload::cancel_server(self.id.as_str());
        self.credentials = None;
        let _ = self.close_rooms();
        self.session = None;
        self.e2e.reset();
        self.workspace = Workspace::new();
        self.uikit = crate::uikit::Local::default();
        self.sidebar = sidebar::Sidebar::default();
        // A call of the old session that ends now ends nothing here.
        self.status_menu = status_menu::StatusMenu::new();
        self.omni.reset(&self.id);
        self.threads.reset();
        self.flags.reset();
        self.mention_groups.reset();
        self.later.reset();
        self.reminders.reset();
        // `service` stays: a push or a recovery of the old session may still
        // hold its lock. The recovery's state goes with the session.
        self.service.end_session();
        self.reads.clear();
        self.main_view = None;
        self.inbox.reset();
        self.later_state = Default::default();
        // The last query and results belong to the account signed out.
        self.search = Default::default();
        self.set_sync_driver(SyncDriver::default());
        self.owed_sync = OwedDriver::default();
        self.sync_error = None;
        self.start_error = None;
        self.start_wait = None;
        // The next session starts under the certificate rule in force.
        self.sync_pins();
    }

    /// The workspace and every synced key of the account. Keys added later
    /// join here (and in [`Self::service_pushed`]'s `finish`es).
    fn service_syncs(
        &mut self,
    ) -> (
        &rustket_core::Workspace,
        [&mut dyn service_sync::Syncing; 4],
    ) {
        (
            &self.workspace,
            [
                &mut self.flags.sync,
                &mut self.mention_groups,
                &mut self.later,
                &mut self.reminders,
            ],
        )
    }

    /// Starts one push of the account's synced keys when one of them is
    /// due (after their `tick`s).
    pub fn start_service_push(
        &mut self,
        now: std::time::Instant,
    ) -> Option<iced::Task<service_sync::Outcome>> {
        self.session.as_ref()?;
        if self.service.recovering() {
            return None;
        }
        let parts = self.service_parts(now)?;
        let h = self.session.as_ref()?;
        Some(service_sync::push_task(
            &self.workspace,
            h,
            &self.service,
            parts,
        ))
    }

    /// Starts the recovery of a service room the gate cannot read
    /// ([`service_sync::take_recovery`]), and the wake-up of a retry.
    pub fn start_service_recovery(
        &mut self,
        now: std::time::Instant,
    ) -> iced::Task<service_sync::RecoveryMsg> {
        let Some(h) = self.session.clone() else {
            return iced::Task::none();
        };
        let session = std::sync::Arc::as_ptr(&h.0) as usize;
        let syncs: [&mut dyn service_sync::Syncing; 4] = [
            &mut self.flags.sync,
            &mut self.mention_groups,
            &mut self.later,
            &mut self.reminders,
        ];
        match service_sync::take_recovery(
            &self.workspace,
            &mut self.service,
            &syncs,
            self.generation,
            session,
            now,
        ) {
            Some(plan) => service_sync::recovery_task(&h, &self.service, plan)
                .map(service_sync::RecoveryMsg::Done),
            None => service_sync::recovery_wake(&mut self.service, now),
        }
    }

    /// The parts of a push, when one key's time has come.
    pub(crate) fn service_parts(
        &mut self,
        now: std::time::Instant,
    ) -> Option<Vec<service_sync::Outgoing>> {
        let (ws, mut syncs) = self.service_syncs();
        service_sync::take_parts(ws, &mut syncs, now)
    }

    /// Hands a combined push's result to the keys: each key's part, for
    /// its `update`. Every key learns the room the push used and keeps a
    /// rate limit it hit.
    pub fn service_pushed(
        &mut self,
        o: &service_sync::Outcome,
        now: std::time::Instant,
    ) -> ServicePushed {
        let (_, mut syncs) = self.service_syncs();
        service_sync::pause_on_rate_limit(o, &mut syncs, now);
        let flags = self.flags.finish(o);
        let groups = self.mention_groups.finish(o);
        let later = self.later.finish(o);
        let reminders = self.reminders.finish(o);
        if let Some(rid) = o.rid() {
            self.flags.adopt_created(rid);
            self.mention_groups.adopt_created(rid);
            self.later.adopt_created(rid);
            self.reminders.adopt_created(rid);
        }
        ServicePushed {
            flags: flags.map(|(epoch, res)| flags::Msg::Pushed { epoch, res }),
            mention_groups: groups.map(|(epoch, res)| service_sync::Msg::Pushed { epoch, res }),
            later: later.map(|(epoch, res)| service_sync::Msg::Pushed { epoch, res }),
            reminders: reminders.map(|(epoch, res)| service_sync::Msg::Pushed { epoch, res }),
        }
    }

    /// The sync state in [`SyncDriver`] form (the fields stay the source of
    /// truth).
    pub fn sync_driver(&self) -> SyncDriver {
        SyncDriver {
            syncing: self.syncing,
            pending: self.resync_pending,
            attempt: self.sync_attempt,
            run: self.sync_run,
        }
    }

    pub fn set_sync_driver(&mut self, d: SyncDriver) {
        self.syncing = d.syncing;
        self.resync_pending = d.pending;
        self.sync_attempt = d.attempt;
        self.sync_run = d.run;
    }

    /// Runs `f` on the sync state and stores the result before returning.
    pub fn drive_sync<R>(&mut self, f: impl FnOnce(&mut SyncDriver) -> R) -> R {
        let mut d = self.sync_driver();
        let r = f(&mut d);
        self.set_sync_driver(d);
        r
    }

    /// What was asked before belongs to nobody any more.
    pub fn new_sign_in(&mut self) {
        self.generation += 1;
        self.sign_in = self.generation;
    }

    /// Whether a result tagged with `epoch` belongs to the account signed in
    /// now. A session started anew for the same sign-in (Retry) keeps the
    /// answers of the one before, as a reconnect does.
    pub fn is_current(&self, epoch: u64) -> bool {
        self.is_of_sign_in(epoch) && self.credentials.is_some()
    }

    /// Whether `epoch` is the present session itself: for its events and
    /// syncs, which the next session makes anew.
    pub fn is_session(&self, epoch: u64) -> bool {
        self.generation == epoch && self.credentials.is_some()
    }

    /// Whether `epoch` is of the current sign-in or, signed out, of the
    /// login screen shown since.
    pub fn is_of_sign_in(&self, epoch: u64) -> bool {
        (self.sign_in..=self.generation).contains(&epoch)
    }

    pub fn is_logged_in(&self) -> bool {
        self.credentials.is_some()
    }

    /// Another view replaces the room area (a [`MainView`] or the
    /// omnichannel contact center): the active room is not on screen, so it
    /// is not marked read, takes no dropped files and its notifications
    /// still show.
    pub fn room_area_taken(&self) -> bool {
        self.main_view.is_some() || self.omni.contact_center.is_some()
    }

    /// The open inbox view, if any.
    pub fn inbox_view(&self) -> Option<&crate::inbox::InboxScreen> {
        self.main_view.as_ref().and_then(MainView::inbox)
    }

    /// The open Later view, if any.
    pub fn later_view(&self) -> Option<&crate::later::LaterView> {
        self.main_view.as_ref().and_then(MainView::later)
    }

    /// The open Drafts & scheduled view, if any.
    pub fn drafts_view(&self) -> Option<&crate::drafts::DraftsView> {
        self.main_view.as_ref().and_then(MainView::drafts)
    }

    /// The Drafts & scheduled view has a dialog open: its scheduled message
    /// is held and the dialog may hold typed text, so no other view or room
    /// replaces it until the dialog closes (shortcuts reach the app while
    /// its editor has the focus).
    pub fn drafts_dialog_open(&self) -> bool {
        self.drafts_view()
            .is_some_and(crate::drafts::DraftsView::has_dialog)
    }

    /// The open search view, if any.
    pub fn search_view(&self) -> Option<&crate::search::SearchView> {
        self.main_view.as_ref().and_then(MainView::search)
    }

    /// Shows `v` in place of the room area, closing the view there.
    pub fn show_main_view(&mut self, v: MainView) {
        self.close_main_view();
        self.main_view = Some(v);
    }

    /// Closes the view in place of the room area (a room opens, Esc). The
    /// search view is kept to show again.
    pub fn close_main_view(&mut self) {
        if let Some(MainView::Search(v)) = self.main_view.take() {
            self.search.stash = Some(v.stashed());
        }
        self.main_view = None;
        self.workspace.keep_feeds(&[]);
        // A view opened next starts at the same revision: the loader must
        // plan for it rather than take the old view's key as current.
        self.inbox.plan_key = None;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn pinned_server() -> ServerState {
        let entry = ServerEntry {
            id: ServerId("s-pins".into()),
            url: "https://chat.example.com".into(),
            pinned_certificates: vec![rustket_core::config::PinnedCertificate {
                host: "chat.example.com".into(),
                sha256: "ab".repeat(32),
            }],
            ..Default::default()
        };
        ServerState::from_entry(&entry, &Default::default()).unwrap()
    }

    /// Signed out, the pins in effect follow the rule at once.
    #[test]
    fn pins_follow_the_rule_while_signed_out() {
        let mut s = pinned_server();
        assert_eq!(s.pins.len(), 1);
        assert!(!s.set_pins_allowed(false));
        assert!(s.pins.is_empty());
        assert_eq!(s.stored_pins.len(), 1, "the user's data");
        assert!(!s.set_pins_allowed(true));
        assert_eq!(s.pins.len(), 1);
    }

    /// Signed in, the session keeps its pins; the rule applies when the
    /// next session is about to start. Only a rule that takes pins in use
    /// out of effect is reported, once.
    #[test]
    fn signed_in_server_keeps_its_pins_until_the_next_start() {
        let mut s = pinned_server();
        s.credentials = Some(Credentials::new("U1", "T"));
        let generation = s.generation;
        assert!(s.set_pins_allowed(false), "running on pins out of effect");
        assert_eq!(s.pins.len(), 1);
        assert_eq!(s.generation, generation);
        assert!(!s.set_pins_allowed(false), "nothing changed");
        assert!(s.sync_pins());
        assert!(s.pins.is_empty());
        assert!(
            !s.set_pins_allowed(true),
            "pins coming back are not reported"
        );
        assert!(s.pins.is_empty(), "they wait for the next start");
        s.reset();
        assert_eq!(s.pins.len(), 1, "signed out: the rule in force");
    }
}
