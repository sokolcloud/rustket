//! Server events and the initial load / resync of a server.

use std::time::{Duration, Instant};

use crate::i18n::t;
use iced::Task;
use rocketchat::session::{ChangeKind, SessionEvent};
use rocketchat::{RcDate, RestClient};
use rustket_core::notify::large_room;
use rustket_core::sync::{After, Fetch, SyncSince, driver};
use rustket_core::workspace::ConnectionState;
use rustket_core::{ServerId, sync};
use rustket_ui::widget::BannerKind;

use super::{App, Screen};
use crate::error::Failure;
use crate::message::Message;
use crate::room::{self, RoomView};
use crate::session::{self, Followup, ServerEvent};
use crate::workspace::ServerState;

/// A focused window ends only a wait longer than this, and an account's at
/// most once in [`FOCUS_RETRY_INTERVAL`].
const FOCUS_RETRY_WAIT: Duration = Duration::from_secs(3);
const FOCUS_RETRY_INTERVAL: Duration = Duration::from_secs(10);

/// The wait for the next try that runs in state `c`.
fn retry_wait(c: &rocketchat::session::ConnectionState) -> Option<Duration> {
    match c {
        rocketchat::session::ConnectionState::Reconnecting { retry_in, .. } => Some(*retry_in),
        _ => None,
    }
}

impl App {
    pub(super) fn on_server_event(&mut self, sid: ServerId, ev: ServerEvent) -> Task<Message> {
        self.admin_event(&sid, &ev);
        let calls = match &ev {
            ServerEvent::Event(e) => {
                let (task, effects) = crate::videoconf::on_session_event(self, &sid, e);
                self.call_effects(task, effects)
            }
            _ => Task::none(),
        };
        // Before the update is applied: the subscription as it was.
        let large_room = self.large_room_trigger(&sid, &ev);
        let inner = self.on_server_event_inner(sid.clone(), ev);
        let check = match large_room {
            Some((rid, about)) if self.large_rooms.arm(&sid, &rid, about, Instant::now()) => {
                Task::perform(tokio::time::sleep(large_room::DELAY), |()| {
                    Message::LargeRoomDue
                })
            }
            _ => Task::none(),
        };
        Task::batch([calls, inner, check])
    }

    /// A live subscription update that counted a mention in a large room
    /// (`large_room::triggers`): the room and the subscription's
    /// `_updatedAt` before the update (the update's own is the stale one
    /// the server read before counting).
    fn large_room_trigger(&self, sid: &ServerId, ev: &ServerEvent) -> Option<(String, RcDate)> {
        let ServerEvent::Event(e) = ev else {
            return None;
        };
        let SessionEvent::SubscriptionChanged {
            kind: ChangeKind::Updated,
            sub,
        } = &**e
        else {
            return None;
        };
        let ws = &self.servers.get(sid)?.workspace;
        let room = ws.room(&sub.rid).and_then(|e| e.room.as_ref());
        let limit = ws.settings().notifications_max_room_members();
        let before = ws.subscription(&sub.rid);
        if !large_room::triggers(before, sub, room, limit) {
            return None;
        }
        Some((sub.rid.clone(), before?.updated_at?))
    }

    /// The large-room checks armed [`large_room::DELAY`] ago: notifies the
    /// mentions no server notification came for, through the same path.
    pub(super) fn on_large_room_due(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();
        for p in self.large_rooms.take_due(Instant::now()) {
            let Some(s) = self.servers.get(&p.server).filter(|s| s.is_logged_in()) else {
                self.large_rooms.forget(&p.server);
                continue;
            };
            // Offline (Q5): the server would not notify either.
            if *s.workspace.connection() != ConnectionState::Connected {
                continue;
            }
            let real = s.workspace.use_real_names(self.config.ui.use_real_names);
            let Some(n) = large_room::notification(&s.workspace, &p.rid, p.about, real) else {
                continue;
            };
            if self.large_rooms.seen(&p.server, &n.payload.id) {
                continue;
            }
            self.large_rooms.showed(&p.server, &n.payload.id);
            tasks.push(self.show_notification(&p.server, Box::new(n), false));
        }
        Task::batch(tasks)
    }

    /// A desktop notification of `sid` (from the server, or the large-room
    /// fallback) goes to `Desktop::on_notification` with what is on screen.
    /// With `may_wait`, a thread reply in the open room is decided once the
    /// reply itself had time to arrive (`wait_for_reply`).
    pub(super) fn show_notification(
        &mut self,
        sid: &ServerId,
        n: Box<rocketchat::session::DesktopNotification>,
        may_wait: bool,
    ) -> Task<Message> {
        if !self.accounts_live() {
            return Task::none();
        }
        let Some(s) = self.servers.get(sid) else {
            return Task::none();
        };
        let n = crate::e2e::notify::prepare(&s.workspace, n);
        let name = s.name.clone();
        let server_active =
            self.active.as_ref() == Some(sid) && matches!(self.screen, Screen::Server);
        // A view in place of the room area: no room is shown.
        let focused_rid = s.active_room.as_deref().filter(|_| !s.room_area_taken());
        let focused_tmid =
            focused_rid
                .and_then(|rid| s.rooms.get(rid))
                .and_then(|rv| match rv.panel.kind() {
                    Some(room::panel::Kind::Thread(tmid)) => Some(tmid.as_str()),
                    _ => None,
                });
        if may_wait
            && crate::desktop::notifications::wait_for_reply(
                &n,
                &s.workspace,
                focused_rid,
                focused_tmid,
                self.window_in_use() && server_active,
            )
        {
            let s2 = sid.clone();
            let task = Task::perform(
                tokio::time::sleep(crate::desktop::notifications::REPLY_WAIT),
                move |()| Message::NotificationRecheck(s2, n),
            );
            return self.answers(sid, task);
        }
        let env = crate::desktop::NotifyEnv {
            images: &self.images,
            server: &s.url,
            server_active,
            focused_rid,
            focused_tmid,
            window_active: self.window_in_use(),
            multi_server: self.config.servers.len() > 1,
            paused: rustket_core::quiet::quiet_state(
                &self.config.pause,
                &self.config.ui.working_hours,
                &chrono::Local::now(),
            )
            .paused,
        };
        self.desktop
            .on_notification(sid, &name, &n, &s.workspace, &self.config.ui, &env)
            .map(Message::Desktop)
    }

    /// Reconnects a server at once: its session, or the start of one.
    pub(super) fn reconnect(&mut self, sid: &ServerId) {
        if self.is_suspended(sid) {
            return;
        }
        let Some(s) = self.servers.get_mut(sid) else {
            return;
        };
        match &s.session {
            Some(h) => h.session().reconnect_now(),
            None => {
                // The new session starts under the certificate rule in force
                // (docs/policy.md section 9.2).
                s.sync_pins();
                s.start_error = None;
                s.start_wait = None;
                s.generation += 1;
                s.workspace.uikit_mut().session_ended();
            }
        }
    }

    /// The window got the focus at `now`: whoever looks at "Reconnecting"
    /// does not sit out the rest of a long wait for the next try.
    pub(super) fn retry_waiting(&mut self, now: Instant) {
        let waiting: Vec<ServerId> = self
            .servers
            .iter_mut()
            .filter_map(|(sid, s)| {
                // A session's own state: the last event may lag behind it.
                let wait = match &s.session {
                    Some(h) => retry_wait(&h.session().connection_state()),
                    None => s.start_wait,
                };
                let due = s
                    .focus_retry
                    .is_none_or(|t| now.saturating_duration_since(t) >= FOCUS_RETRY_INTERVAL);
                if !due || wait.is_none_or(|w| w <= FOCUS_RETRY_WAIT) {
                    return None;
                }
                s.focus_retry = Some(now);
                Some(sid.clone())
            })
            .collect();
        for sid in waiting {
            tracing::debug!(server = %sid, "window focused: not waiting for the next try");
            self.reconnect(&sid);
        }
    }

    fn on_server_event_inner(&mut self, sid: ServerId, ev: ServerEvent) -> Task<Message> {
        let Some(s) = self.servers.get_mut(&sid) else {
            return Task::none();
        };
        if let ServerEvent::Event(ev) = &ev {
            crate::e2e::on_event(s, ev);
            if let SessionEvent::Connection(c) = &**ev {
                s.start_wait = retry_wait(c);
                if c.is_connected() {
                    self.images.retry_failed(&sid);
                    self.owed.soon();
                }
            }
        }
        match ev {
            ServerEvent::Ready(handle) => {
                s.session = Some(handle);
                s.start_error = None;
                // A sync still running belongs to an older session (a sync
                // needs a session, and a session is ready once): its result
                // is dropped as stale and never finishes the driver.
                s.drive_sync(driver::SyncDriver::restart);
                // Its "connected" comes before its user, and a pass between
                // them would go by the status of before.
                s.workspace.note_me_unconfirmed();
                // Room views opened before the session existed: watch + history.
                self.for_rooms(&sid, None, |rv, ctx| rv.on_reconnect(ctx))
            }
            ServerEvent::Event(ev) => match session::apply_event_for(
                &mut s.workspace,
                &ev,
                s.session
                    .as_ref()
                    .and_then(session::SessionHandle::ddp_session_id)
                    .as_deref(),
            ) {
                Followup::None => Task::none(),
                Followup::Notification(n) => {
                    // A server notification of this message: the large-room
                    // fallback must not repeat it, nor it the fallback's.
                    if self.large_rooms.shown_by_fallback(&sid, &n.payload.id) {
                        return Task::none();
                    }
                    self.large_rooms.note(&sid, &n.payload.id);
                    self.show_notification(&sid, n, true)
                }
                Followup::InitialLoad => {
                    let boot = self.uikit_bootstrap(&sid);
                    Task::batch([self.initial_load(&sid), boot])
                }
                Followup::Resync { reconnected } => {
                    // Events were dropped (or the link was down): the Threads
                    // loader re-checks rooms with replies once the delta is in.
                    s.threads.note_missed_live(&s.workspace);
                    // One that hangs on the connection before does not hold
                    // back the missed messages.
                    let outlived = reconnected && s.workspace.sync_is_outlived();
                    let sync = if outlived {
                        self.resync_with(&sid, driver::SyncDriver::reconnected)
                    } else {
                        self.resync(&sid)
                    };
                    let rooms = if reconnected {
                        let boot = self.uikit_bootstrap(&sid);
                        let rooms = self.for_rooms(&sid, None, |rv, ctx| rv.on_reconnect(ctx));
                        Task::batch([rooms, boot])
                    } else {
                        Task::none()
                    };
                    Task::batch([sync, rooms])
                }
                Followup::RoomReset(rid) => {
                    self.for_rooms(&sid, Some(&rid), |rv, ctx| rv.reload(ctx))
                }
                Followup::LoggedOut(reason) => self.logged_out(&sid, Some(reason)),
                Followup::UiKit(hook) => self.on_uikit_session(&sid, hook),
                Followup::AvatarChanged { username, uid, rid } => {
                    let url = s.url.clone();
                    self.images.invalidate_avatar(
                        &sid,
                        &url,
                        username.as_deref(),
                        uid.as_deref(),
                        rid.as_deref(),
                    );
                    Task::none()
                }
            },
            ServerEvent::StartFailed(f) => {
                if f.error().is_unauthorized() {
                    return self.logged_out(&sid, Some(String::from("rejected")));
                }
                let text = f.user_text();
                s.start_error = Some(text.clone());
                s.workspace.apply_connection(ConnectionState::Disconnected);
                let name = s.name.clone();
                self.toast(
                    BannerKind::Error,
                    t!("app.connect_failed", server = name),
                    text,
                )
            }
            ServerEvent::Ended => {
                s.session = None;
                if s.credentials.is_some()
                    && *s.workspace.connection() != ConnectionState::LoggedOut
                {
                    s.workspace.apply_connection(ConnectionState::Disconnected);
                }
                Task::none()
            }
        }
    }

    /// Starts the initial load unless a sync is already running (then a sync
    /// runs once more when it finishes).
    fn initial_load(&mut self, sid: &ServerId) -> Task<Message> {
        let Some(s) = self.servers.get_mut(sid) else {
            return Task::none();
        };
        let rest = s.session.as_ref().map(|h| h.rest().clone());
        let fetch = s.drive_sync(|d| d.load(rest.is_some()));
        start_sync(sid, s, fetch, rest)
    }

    /// Delta sync (initial load when nothing was loaded yet); coalesced while
    /// a sync runs.
    pub(super) fn resync(&mut self, sid: &ServerId) -> Task<Message> {
        self.resync_with(sid, driver::SyncDriver::resync)
    }

    fn resync_with(
        &mut self,
        sid: &ServerId,
        ask: impl FnOnce(&mut driver::SyncDriver, Option<RcDate>, bool) -> Fetch,
    ) -> Task<Message> {
        let Some(s) = self.servers.get_mut(sid) else {
            return Task::none();
        };
        let rest = s.session.as_ref().map(|h| h.rest().clone());
        let last_sync = s.workspace.last_sync();
        let fetch = s.drive_sync(|d| ask(d, last_sync, rest.is_some()));
        // Rooms without a watch (the server refused it) get theirs beside
        // the sync, and their room syncs wait for it: a deletion is in the
        // one or on the other.
        let watches = if matches!(fetch, Fetch::Delta(_)) {
            self.for_rooms(sid, None, |rv, ctx| rv.ensure_watch(ctx))
        } else {
            Task::none()
        };
        let Some(s) = self.servers.get_mut(sid) else {
            return watches;
        };
        Task::batch([watches, start_sync(sid, s, fetch, rest)])
    }

    /// Common tail of a finished sync: retry on failure, run a pending resync.
    fn sync_done(&mut self, sid: &ServerId, error: Option<Failure>) -> Task<Message> {
        let Some(s) = self.servers.get_mut(sid) else {
            return Task::none();
        };
        match s.drive_sync(|d| d.finished(error.as_ref().map(Failure::error))) {
            After::Idle => {
                s.sync_error = None;
                retry_owed_later(sid, s)
            }
            After::Resync => {
                s.sync_error = None;
                self.resync(sid)
            }
            After::SignOut => self.logged_out(sid, Some(String::from("rejected"))),
            After::Retry { attempt, delay } => {
                if let Some(e) = &error {
                    s.sync_error = Some(e.user_text());
                    tracing::warn!(server = %sid, attempt, error = %e, "sync failed; retrying");
                }
                let (server, epoch) = (sid.clone(), s.generation);
                let (wait, timer) = Task::perform(tokio::time::sleep(delay), move |_| {
                    Message::RetrySync(server.clone(), epoch)
                })
                .abortable();
                s.sync_retry = Some(timer);
                Task::batch([wait, self.user_came(sid)])
            }
        }
    }

    /// The user may have become known (the saved data was read, or a load
    /// ended): a first load that failed for want of one runs again now, once
    /// (`SyncDriver::user_came`).
    pub(crate) fn user_came(&mut self, sid: &ServerId) -> Task<Message> {
        let Some(s) = self.servers.get_mut(sid) else {
            return Task::none();
        };
        let known = s.workspace.user_id().map(str::to_owned);
        if !s.drive_sync(|d| d.user_came(known.as_deref())) {
            return Task::none();
        }
        s.sync_error = None;
        self.resync(sid)
    }

    /// The delay of [`retry_owed_later`] is over: asks the owed parts, unless
    /// a sync started since (it asked them itself).
    pub(super) fn on_retry_owed(&mut self, sid: ServerId, epoch: u64, seq: u64) -> Task<Message> {
        let Some(s) = self.servers.get(&sid) else {
            return Task::none();
        };
        if !s.is_session(epoch) || !s.owed_sync.is_current(seq) {
            return Task::none();
        }
        // Without a session the next one's sync asks them.
        let Some(rest) = s.session.as_ref().map(|h| h.rest().clone()) else {
            return Task::none();
        };
        let Some(from) = SyncSince::owed_by(&s.workspace) else {
            return Task::none();
        };
        Task::perform(
            async move { Box::new(sync::fetch_owed(&rest, from).await) },
            move |d| Message::OwedLoaded(sid.clone(), epoch, seq, d),
        )
    }

    pub(super) fn on_owed_loaded(
        &mut self,
        sid: ServerId,
        epoch: u64,
        seq: u64,
        data: Box<sync::DeltaData>,
    ) -> Task<Message> {
        let Some(s) = self.servers.get_mut(&sid) else {
            return Task::none();
        };
        // Older than what a sync started since brings.
        if !s.is_session(epoch) || !s.owed_sync.is_current(seq) {
            return Task::none();
        }
        s.workspace.apply_owed(*data);
        retry_owed_later(&sid, s)
    }

    pub(super) fn on_initial_loaded(
        &mut self,
        sid: ServerId,
        epoch: u64,
        link: u64,
        r: Result<Box<sync::InitialData>, Failure>,
    ) -> Task<Message> {
        let last_room = self.config.server(&sid).and_then(|e| e.last_room.clone());
        let Some(s) = self.servers.get_mut(&sid) else {
            return Task::none();
        };
        if !s.is_session(epoch) || !s.sync_driver().is_current(link) {
            tracing::debug!(server = %sid, "dropping the initial load of an old session or connection");
            return Task::none();
        }
        let data = match r {
            Ok(d) => d,
            Err(e) => return self.sync_done(&sid, Some(e)),
        };
        driver::apply_initial_load(&mut s.workspace, *data);
        if let Some(username) = s.workspace.username().map(str::to_owned)
            && let Some(entry) = self.config.server_mut(&sid)
            && entry.username.as_deref() != Some(&username)
        {
            entry.username = Some(username);
        }
        let mut tasks = vec![self.sync_done(&sid, None), self.publish_utc_offset(&sid)];
        let Some(s) = self.servers.get_mut(&sid) else {
            return Task::batch(tasks);
        };
        // A queued room link wins over the last room. The last room of a
        // server in the background opens when that server is shown
        // (`activate`).
        if let Some((rid, path, _)) = s.pending_room.take() {
            tasks.push(self.open_room_link(&sid, rid, path));
        } else if s.active_room.is_none()
            && self.active.as_ref() == Some(&sid)
            && let Some(rid) = last_room.filter(|r| s.workspace.room(r).is_some())
        {
            tasks.push(self.open_room(&sid, &rid));
        } else {
            tasks.push(self.for_rooms(&sid, None, |rv, ctx| rv.on_reconnect(ctx)));
        }
        Task::batch(tasks)
    }

    /// Like the web client on every start: stores the local UTC offset on
    /// the user when the server's differs (`UiPrefs::share_utc_offset`).
    /// Fire and forget; the outcome is only logged.
    fn publish_utc_offset(&self, sid: &ServerId) -> Task<Message> {
        if !self.config.ui.share_utc_offset {
            return Task::none();
        }
        let Some(s) = self.servers.get(sid) else {
            return Task::none();
        };
        let Some(rest) = s.session.as_ref().map(|h| h.rest().clone()) else {
            return Task::none();
        };
        let local = chrono::Local::now().offset().local_minus_utc();
        let stored = s.workspace.me().and_then(|m| m.utc_offset);
        let Some(hours) = rustket_core::clock::offset_to_publish(stored, local) else {
            return Task::none();
        };
        let server = sid.clone();
        Task::future(async move {
            match rest.set_utc_offset(hours).await {
                Ok(()) => tracing::debug!(%server, hours, "utcOffset published"),
                Err(e) => tracing::debug!(%server, error = %e, "utcOffset not published"),
            }
        })
        .discard()
    }

    pub(super) fn on_resynced(
        &mut self,
        sid: ServerId,
        epoch: u64,
        link: u64,
        delta: Result<Box<sync::DeltaData>, Failure>,
        rooms: Vec<Result<sync::RoomSync, Failure>>,
    ) -> Task<Message> {
        let Some(s) = self.servers.get_mut(&sid) else {
            return Task::none();
        };
        if !s.is_session(epoch) || !s.sync_driver().is_current(link) {
            return Task::none();
        }
        let error = driver::apply_resync(&mut s.workspace, delta.map(|d| *d), rooms);
        if error.is_none() {
            driver::reset_left_behind(&mut s.workspace, s.rooms.keys().map(String::as_str));
        }
        let done = self.sync_done(&sid, error);
        // Timelines whose first page never arrived (or were reset above) are
        // reloaded.
        let rooms = self.for_rooms(&sid, None, |rv, ctx| rv.on_reconnect(ctx));
        Task::batch([done, rooms])
    }
}

/// Asks what the last sync did not bring again after a while, if anything.
fn retry_owed_later(sid: &ServerId, s: &mut ServerState) -> Task<Message> {
    let Some(retry) = s.owed_sync.schedule(s.workspace.owed()) else {
        return Task::none();
    };
    tracing::debug!(server = %sid, delay = ?retry.delay, "parts of the sync are owed");
    let (sid, epoch) = (sid.clone(), s.generation);
    Task::perform(tokio::time::sleep(retry.delay), move |()| {
        Message::RetryOwed(sid.clone(), epoch, retry.seq)
    })
}

/// Starts what `fetch` asks for on `s`; its result comes back as
/// `InitialLoaded` / `Resynced` tagged with the session generation and the
/// sync's number. A sync still running is one given up: it is aborted.
fn start_sync(
    sid: &ServerId,
    s: &mut ServerState,
    fetch: Fetch,
    rest: Option<RestClient>,
) -> Task<Message> {
    let Some(rest) = rest else {
        return Task::none();
    };
    let sid = sid.clone();
    let epoch = s.generation;
    let link = s.sync_run.link;
    if fetch != Fetch::Nothing {
        s.owed_sync.cancel();
        if let Some(old) = s.sync_task.take() {
            old.abort();
        }
        // The retry of an earlier failure is this one.
        if let Some(timer) = s.sync_retry.take() {
            timer.abort();
        }
    }
    let task = match fetch {
        Fetch::Nothing => return Task::none(),
        Fetch::Initial => {
            s.threads.sync_started(&s.workspace);
            s.workspace.note_sync_started();
            let known = s.workspace.user_id().map(str::to_owned);
            s.drive_sync(|d| d.load_started(known.as_deref()));
            Task::perform(
                async move {
                    sync::initial_load_over(&rest, known.as_deref())
                        .await
                        .map(Box::new)
                        .map_err(Failure::from)
                },
                move |r| Message::InitialLoaded(sid.clone(), epoch, link, r),
            )
        }
        Fetch::Delta(since) => {
            s.threads.sync_started(&s.workspace);
            let rooms = driver::room_marks(&mut s.workspace, s.rooms.keys().map(String::as_str));
            let since = SyncSince::of(&s.workspace, since);
            let watches = s.rooms.values().filter_map(RoomView::watch_pending);
            let ready = driver::watches_ready(watches.collect());
            Task::perform(
                async move {
                    let (delta, rooms) = driver::fetch_resync(&rest, since, rooms, ready).await;
                    let delta = delta.map(Box::new).map_err(Failure::from);
                    let rooms = rooms
                        .into_iter()
                        .map(|r| r.map_err(Failure::from))
                        .collect::<Vec<_>>();
                    (delta, rooms)
                },
                move |(d, r)| Message::Resynced(sid.clone(), epoch, link, d, r),
            )
        }
    };
    let (task, handle) = task.abortable();
    s.sync_task = Some(handle);
    task
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use rocketchat::session::ConnectionState as Rc;

    use super::*;

    fn reconnecting(secs: u64) -> Rc {
        Rc::Reconnecting {
            attempt: 4,
            retry_in: Duration::from_secs(secs),
            reason: "connection refused".into(),
            failure: None,
        }
    }

    fn tell(app: &mut App, sid: &ServerId, c: Rc) {
        let ev = SessionEvent::Connection(c);
        let _ = app.on_server_event(sid.clone(), ServerEvent::Event(Box::new(ev)));
    }

    /// A focused window starts a waiting session at once, when the wait is a
    /// long one, and an account's at most once in 10 s. (No session here: a
    /// new start is a new generation. A running session's wait is read from
    /// its own state by the same `retry_wait`.)
    #[tokio::test]
    async fn focus_ends_a_long_wait_once_in_ten_seconds() {
        let (mut app, sid) = crate::app::rooms::tests::app();
        let generation = |app: &App| app.servers[&sid].generation;
        let t0 = Instant::now();
        let at = |secs| t0 + Duration::from_secs(secs);
        let start = generation(&app);

        app.retry_waiting(at(0));
        assert_eq!(generation(&app), start, "nothing waits");
        tell(&mut app, &sid, reconnecting(2));
        app.retry_waiting(at(0));
        assert_eq!(generation(&app), start, "a short wait");
        tell(&mut app, &sid, reconnecting(16));
        app.retry_waiting(at(0));
        assert_eq!(generation(&app), start + 1);
        app.retry_waiting(at(1));
        assert_eq!(generation(&app), start + 1, "tried already");
        tell(&mut app, &sid, reconnecting(16));
        app.retry_waiting(at(9));
        assert_eq!(generation(&app), start + 1, "inside the interval");
        app.retry_waiting(at(10));
        assert_eq!(generation(&app), start + 2);

        tell(&mut app, &sid, reconnecting(16));
        tell(&mut app, &sid, Rc::Connecting);
        app.retry_waiting(at(60));
        assert_eq!(generation(&app), start + 2, "a try runs");

        // Only the window that gets the focus.
        tell(&mut app, &sid, reconnecting(16));
        app.servers.get_mut(&sid).unwrap().focus_retry = None;
        let _ = app.update(Message::WindowFocused(false));
        assert_eq!(generation(&app), start + 2);
        let _ = app.update(Message::WindowFocused(true));
        assert_eq!(generation(&app), start + 3);
    }

    /// The pictures the network failed are asked for again once connected.
    #[tokio::test]
    async fn a_reconnect_asks_for_failed_pictures() {
        let (mut app, sid) = crate::app::rooms::tests::app();
        let asks = |app: &mut App, url: &str| {
            app.images.get(&sid, url);
            app.images
                .take_wanted(|_| true)
                .iter()
                .any(|r| r.url == url)
        };
        // Refused by where the server was thought to be, as before a session.
        for (url, failed) in [
            (
                "http://localhost:3999/file-upload/f1/a.png",
                rocketchat::Error::Timeout("x"),
            ),
            ("http://nas.test/a.png", rocketchat::Error::Destination),
        ] {
            assert!(asks(&mut app, url));
            app.images.finish(&sid, 0, url.into(), Err(failed.into()));
            tell(&mut app, &sid, reconnecting(1));
            assert!(!asks(&mut app, url));
            tell(&mut app, &sid, Rc::Connected);
            assert!(asks(&mut app, url));
        }
    }

    /// `/me` refused for asking too often holds the first load back only
    /// until the saved user is known: read before the session, while the load
    /// runs, or while its retry waits. The load that failed runs again at
    /// once, once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_saved_user_ends_the_wait_of_a_limited_load() {
        use crate::app::answers::tests::{app_of, live_session, mock_rc};
        use crate::cache::{Caches, Msg};
        use futures::StreamExt;
        use mock_rc::{MockRc, Reply, TOKEN, UID, WAIT};
        use rustket_core::cache::{CacheHandle, server_dir};
        use tokio::sync::mpsc;

        fn run(tx: &mpsc::UnboundedSender<Message>, task: Task<Message>) {
            let Some(mut s) = iced_runtime::task::into_stream(task) else {
                return;
            };
            let tx = tx.clone();
            tokio::spawn(async move {
                while let Some(a) = s.next().await {
                    if let iced_runtime::Action::Output(m) = a {
                        let _ = tx.send(m);
                    }
                }
            });
        }
        async fn until(
            app: &mut App,
            (tx, rx): &mut (
                mpsc::UnboundedSender<Message>,
                mpsc::UnboundedReceiver<Message>,
            ),
            what: &str,
            ok: impl Fn(&App) -> bool,
        ) {
            let end = tokio::time::Instant::now() + WAIT;
            while !ok(app) {
                let m = tokio::time::timeout_at(end, rx.recv()).await;
                let m = m.unwrap_or_else(|_| panic!("timed out: {what}"));
                run(tx, app.update(m.unwrap()));
            }
        }

        for known in ["before the session", "while it runs", "while it waits"] {
            let mock = MockRc::start();
            let (session, _runner) = live_session(&mock).await;
            mock.route("GET", "/api/v1/me", Reply::rate_limited(600_000));
            let tmp = tempfile::tempdir().unwrap();
            let (mut app, sid) = app_of(tmp.path(), &mock.url(), UID, TOKEN);
            // The app asks for its saved data; the test brings it.
            let base = tmp.path().join("offline");
            app.offline = Caches::new(Some(base.clone()));
            let _ = app.update(Message::Noop);
            let opened = CacheHandle::open(server_dir(&base, &sid), UID.into(), None).await;
            let mut opened = opened.unwrap();
            opened.state.me = Some(rocketchat::models::User {
                id: UID.into(),
                ..Default::default()
            });
            let saved = Msg::Opened(sid.clone(), UID.into(), Box::new(Ok(opened)));
            let saved = Message::Cache(saved);
            let s = app.servers.get_mut(&sid).unwrap();
            s.session = Some(session);
            let ready = ServerEvent::Event(Box::new(SessionEvent::ReadyWithoutUser));
            let ready = Message::Server(sid.clone(), s.generation, ready.into());

            let mut link = mpsc::unbounded_channel();
            let mut timer = None;
            if known == "before the session" {
                run(&link.0, app.update(saved));
                run(&link.0, app.update(ready));
            } else {
                run(&link.0, app.update(ready));
                assert!(app.servers[&sid].syncing);
                if known == "while it waits" {
                    let failed = |app: &App| app.servers[&sid].sync_error.is_some();
                    until(&mut app, &mut link, "the load fails", failed).await;
                    assert!(!app.servers[&sid].syncing);
                    timer = app.servers[&sid].sync_retry.clone();
                    assert!(timer.is_some());
                }
                assert_eq!(app.servers[&sid].workspace.user_id(), None);
                run(&link.0, app.update(saved));
            }
            assert_eq!(app.servers[&sid].workspace.user_id(), Some(UID));
            let loaded = |app: &App| {
                let s = &app.servers[&sid];
                s.workspace.last_sync().is_some() && !s.syncing
            };
            until(&mut app, &mut link, known, loaded).await;
            let s = &app.servers[&sid];
            assert!(!s.workspace.from_cache() && s.sync_error.is_none());
            assert!(s.workspace.me_unconfirmed());
            assert!(timer.is_none_or(|t| t.is_aborted()), "it would run again");
            let tries = if known == "before the session" { 1 } else { 2 };
            let loads = mock.requests_to("GET", "/api/v1/rooms.get");
            assert_eq!(loads.len(), tries, "{known}");
        }
    }
}
