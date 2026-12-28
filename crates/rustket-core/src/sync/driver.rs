//! When a server's initial load or resync runs, and what follows a finished
//! one ([`SyncDriver`]); the fetch and apply steps around it.

use std::fmt::Display;
use std::time::Duration;

use rocketchat::{RcDate, RestClient, spread};
use tokio::sync::watch;

use super::{DeltaData, InitialData, OPTIONAL_WAIT, RoomSync, SyncSince, delta_beside, sync_room};
use crate::Workspace;

/// The sync state of one server session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncDriver {
    pub syncing: bool,
    /// A resync was requested while a sync was running: run once more after it.
    pub pending: bool,
    /// Consecutive failed syncs (backoff).
    pub attempt: u32,
    pub run: Run,
}

/// The sync that runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Run {
    /// It is the full load.
    pub full: bool,
    /// Number of syncs given up for a new connection so far. A result
    /// carries the number its sync started under: that of another one is
    /// dropped ([`SyncDriver::is_current`]).
    pub link: u64,
    /// Syncs given up since one last finished.
    given_up: u32,
    /// The full load that runs began without a known user, or the one that
    /// waits for its retry did and was rate limited
    /// ([`SyncDriver::user_came`]).
    without_user: bool,
}

/// Syncs given up one after the other for new connections. The next one runs
/// to its end: where only the realtime connection breaks, again and again, a
/// slow sync must arrive some time.
const MAX_GIVEN_UP: u32 = 3;

/// What to fetch now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fetch {
    Nothing,
    Initial,
    Delta(RcDate),
}

/// What follows a finished sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum After {
    Idle,
    Resync,
    SignOut,
    Retry { attempt: u32, delay: Duration },
}

impl SyncDriver {
    /// `Ready`: always a full load. Coalesced while a sync runs (a sync then
    /// runs once more when it finishes).
    pub fn load(&mut self, has_session: bool) -> Fetch {
        if self.syncing {
            self.pending = true;
            return Fetch::Nothing;
        }
        if !has_session {
            return Fetch::Nothing;
        }
        self.syncing = true;
        self.run.full = true;
        Fetch::Initial
    }

    /// Delta sync (initial load when nothing was loaded yet); coalesced while
    /// a sync runs.
    pub fn resync(&mut self, last_sync: Option<RcDate>, has_session: bool) -> Fetch {
        if self.syncing {
            self.pending = true;
            return Fetch::Nothing;
        }
        let Some(since) = last_sync else {
            return self.load(has_session);
        };
        if !has_session {
            return Fetch::Nothing;
        }
        self.syncing = true;
        self.run.full = false;
        Fetch::Delta(since)
    }

    /// The connection was made anew. A sync still running from before asks on
    /// a connection that may be dead, and hangs there until its requests time
    /// out: it is given up and a new one, of the same kind and from the same
    /// `last_sync`, takes its place. When it was, [`Self::is_current`] is
    /// `false` for its number: the caller aborts it.
    pub fn reconnected(&mut self, last_sync: Option<RcDate>, has_session: bool) -> Fetch {
        if !self.syncing || !has_session || self.run.given_up >= MAX_GIVEN_UP {
            return self.resync(last_sync, has_session);
        }
        self.syncing = false;
        self.pending = false;
        self.run.link += 1;
        self.run.given_up += 1;
        if self.run.full {
            self.load(has_session)
        } else {
            self.resync(last_sync, has_session)
        }
    }

    /// The full load starts, over the user known now, if any (the `known` of
    /// `sync::initial_load_over`).
    pub fn load_started(&mut self, known: Option<&str>) {
        self.run.without_user = known.is_none();
    }

    /// Whether the load runs again at once, not after its wait: it failed on
    /// a rate limit, which over a known user holds no load back, and began
    /// without one while `known` is one now. Once for such a load. To ask
    /// after a failed sync and when the saved user became known.
    pub fn user_came(&mut self, known: Option<&str>) -> bool {
        let again = !self.syncing && self.run.without_user && known.is_some();
        if again {
            self.run.without_user = false;
        }
        again
    }

    /// Whether the result of a sync started under `link` ([`Run::link`]) is
    /// that of the one running, not of one given up.
    pub fn is_current(&self, link: u64) -> bool {
        self.run.link == link
    }

    /// Common tail of a finished sync: retry on failure, run a pending resync.
    /// Only the server's own word that the token is dead signs out; any other
    /// 401 (a proxy's, a captive portal's) is a failure like the others.
    pub fn finished(&mut self, error: Option<&rocketchat::Error>) -> After {
        self.finished_with(error, spread::roll())
    }

    /// [`Self::finished`] with the `roll` of the retry's spread ([`spread`]).
    fn finished_with(&mut self, error: Option<&rocketchat::Error>, roll: f64) -> After {
        self.syncing = false;
        self.run.without_user &=
            self.run.full && matches!(error, Some(rocketchat::Error::RateLimited { .. }));
        self.run.full = false;
        self.run.given_up = 0;
        match error {
            None => {
                self.attempt = 0;
                if std::mem::take(&mut self.pending) {
                    After::Resync
                } else {
                    After::Idle
                }
            }
            Some(e) if e.is_not_logged_in() => After::SignOut,
            Some(e) => {
                self.pending = false;
                self.attempt = self.attempt.saturating_add(1);
                After::Retry {
                    attempt: self.attempt,
                    delay: retry_delay(self.attempt, e, roll),
                }
            }
        }
    }

    /// The session generation changed: a dropped stale result never reaches
    /// [`Self::finished`].
    pub fn restart(&mut self) {
        *self = Self::default();
    }
}

/// The longest wait of a try that a rate limiter of the server names: it is
/// reckoned from two clocks, and one that is wrong must not leave the app
/// empty for long.
const LIMIT_WAIT_MAX: Duration = Duration::from_secs(120);

/// Delay before the retry of a sync, or of a session's start, that failed with
/// `error` for the `attempt`th time: [`backoff`], or
/// the longer wait a rate limiter of the server named (at most
/// [`LIMIT_WAIT_MAX`]), and the spread of `roll`.
pub(crate) fn retry_delay(attempt: u32, error: &rocketchat::Error, roll: f64) -> Duration {
    let backoff = backoff(attempt);
    match error {
        rocketchat::Error::RateLimited {
            retry_after: Some(after),
            ..
        } => spread::after_limit((*after).min(LIMIT_WAIT_MAX).max(backoff), roll),
        _ => spread::widen(backoff, roll),
    }
}

/// Delay before retrying after `attempt` consecutive failures, without the
/// spread.
pub fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(2u64.saturating_pow(attempt.clamp(1, 6)).min(60))
}

/// The open rooms whose timeline has a catch-up time
/// (`Timeline::last_updated_at`), with it: the rooms a resync brings up to
/// date with [`sync_room`]. Call it when the resync starts: the workspace
/// notes when the times were read, so that [`apply_resync`] ends the rooms'
/// catch-ups only when no events can have been missed since.
pub fn room_marks<'a>(
    ws: &mut Workspace,
    open: impl IntoIterator<Item = &'a str>,
) -> Vec<(String, RcDate)> {
    ws.note_sync_started();
    ws.note_room_marks_read();
    open.into_iter()
        .filter_map(|rid| Some((rid.to_owned(), ws.timeline(rid)?.last_updated_at()?)))
        .collect()
}

/// How long a resync's room syncs wait for the open rooms' watches.
const WATCH_WAIT: Duration = Duration::from_secs(2);

/// The `rooms_ready` of [`fetch_resync`]: over once every watch being
/// obtained was answered, at most after 2 s; at once when none is. The
/// sender of each of `answered` goes with the answer.
pub fn watches_ready(
    answered: Vec<watch::Receiver<()>>,
) -> impl Future<Output = ()> + Send + 'static {
    let all = futures::future::join_all(
        answered
            .into_iter()
            .map(|mut w| async move { while w.changed().await.is_ok() {} }),
    );
    async move {
        let _ = tokio::time::timeout(WATCH_WAIT, all).await;
    }
}

/// The delta since `since` ([`SyncSince::of`]) and, at the same time, the
/// room syncs of `rooms`, which start once `rooms_ready` is over (the room
/// watches a caller wants to be up first, so that a deletion is in one of
/// the two; bounded by the caller). Read the rooms' times ([`room_marks`])
/// before. Optional parts of the delta are waited for at most
/// [`OPTIONAL_WAIT`] once everything else is in.
pub async fn fetch_resync(
    rest: &RestClient,
    since: impl Into<SyncSince>,
    rooms: Vec<(String, RcDate)>,
    rooms_ready: impl Future<Output = ()>,
) -> (
    rocketchat::Result<DeltaData>,
    Vec<rocketchat::Result<RoomSync>>,
) {
    fetch_resync_within(rest, since.into(), rooms, rooms_ready, OPTIONAL_WAIT).await
}

pub(super) async fn fetch_resync_within(
    rest: &RestClient,
    since: SyncSince,
    rooms: Vec<(String, RcDate)>,
    rooms_ready: impl Future<Output = ()>,
    wait: Duration,
) -> (
    rocketchat::Result<DeltaData>,
    Vec<rocketchat::Result<RoomSync>>,
) {
    let rooms = async {
        if rooms.is_empty() {
            return Vec::new();
        }
        rooms_ready.await;
        futures::future::join_all(rooms.iter().map(|(rid, ts)| sync_room(rest, rid, *ts))).await
    };
    delta_beside(rest, since, wait, rooms).await
}

/// Applies a resync: the delta if it arrived, and every room sync that did
/// (also when the delta failed). Returns the delta's error. A room sync moves
/// its room's catch-up time to what it brought and ends the room's catch-up
/// unless events may have been missed after [`room_marks`] read the times; a
/// room whose sync failed keeps its time for the next resync.
pub fn apply_resync<E: Display>(
    ws: &mut Workspace,
    delta: Result<DeltaData, E>,
    rooms: Vec<Result<RoomSync, E>>,
) -> Option<E> {
    let error = match delta {
        Ok(d) => {
            ws.apply_delta(d);
            ws.note_sync_arrived();
            None
        }
        Err(e) => Some(e),
    };
    for r in rooms {
        match r {
            Ok(rs) => ws.apply_resync_room(rs),
            Err(e) => tracing::warn!(error = %e, "room sync failed"),
        }
    }
    error
}

/// After a resync whose delta arrived ([`apply_resync`] returned `None`):
/// resets the open rooms of `open` it left catching up with no further
/// resync to come (their room sync failed, or their first page was in flight
/// from before the resync), so that their first page is loaded again (the
/// desktop's `on_reconnect`). Returns them.
pub fn reset_left_behind<'a>(
    ws: &mut Workspace,
    open: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let left: Vec<String> = open
        .into_iter()
        .filter(|rid| ws.left_behind(rid))
        .map(str::to_owned)
        .collect();
    for rid in &left {
        ws.reset_room_timelines(rid);
    }
    left
}

/// Applies a successful initial load; its warnings are logged.
pub fn apply_initial_load(ws: &mut Workspace, data: InitialData) {
    for w in &data.warnings {
        tracing::warn!(what = w.what, error = %w.error, "initial load warning");
    }
    // Realtime events received while the snapshot loaded are kept: the
    // workspace merges by `_updatedAt` and drops only older entries.
    ws.apply_initial(data);
    ws.note_sync_arrived();
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::sync::SyncWarning;
    use crate::test_util::{me, msg, ts};

    fn timeout() -> rocketchat::Error {
        rocketchat::Error::Timeout("test")
    }

    /// A load that began without a user and was rate limited runs again at
    /// once when one is known, whichever comes first, and only once.
    #[test]
    fn a_limited_load_runs_again_once_the_user_is_known() {
        let limited = rocketchat::Error::RateLimited {
            retry_after: Some(Duration::from_secs(600)),
            message: None,
        };
        let failed = |known: Option<&str>, e: &rocketchat::Error| {
            let mut d = SyncDriver::default();
            assert_eq!(d.load(true), Fetch::Initial);
            d.load_started(known);
            assert!(!d.user_came(Some("u1")), "it runs");
            assert!(matches!(d.finished(Some(e)), After::Retry { .. }));
            d
        };
        let mut d = failed(None, &limited);
        assert!(!d.user_came(None));
        assert!(d.user_came(Some("u1")));
        assert!(!d.user_came(Some("u1")));
        // Limited again, now over the user.
        assert_eq!(d.resync(None, true), Fetch::Initial);
        d.load_started(Some("u1"));
        d.finished(Some(&limited));
        assert!(!d.user_came(Some("u1")));

        assert!(!failed(Some("u1"), &limited).user_came(Some("u1")));
        assert!(!failed(None, &timeout()).user_came(Some("u1")));
        let mut d = SyncDriver::default();
        d.load(true);
        d.load_started(None);
        d.finished(None);
        assert!(!d.user_came(Some("u1")));
    }

    /// Rocket.Chat's own answer to a dead token.
    fn unauthorized() -> rocketchat::Error {
        rocketchat::Error::Unauthorized {
            message: Some("You must be logged in to do this.".into()),
            code: None,
        }
    }

    fn driver(syncing: bool, pending: bool, attempt: u32) -> SyncDriver {
        SyncDriver {
            syncing,
            pending,
            attempt,
            ..SyncDriver::default()
        }
    }

    /// [`driver`] with the full load running.
    fn loading(pending: bool, attempt: u32) -> SyncDriver {
        let mut d = driver(true, pending, attempt);
        d.run.full = true;
        d
    }

    #[test]
    fn sync_backoff_grows_and_caps() {
        assert_eq!(backoff(1), Duration::from_secs(2));
        assert_eq!(backoff(2), Duration::from_secs(4));
        assert_eq!(backoff(30), Duration::from_secs(60));
    }

    #[test]
    fn backoff_table() {
        let secs: Vec<u64> = (0..=8).map(|a| backoff(a).as_secs()).collect();
        assert_eq!(secs, [2, 2, 4, 8, 16, 32, 60, 60, 60]);
        assert_eq!(backoff(u32::MAX), Duration::from_secs(60));
    }

    #[test]
    fn scripted_ready_resync_failure_sequence() {
        let mut d = SyncDriver::default();
        assert_eq!(d.load(true), Fetch::Initial);
        assert_eq!(d, loading(false, 0));
        // A resync and a second `Ready` while the load runs: one more run.
        assert_eq!(d.resync(Some(ts(1000)), true), Fetch::Nothing);
        assert_eq!(d.load(true), Fetch::Nothing);
        assert_eq!(d, loading(true, 0));
        assert_eq!(d.finished(None), After::Resync);
        assert_eq!(d, driver(false, false, 0));
        assert_eq!(d.resync(Some(ts(1000)), true), Fetch::Delta(ts(1000)));
        assert_eq!(d, driver(true, false, 0));
        assert_eq!(
            d.finished_with(Some(&timeout()), 0.0),
            After::Retry {
                attempt: 1,
                delay: Duration::from_secs(2)
            }
        );
        assert_eq!(d, driver(false, false, 1));
        // The retry (`RetrySync` → resync) fails again, then succeeds.
        assert_eq!(d.resync(Some(ts(1000)), true), Fetch::Delta(ts(1000)));
        assert_eq!(
            d.finished_with(Some(&timeout()), 0.0),
            After::Retry {
                attempt: 2,
                delay: Duration::from_secs(4)
            }
        );
        assert_eq!(d.resync(Some(ts(1000)), true), Fetch::Delta(ts(1000)));
        assert_eq!(d.finished(None), After::Idle);
        assert_eq!(d, SyncDriver::default());
    }

    #[test]
    fn failure_drops_pending() {
        let mut d = SyncDriver::default();
        assert_eq!(d.load(true), Fetch::Initial);
        assert_eq!(d.resync(Some(ts(1000)), true), Fetch::Nothing);
        assert!(d.pending);
        assert_eq!(
            d.finished_with(Some(&timeout()), 0.0),
            After::Retry {
                attempt: 1,
                delay: Duration::from_secs(2)
            }
        );
        assert_eq!(d, driver(false, false, 1));
        // Certificate errors are retried here, not signed out.
        let cert = rocketchat::Error::Certificate {
            host: None,
            reason: String::new(),
        };
        d.syncing = true;
        assert!(matches!(
            d.finished(Some(&cert)),
            After::Retry { attempt: 2, .. }
        ));
    }

    #[test]
    fn unauthorized_keeps_attempt_and_pending() {
        let mut d = driver(true, true, 3);
        assert_eq!(d.finished(Some(&unauthorized())), After::SignOut);
        assert_eq!(d, driver(false, true, 3));
    }

    /// The 401 of a proxy or a captive portal says nothing of the token.
    #[test]
    fn anothers_401_does_not_sign_out() {
        for message in [None, Some("<html>Sign in to the network</html>".into())] {
            let e = rocketchat::Error::Unauthorized {
                message,
                code: None,
            };
            let after = driver(true, false, 0).finished(Some(&e));
            assert!(
                matches!(after, After::Retry { attempt: 1, .. }),
                "{after:?}"
            );
        }
    }

    /// A sync refused for asking too often waits for the time the server
    /// names and up to 3 s more, never less than without one.
    #[test]
    fn a_rate_limited_sync_waits_as_long_as_the_server_says() {
        let secs = Duration::from_secs;
        let limited = |after: Option<u64>| rocketchat::Error::RateLimited {
            retry_after: after.map(secs),
            message: None,
        };
        let delay = |failed: u32, e: &rocketchat::Error, roll| match driver(true, false, failed)
            .finished_with(Some(e), roll)
        {
            After::Retry { delay, .. } => delay,
            other => panic!("{other:?}"),
        };
        for (roll, more) in [(0.0, 0), (1.0, 3)] {
            assert_eq!(delay(0, &limited(Some(45)), roll), secs(45 + more));
            // Named shorter than the usual wait, or too long to be true.
            assert_eq!(delay(4, &limited(Some(1)), roll), secs(32 + more));
            assert_eq!(delay(0, &limited(Some(0)), roll), secs(2 + more));
            let days = delay(0, &limited(Some(864_000)), roll);
            assert_eq!(days, secs(120 + more));
            // Without a time: as any other failure.
            assert_eq!(delay(4, &limited(None), roll), secs(32 + more));
        }
        assert_eq!(delay(0, &limited(None), 1.0), secs(3));
        assert_eq!(delay(0, &timeout(), 1.0), secs(3));
        // The real spread stays within the bounds.
        for _ in 0..200 {
            let mut d = driver(true, false, 0);
            let After::Retry { delay, .. } = d.finished(Some(&limited(Some(45)))) else {
                panic!("no retry");
            };
            assert!((secs(45)..=secs(48)).contains(&delay), "{delay:?}");
        }
    }

    #[test]
    fn no_session_changes_nothing() {
        for start in [SyncDriver::default(), driver(false, false, 4)] {
            let mut d = start;
            assert_eq!(d.load(false), Fetch::Nothing);
            assert_eq!(d.resync(Some(ts(1000)), false), Fetch::Nothing);
            assert_eq!(d.resync(None, false), Fetch::Nothing);
            assert_eq!(d, start);
        }
    }

    #[test]
    fn syncing_without_session_still_coalesces() {
        let mut d = driver(true, false, 2);
        assert_eq!(d.load(false), Fetch::Nothing);
        assert_eq!(d, driver(true, true, 2));
        let mut d = driver(true, false, 2);
        assert_eq!(d.resync(Some(ts(1000)), false), Fetch::Nothing);
        assert_eq!(d, driver(true, true, 2));
        let mut d = driver(true, false, 2);
        assert_eq!(d.resync(None, false), Fetch::Nothing);
        assert_eq!(d, driver(true, true, 2));
    }

    #[test]
    fn resync_without_last_sync_loads() {
        let mut d = driver(false, false, 1);
        assert_eq!(d.resync(None, true), Fetch::Initial);
        assert_eq!(d, loading(false, 1));
    }

    /// A new connection gives the running sync up: the next one asks from
    /// the same time at once, and only its result counts.
    #[test]
    fn a_new_connection_gives_the_running_sync_up() {
        let since = Some(ts(1000));
        let mut d = SyncDriver::default();
        assert_eq!(d.resync(since, true), Fetch::Delta(ts(1000)));
        let first = d.run.link;
        assert_eq!(d.resync(since, true), Fetch::Nothing, "another sign");
        assert!(d.is_current(first) && d.pending);
        assert_eq!(d.reconnected(since, true), Fetch::Delta(ts(1000)));
        assert!(!d.is_current(first));
        assert!(d.syncing && !d.pending, "one sync runs, none waits");
        assert_eq!(d.finished(None), After::Idle);
        // Nothing runs: as a resync.
        let link = d.run.link;
        assert_eq!(d.reconnected(since, true), Fetch::Delta(ts(1000)));
        assert!(d.is_current(link));
        // Without a session there is nothing to start in its place.
        assert_eq!(d.reconnected(since, false), Fetch::Nothing);
        assert!(d.is_current(link) && d.pending);
    }

    /// A full load given up is a full load again, also where a delta could be
    /// asked.
    #[test]
    fn a_full_load_given_up_stays_one() {
        let mut d = SyncDriver::default();
        assert_eq!(d.load(true), Fetch::Initial);
        assert_eq!(d.reconnected(Some(ts(1000)), true), Fetch::Initial);
        assert_eq!(d.finished(None), After::Idle);
        assert_eq!(d.resync(Some(ts(1000)), true), Fetch::Delta(ts(1000)));
    }

    /// A connection that breaks sooner than a sync takes does not keep it
    /// from ever arriving.
    #[test]
    fn syncs_are_not_given_up_for_ever() {
        let since = Some(ts(1000));
        let mut d = SyncDriver::default();
        assert_eq!(d.resync(since, true), Fetch::Delta(ts(1000)));
        for _ in 0..MAX_GIVEN_UP {
            assert_eq!(d.reconnected(since, true), Fetch::Delta(ts(1000)));
        }
        let link = d.run.link;
        assert_eq!(d.reconnected(since, true), Fetch::Nothing);
        assert!(d.is_current(link) && d.pending);
        assert_eq!(d.finished(None), After::Resync);
        assert_eq!(d.resync(since, true), Fetch::Delta(ts(1000)));
        assert_eq!(d.reconnected(since, true), Fetch::Delta(ts(1000)));
    }

    #[test]
    fn restart_forgets_everything() {
        let mut d = driver(true, true, 5);
        d.restart();
        assert_eq!(d, SyncDriver::default());
    }

    #[test]
    fn apply_resync_applies_rooms_when_the_delta_failed() {
        let mut ws = Workspace::new();
        ws.open_room("r1");
        ws.open_room("r2");
        let rooms = vec![
            Ok(RoomSync {
                rid: "r1".into(),
                updated: vec![msg("m1", "r1", 1000, "u1")],
                ..Default::default()
            }),
            Err("room down"),
            Ok(RoomSync {
                rid: "r2".into(),
                updated: vec![msg("m2", "r2", 2000, "u1")],
                ..Default::default()
            }),
        ];
        let error = apply_resync(&mut ws, Err("delta down"), rooms);
        assert_eq!(error, Some("delta down"));
        assert!(ws.timeline("r1").unwrap().contains("m1"));
        assert!(ws.timeline("r2").unwrap().contains("m2"));
        assert_eq!(ws.last_sync(), None);
    }

    #[test]
    fn apply_resync_applies_the_delta() {
        let mut ws = Workspace::new();
        let delta = DeltaData {
            next_since: Some(ts(5000)),
            ..Default::default()
        };
        assert_eq!(apply_resync::<&str>(&mut ws, Ok(delta), Vec::new()), None);
        assert_eq!(ws.last_sync(), Some(ts(5000)));
    }

    #[test]
    fn room_marks_skip_rooms_without_timeline() {
        let mut ws = Workspace::new();
        ws.open_room("r1");
        ws.open_room("r2");
        ws.apply_stream_message(msg("m1", "r1", 3000, "u1"));
        // r2: open but nothing loaded; r3: no timeline at all.
        let marks = room_marks(&mut ws, ["r1", "r2", "r3"]);
        assert_eq!(marks, vec![("r1".to_owned(), ts(3000))]);
    }

    // --- the catch-up time of a room after events were missed -----------------
    //
    // An open room "r1" holds its first page up to 100 s. While events are
    // missed, bob writes "gap" at 200 s; something newer (300 s) then reaches
    // the timeline before the room's catch-up reads its time. The room sync
    // must still ask for "gap" (`chat.syncMessages` returns `_updatedAt` and
    // `_deletedAt` strictly after `lastUpdate`, so an edit or a deletion at
    // 200 s is the same case).

    const GAP: i64 = 200_000;

    /// The room "r1", open, with its first page (m1 to m5, up to 100 s).
    fn room_with_first_page() -> Workspace {
        use rocketchat::models::RoomType;
        let mut ws = Workspace::new();
        ws.apply_subscription(
            crate::Change::Inserted,
            crate::test_util::sub("r1", "r1", RoomType::Channel),
        );
        ws.open_room("r1");
        let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
        let page = (1..=5)
            .rev()
            .map(|i| msg(&format!("m{i}"), "r1", 75_000 + i * 5_000, "bob"))
            .collect();
        assert!(ws.finish_load_older_ticket("r1", ticket, cursor, Ok(page)));
        assert_eq!(ws.timeline("r1").unwrap().len(), 5);
        ws
    }

    fn event(ws: &mut Workspace, ev: rocketchat::SessionEvent) -> crate::session::Followup {
        crate::session::apply_event(ws, &ev)
    }

    fn connection_lost(ws: &mut Workspace) {
        event(
            ws,
            rocketchat::SessionEvent::Connection(
                rocketchat::session::ConnectionState::Reconnecting {
                    attempt: 1,
                    retry_in: Duration::from_millis(500),
                    reason: "connection reset".into(),
                    failure: None,
                },
            ),
        );
    }

    fn connected(ws: &mut Workspace) {
        event(
            ws,
            rocketchat::SessionEvent::Connection(rocketchat::session::ConnectionState::Connected),
        );
    }

    fn resync(ws: &mut Workspace, reason: rocketchat::session::ResyncReason) {
        let reconnected = reason == rocketchat::session::ResyncReason::Reconnected;
        assert_eq!(
            event(
                ws,
                rocketchat::SessionEvent::Resync {
                    reason,
                    complete: true
                }
            ),
            crate::session::Followup::Resync { reconnected }
        );
    }

    /// A `__my_messages__` event of bob's message `id` at `ms`.
    fn live(ws: &mut Workspace, id: &str, ms: i64) {
        event(
            ws,
            rocketchat::SessionEvent::Message {
                message: Box::new(msg(id, "r1", ms, "bob")),
                room_participant: true,
            },
        );
        assert!(ws.timeline("r1").unwrap().contains(id));
    }

    /// The `lastUpdate` the room sync of "r1" sends, as `sync::sync_room`
    /// derives it from the room's time in `room_marks`.
    fn asked_after(ws: &mut Workspace) -> RcDate {
        let marks = room_marks(ws, ["r1"]);
        assert_eq!(marks.len(), 1, "r1 is in the room syncs");
        RcDate(marks[0].1.0 - crate::sync::SAFETY_MARGIN)
    }

    fn assert_gap_asked(ws: &mut Workspace) {
        let asked = asked_after(ws);
        assert!(
            asked < ts(GAP),
            "the room sync asks for changes after {} ms: the outage's message at {GAP} ms is \
             never fetched",
            asked.timestamp_millis()
        );
    }

    /// A live message on the renewed `__my_messages__` before the session's
    /// `Resync { Reconnected }` (which waits until every subscription is
    /// renewed, up to 15 s): the room sync then asks only from that message
    /// on.
    #[test]
    fn resync_gap_live_message_before_the_resync() {
        let mut ws = room_with_first_page();
        connection_lost(&mut ws);
        connected(&mut ws);
        live(&mut ws, "live", 300_000);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        assert_gap_asked(&mut ws);
    }

    /// The user's own message sent over REST while the session is down (sends
    /// go out while it reconnects): its `chat.sendMessage` echo moves the
    /// room's time past the outage.
    #[test]
    fn resync_gap_own_message_sent_during_the_outage() {
        let mut ws = room_with_first_page();
        connection_lost(&mut ws);
        ws.apply_message(msg("mine", "r1", 300_000, "me"));
        connected(&mut ws);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        assert_gap_asked(&mut ws);
    }

    /// An older page loaded over REST while the session is down holds an old
    /// message changed during the outage (a reaction, an edit, a thread
    /// reply to it): its `_updatedAt` moves the room's time past the outage.
    #[test]
    fn resync_gap_older_page_loaded_during_the_outage() {
        let mut ws = room_with_first_page();
        connection_lost(&mut ws);
        let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
        let mut reacted = msg("m0", "r1", 10_000, "bob");
        reacted.updated_at = Some(ts(300_000));
        assert!(ws.finish_load_older_ticket("r1", ticket, cursor, Ok(vec![reacted])));
        assert!(ws.timeline("r1").unwrap().contains("m0"));
        connected(&mut ws);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        assert_gap_asked(&mut ws);
    }

    /// `__my_messages__` stopped by the server (rate limited) while the socket
    /// stays up, restored while another stream is still down: live messages
    /// flow again before `Resync { StreamsRestored }`.
    #[test]
    fn resync_gap_live_message_while_a_stream_is_still_down() {
        let mut ws = room_with_first_page();
        let degraded = |streams: &[&str]| rocketchat::SessionEvent::Degraded {
            streams: streams.iter().map(|s| (*s).to_owned()).collect(),
        };
        event(
            &mut ws,
            degraded(&[
                "stream-notify-user:me/notification",
                "stream-room-messages:__my_messages__",
            ]),
        );
        event(&mut ws, degraded(&["stream-notify-user:me/notification"]));
        live(&mut ws, "live", 300_000);
        event(&mut ws, degraded(&[]));
        resync(&mut ws, rocketchat::session::ResyncReason::StreamsRestored);
        assert_gap_asked(&mut ws);
    }

    /// Two outages in a row: the resync of the second waits while the first
    /// runs (`SyncDriver::pending`) and reads the rooms' times only when the
    /// first is applied, after live messages of the second connection. The
    /// first resync's room sync was answered before "gap" was written.
    #[test]
    fn resync_gap_coalesced_resync_after_a_second_outage() {
        let mut ws = room_with_first_page();
        let mut d = SyncDriver::default();
        connection_lost(&mut ws);
        connected(&mut ws);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        assert_eq!(d.resync(Some(ts(1)), true), Fetch::Delta(ts(1)));
        let first = room_marks(&mut ws, ["r1"]);
        assert_eq!(first, vec![("r1".to_owned(), ts(100_000))]);
        // The second outage, while the first resync runs.
        connection_lost(&mut ws);
        connected(&mut ws);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        assert_eq!(d.resync(Some(ts(1)), true), Fetch::Nothing);
        live(&mut ws, "live", 300_000);
        // The first resync: nothing new in r1 when its room sync was read.
        let delta = DeltaData {
            next_since: Some(ts(5_000)),
            ..Default::default()
        };
        let rooms = vec![Ok(RoomSync {
            rid: "r1".into(),
            ..Default::default()
        })];
        assert_eq!(apply_resync::<&str>(&mut ws, Ok(delta), rooms), None);
        assert_eq!(d.finished(None), After::Resync);
        assert_eq!(d.resync(ws.last_sync(), true), Fetch::Delta(ts(5_000)));
        assert_gap_asked(&mut ws);
    }

    /// The resync after a reconnect gets its delta but the room's
    /// `chat.syncMessages` fails: nothing retries it (`After::Idle`), the
    /// next live message moves the room's time, and the next resync skips
    /// the outage.
    #[test]
    fn resync_gap_failed_room_sync_then_live_message() {
        let mut ws = room_with_first_page();
        let mut d = SyncDriver::default();
        connection_lost(&mut ws);
        connected(&mut ws);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        assert_eq!(d.resync(Some(ts(1)), true), Fetch::Delta(ts(1)));
        // As both front ends: the times are read when the resync starts.
        assert_eq!(
            room_marks(&mut ws, ["r1"]),
            vec![("r1".to_owned(), ts(100_000))]
        );
        let delta = DeltaData {
            next_since: Some(ts(5_000)),
            ..Default::default()
        };
        assert_eq!(
            apply_resync(&mut ws, Ok(delta), vec![Err("room sync timed out")]),
            None
        );
        assert_eq!(d.finished(None), After::Idle);
        live(&mut ws, "live", 300_000);
        // A later resync (a stream restored, the next reconnect).
        resync(&mut ws, rocketchat::session::ResyncReason::StreamsRestored);
        assert_eq!(d.resync(ws.last_sync(), true), Fetch::Delta(ts(5_000)));
        assert_gap_asked(&mut ws);
    }

    /// The time "r1" asks from, as a server time.
    fn asked(ws: &mut Workspace) -> i64 {
        asked_after(ws).timestamp_millis()
    }

    /// The streams were whole the whole time: the time follows the live
    /// messages, and a reconnect with nothing new asks from the last of them
    /// (less the margin), as before; after the catch-up it moves on again.
    #[test]
    fn catch_up_time_follows_live_messages_while_whole() {
        let mut ws = room_with_first_page();
        live(&mut ws, "a", 150_000);
        live(&mut ws, "b", 160_000);
        assert_eq!(asked(&mut ws), 130_000);
        connection_lost(&mut ws);
        connected(&mut ws);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        assert_eq!(asked(&mut ws), 130_000);
        let rooms = vec![Ok(RoomSync {
            rid: "r1".into(),
            ..Default::default()
        })];
        assert_eq!(
            apply_resync::<&str>(&mut ws, Ok(DeltaData::default()), rooms),
            None
        );
        assert!(!ws.timeline("r1").unwrap().is_held());
        live(&mut ws, "c", 400_000);
        assert_eq!(asked(&mut ws), 370_000);
    }

    /// Fifty open rooms that got their messages live: one room sync each at
    /// the reconnect, each from its own last message.
    #[test]
    fn many_open_rooms_ask_from_their_own_last_message() {
        let mut ws = Workspace::new();
        let rids: Vec<String> = (0..50).map(|i| format!("r{i}")).collect();
        for (i, rid) in (0i64..).zip(&rids) {
            ws.open_room(rid);
            ws.apply_stream_message(msg(&format!("m{i}"), rid, 100_000 + i * 1_000, "bob"));
        }
        connection_lost(&mut ws);
        connected(&mut ws);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        let marks = room_marks(&mut ws, rids.iter().map(String::as_str));
        assert_eq!(marks.len(), 50);
        for ((rid, at), i) in marks.iter().zip(0i64..) {
            assert_eq!(rid, &format!("r{i}"));
            assert_eq!(*at, ts(100_000 + i * 1_000));
        }
    }

    /// The laptop wakes: REST works at once, the dead socket is noticed only
    /// later (heartbeat). The echo of a message sent meanwhile must not move
    /// the time past what was written during the sleep.
    #[test]
    fn own_message_sent_before_the_loss_is_noticed() {
        let mut ws = room_with_first_page();
        ws.apply_message(msg("mine", "r1", 300_000, "me"));
        assert!(ws.timeline("r1").unwrap().contains("mine"));
        connection_lost(&mut ws);
        connected(&mut ws);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        assert_gap_asked(&mut ws);
    }

    /// An older page whose old message changed recently (a reaction), loaded
    /// while the loss is not noticed yet, leaves the time alone too.
    #[test]
    fn older_page_before_the_loss_is_noticed() {
        let mut ws = room_with_first_page();
        let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
        let mut reacted = msg("m0", "r1", 10_000, "bob");
        reacted.updated_at = Some(ts(300_000));
        assert!(ws.finish_load_older_ticket("r1", ticket, cursor, Ok(vec![reacted])));
        assert_eq!(asked(&mut ws), 70_000);
    }

    /// The resync's room sync brought the outage's message (and an edit of
    /// an old one): the time moves to the newest of them, so the next
    /// reconnect does not ask for them again.
    #[test]
    fn room_sync_moves_the_time_to_what_it_brought() {
        let mut ws = room_with_first_page();
        connection_lost(&mut ws);
        connected(&mut ws);
        live(&mut ws, "live", 300_000);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        assert_gap_asked(&mut ws);
        let mut edited = msg("m1", "r1", 80_000, "bob");
        edited.updated_at = Some(ts(250_000));
        let rooms = vec![Ok(RoomSync {
            rid: "r1".into(),
            updated: vec![msg("gap", "r1", GAP, "bob"), edited],
            ..Default::default()
        })];
        assert_eq!(
            apply_resync::<&str>(&mut ws, Ok(DeltaData::default()), rooms),
            None
        );
        assert!(ws.timeline("r1").unwrap().contains("gap"));
        // The live message, applied while the room caught up, counts again.
        assert_eq!(asked(&mut ws), 270_000);
    }

    /// A room opened while the session is down: its first page is read
    /// before "gap" is written, then a live message comes before the resync.
    #[test]
    fn room_opened_during_the_outage() {
        use rocketchat::models::RoomType;
        let mut ws = Workspace::new();
        ws.apply_subscription(
            crate::Change::Inserted,
            crate::test_util::sub("r1", "r1", RoomType::Channel),
        );
        connection_lost(&mut ws);
        ws.open_room("r1");
        assert!(ws.timeline("r1").unwrap().is_held());
        let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
        let page = vec![msg("m1", "r1", 100_000, "bob")];
        assert!(ws.finish_load_older_ticket("r1", ticket, cursor, Ok(page)));
        connected(&mut ws);
        live(&mut ws, "live", 300_000);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        assert_gap_asked(&mut ws);
    }

    /// A room whose room sync failed keeps its time; the first page it loads
    /// again (the facade's `sync_filled`) ends its catch-up when it was asked
    /// with the streams whole, not when it was asked during an outage.
    #[test]
    fn reloaded_first_page_ends_the_catch_up_only_when_whole() {
        let mut ws = room_with_first_page();
        connection_lost(&mut ws);
        connected(&mut ws);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        assert_eq!(asked(&mut ws), 70_000);
        assert_eq!(
            apply_resync(
                &mut ws,
                Ok(DeltaData::default()),
                vec![Err("room sync failed")]
            ),
            None
        );
        assert!(ws.timeline("r1").unwrap().is_held());
        // Asked during the next outage: answered, still held.
        ws.reset_room_timelines("r1");
        connection_lost(&mut ws);
        let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
        connected(&mut ws);
        let page = vec![msg("m5", "r1", 100_000, "bob")];
        assert!(ws.finish_load_older_ticket("r1", ticket, cursor, Ok(page)));
        assert!(ws.timeline("r1").unwrap().is_held());
        live(&mut ws, "live", 300_000);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        assert_gap_asked(&mut ws);
        // Asked with the streams whole: it ends the catch-up.
        ws.reset_room_timelines("r1");
        let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
        let page = vec![
            msg("gap", "r1", GAP, "bob"),
            msg("live", "r1", 300_000, "bob"),
        ];
        assert!(ws.finish_load_older_ticket("r1", ticket, cursor, Ok(page)));
        assert!(!ws.timeline("r1").unwrap().is_held());
        live(&mut ws, "next", 400_000);
        assert_eq!(asked(&mut ws), 370_000);
    }

    /// A new session (`Ready`) runs the full load, which reloads the open
    /// room; its first page ends the catch-up.
    #[test]
    fn full_load_of_a_new_session_reloads_and_ends_the_catch_up() {
        let mut ws = room_with_first_page();
        connection_lost(&mut ws);
        live(&mut ws, "live", 300_000);
        assert_eq!(
            event(
                &mut ws,
                rocketchat::SessionEvent::Ready {
                    me: Box::new(me("me", "me")),
                }
            ),
            crate::session::Followup::InitialLoad
        );
        let data = InitialData {
            subscriptions: vec![crate::test_util::sub(
                "r1",
                "r1",
                rocketchat::models::RoomType::Channel,
            )],
            ..Default::default()
        };
        apply_initial_load(&mut ws, data);
        let t = ws.timeline("r1").unwrap();
        assert!(t.is_held() && !t.pagination.loaded);
        let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
        let page = vec![
            msg("gap", "r1", GAP, "bob"),
            msg("live", "r1", 300_000, "bob"),
        ];
        assert!(ws.finish_load_older_ticket("r1", ticket, cursor, Ok(page)));
        assert!(!ws.timeline("r1").unwrap().is_held());
        assert_eq!(asked(&mut ws), 270_000);
    }

    /// A `Resync` that came before every stream was renewed (the session's
    /// deadline) is followed by another: the first one's room sync does not
    /// end the catch-up, the second one's does.
    #[test]
    fn second_resync_of_a_reconnect_ends_the_catch_up() {
        let mut ws = room_with_first_page();
        connection_lost(&mut ws);
        connected(&mut ws);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        assert_eq!(asked(&mut ws), 70_000);
        resync(&mut ws, rocketchat::session::ResyncReason::Reconnected);
        live(&mut ws, "live", 300_000);
        let first = vec![Ok(RoomSync {
            rid: "r1".into(),
            ..Default::default()
        })];
        assert_eq!(
            apply_resync::<&str>(&mut ws, Ok(DeltaData::default()), first),
            None
        );
        assert!(ws.timeline("r1").unwrap().is_held());
        assert_gap_asked(&mut ws);
        let second = vec![Ok(RoomSync {
            rid: "r1".into(),
            updated: vec![msg("gap", "r1", GAP, "bob")],
            ..Default::default()
        })];
        assert_eq!(
            apply_resync::<&str>(&mut ws, Ok(DeltaData::default()), second),
            None
        );
        assert!(!ws.timeline("r1").unwrap().is_held());
        assert_eq!(asked(&mut ws), 270_000);
    }

    #[test]
    fn apply_initial_load_applies_despite_warnings() {
        let mut ws = Workspace::new();
        let data = InitialData {
            me: me("u1", "alice"),
            next_since: Some(ts(7000)),
            warnings: vec![SyncWarning {
                what: "permissions.listAll",
                error: "boom".into(),
            }],
            ..Default::default()
        };
        apply_initial_load(&mut ws, data);
        assert_eq!(ws.username(), Some("alice"));
        assert_eq!(ws.last_sync(), Some(ts(7000)));
    }

    // --- more sequences, against a model of the server ---------------------

    mod server_model {
        use super::*;
        use rocketchat::models::{Message, RoomType};
        use rocketchat::session::ResyncReason as R;

        /// The server side: stored messages and the trash, answering
        /// `chat.syncMessages` as `handleWithoutPagination` does
        /// (`_updatedAt > lastUpdate`, `_deletedAt > lastUpdate`, no limit)
        /// and `loadHistory` with the newest top-level messages.
        #[derive(Default)]
        struct Server {
            msgs: Vec<Message>,
            trash: Vec<(String, String, i64)>,
        }

        impl Server {
            fn write(&mut self, m: Message) {
                self.msgs.retain(|x| x.id != m.id);
                self.msgs.push(m);
            }

            fn get(&self, id: &str) -> Message {
                self.msgs.iter().find(|m| m.id == id).unwrap().clone()
            }

            fn edit(&mut self, id: &str, at: i64, text: &str) -> Message {
                let mut m = self.get(id);
                m.msg = text.into();
                m.updated_at = Some(ts(at));
                self.write(m.clone());
                m
            }

            fn delete(&mut self, id: &str, at: i64) {
                let m = self.get(id);
                self.msgs.retain(|x| x.id != id);
                self.trash.push((m.rid, id.into(), at));
            }

            fn sync(&self, rid: &str, last_update: RcDate) -> RoomSync {
                RoomSync {
                    rid: rid.into(),
                    updated: self
                        .msgs
                        .iter()
                        .filter(|m| m.rid == rid && m.updated_at.is_some_and(|u| u > last_update))
                        .cloned()
                        .collect(),
                    deleted: self
                        .trash
                        .iter()
                        .filter(|(r, _, at)| r == rid && ts(*at) > last_update)
                        .map(|(_, id, _)| id.clone())
                        .collect(),
                    dropped: 0,
                    refused: 0,
                    raw_newest_updated: None,
                }
            }

            fn page(&self, rid: &str) -> Vec<Message> {
                let mut ms: Vec<Message> = self
                    .msgs
                    .iter()
                    .filter(|m| m.rid == rid && m.tmid.is_none())
                    .cloned()
                    .collect();
                ms.sort_by_key(|m| std::cmp::Reverse(m.ts));
                ms.truncate(50);
                ms
            }
        }

        fn subscribe(ws: &mut Workspace, rid: &str) {
            ws.apply_subscription(
                crate::Change::Inserted,
                crate::test_util::sub(rid, rid, RoomType::Channel),
            );
        }

        /// `rid` with m1 to m5 (80 s to 100 s) on the server, open with its
        /// first page.
        fn open_with_page(ws: &mut Workspace, srv: &mut Server, rid: &str) {
            subscribe(ws, rid);
            for i in 1..=5 {
                srv.write(msg(&format!("{rid}-m{i}"), rid, 75_000 + i * 5_000, "bob"));
            }
            ws.open_room(rid);
            first_page(ws, srv, rid);
        }

        fn first_page(ws: &mut Workspace, srv: &Server, rid: &str) {
            let (cursor, ticket) = ws.begin_load_older_ticket(rid).unwrap();
            assert!(ws.finish_load_older_ticket(rid, ticket, cursor, Ok(srv.page(rid))));
        }

        /// Stored on the server and streamed on `__my_messages__`.
        fn live_in(ws: &mut Workspace, srv: &mut Server, m: Message) {
            srv.write(m.clone());
            event(
                ws,
                rocketchat::SessionEvent::Message {
                    message: Box::new(m),
                    room_participant: true,
                },
            );
        }

        fn degraded(ws: &mut Workspace, streams: &[&str]) {
            event(
                ws,
                rocketchat::SessionEvent::Degraded {
                    streams: streams.iter().map(|s| (*s).to_owned()).collect(),
                },
            );
        }

        fn ready(ws: &mut Workspace) {
            assert_eq!(
                event(
                    ws,
                    rocketchat::SessionEvent::Ready {
                        me: Box::new(me("me", "me")),
                    }
                ),
                crate::session::Followup::InitialLoad
            );
        }

        /// The session's `Resync` at its deadline, some subscriptions not
        /// renewed yet (`complete: false`).
        fn partial(ws: &mut Workspace, reason: R) {
            let reconnected = reason == R::Reconnected;
            assert_eq!(
                event(
                    ws,
                    rocketchat::SessionEvent::Resync {
                        reason,
                        complete: false
                    }
                ),
                crate::session::Followup::Resync { reconnected }
            );
        }

        fn read_marks(ws: &mut Workspace, rids: &[&str]) -> Vec<(String, RcDate)> {
            room_marks(ws, rids.iter().copied())
        }

        /// The server reads the room syncs now (`lastUpdate` = mark - 30 s).
        fn answer(srv: &Server, marks: &[(String, RcDate)]) -> Vec<Result<RoomSync, &'static str>> {
            marks
                .iter()
                .map(|(rid, at)| Ok(srv.sync(rid, RcDate(at.0 - crate::sync::SAFETY_MARGIN))))
                .collect()
        }

        fn apply(ws: &mut Workspace, rooms: Vec<Result<RoomSync, &'static str>>) {
            assert_eq!(apply_resync(ws, Ok(DeltaData::default()), rooms), None);
        }

        /// A resync's room syncs, read, answered and applied at once.
        fn resync_rooms(ws: &mut Workspace, srv: &Server, rids: &[&str]) -> Vec<(String, RcDate)> {
            let marks = read_marks(ws, rids);
            apply(ws, answer(srv, &marks));
            marks
        }

        fn has(ws: &Workspace, rid: &str, id: &str) -> bool {
            ws.timeline(rid).unwrap().contains(id)
        }

        fn text(ws: &Workspace, rid: &str, id: &str) -> String {
            ws.timeline(rid)
                .unwrap()
                .get(id)
                .unwrap()
                .message
                .msg
                .clone()
        }

        fn time(ws: &Workspace, rid: &str) -> Option<i64> {
            ws.timeline(rid)
                .unwrap()
                .last_updated_at()
                .map(|d| d.timestamp_millis())
        }

        /// Two outages one after the other, each with a live message before
        /// its resync: each resync brings its outage's message, and the
        /// second asks from where the first left the room.
        #[test]
        fn two_reconnects_in_a_row() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            for (gap, live, from) in [(200_000, 300_000, 100_000), (400_000, 500_000, 300_000)] {
                connection_lost(&mut ws);
                srv.write(msg(&format!("gap{gap}"), "r1", gap, "bob"));
                connected(&mut ws);
                live_in(
                    &mut ws,
                    &mut srv,
                    msg(&format!("live{live}"), "r1", live, "bob"),
                );
                resync(&mut ws, R::Reconnected);
                let marks = resync_rooms(&mut ws, &srv, &["r1"]);
                assert!(
                    has(&ws, "r1", &format!("gap{gap}")),
                    "the outage's message at {gap}"
                );
                assert_eq!(marks, vec![("r1".to_owned(), ts(from))]);
                assert_eq!(time(&ws, "r1"), Some(live));
            }
        }

        /// The second outage starts after the server read the first
        /// resync's room sync and before its answer is applied; the second
        /// resync waits behind it (`SyncDriver::pending`).
        #[test]
        fn second_outage_while_the_first_resync_runs() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            let mut d = SyncDriver::default();
            connection_lost(&mut ws);
            connected(&mut ws);
            resync(&mut ws, R::Reconnected);
            assert_eq!(d.resync(Some(ts(1)), true), Fetch::Delta(ts(1)));
            let first = read_marks(&mut ws, &["r1"]);
            let first_answer = answer(&srv, &first);
            connection_lost(&mut ws);
            srv.write(msg("gap", "r1", 200_000, "bob"));
            connected(&mut ws);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            resync(&mut ws, R::Reconnected);
            assert_eq!(d.resync(Some(ts(1)), true), Fetch::Nothing);
            apply(&mut ws, first_answer);
            assert_eq!(d.finished(None), After::Resync);
            assert_eq!(d.resync(Some(ts(1)), true), Fetch::Delta(ts(1)));
            resync_rooms(&mut ws, &srv, &["r1"]);
            assert!(has(&ws, "r1", "gap"));
            assert_eq!(time(&ws, "r1"), Some(300_000));
        }

        /// Of two open rooms, r1's room sync succeeds and r2's fails. r1 is
        /// caught up and moves on; r2 keeps its time through live messages
        /// until the next resync, which brings its outage's message.
        #[test]
        fn resync_failing_halfway() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            open_with_page(&mut ws, &mut srv, "r2");
            connection_lost(&mut ws);
            srv.write(msg("gap1", "r1", 200_000, "bob"));
            srv.write(msg("gap2", "r2", 200_000, "bob"));
            connected(&mut ws);
            live_in(&mut ws, &mut srv, msg("live1", "r1", 300_000, "bob"));
            live_in(&mut ws, &mut srv, msg("live2", "r2", 300_000, "bob"));
            resync(&mut ws, R::Reconnected);
            let marks = read_marks(&mut ws, &["r1", "r2"]);
            let mut rooms = answer(&srv, &marks);
            rooms[1] = Err("room sync timed out");
            apply(&mut ws, rooms);
            assert!(has(&ws, "r1", "gap1"));
            assert!(!has(&ws, "r2", "gap2"));
            live_in(&mut ws, &mut srv, msg("next1", "r1", 400_000, "bob"));
            live_in(&mut ws, &mut srv, msg("next2", "r2", 400_000, "bob"));
            resync(&mut ws, R::StreamsRestored);
            let marks = resync_rooms(&mut ws, &srv, &["r1", "r2"]);
            assert_eq!(
                marks,
                vec![
                    ("r1".to_owned(), ts(400_000)),
                    ("r2".to_owned(), ts(100_000))
                ]
            );
            assert!(has(&ws, "r2", "gap2"));
            assert_eq!(time(&ws, "r2"), Some(400_000));
        }

        /// The delta fails, the room sync arrives: the room is caught up
        /// (its sync was asked with the streams whole) and the retried sync
        /// asks from where it is.
        #[test]
        fn delta_failed_room_sync_arrived() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            let mut d = SyncDriver::default();
            connection_lost(&mut ws);
            srv.write(msg("gap", "r1", 200_000, "bob"));
            connected(&mut ws);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            resync(&mut ws, R::Reconnected);
            assert_eq!(d.resync(Some(ts(1)), true), Fetch::Delta(ts(1)));
            let marks = read_marks(&mut ws, &["r1"]);
            let rooms = answer(&srv, &marks);
            assert_eq!(
                apply_resync(&mut ws, Err::<DeltaData, &str>("delta failed"), rooms),
                Some("delta failed")
            );
            assert!(has(&ws, "r1", "gap"));
            assert!(matches!(
                d.finished_with(Some(&timeout()), 0.0),
                After::Retry { .. }
            ));
            assert_eq!(d.resync(Some(ts(1)), true), Fetch::Delta(ts(1)));
            assert_eq!(
                read_marks(&mut ws, &["r1"]),
                vec![("r1".to_owned(), ts(300_000))]
            );
        }

        /// A room opened while the session is down whose first page fails
        /// too: its time comes from the room's own times; a live message
        /// before the resync does not move it; the room sync brings the
        /// outage and the first page loaded again ends the catch-up.
        #[test]
        fn room_opened_during_the_outage_with_a_failed_first_page() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            let mut s = crate::test_util::sub("r1", "r1", RoomType::Channel);
            s.ts = Some(ts(50_000));
            s.updated_at = Some(ts(60_000));
            ws.apply_subscription(crate::Change::Inserted, s);
            for i in 1..=5 {
                srv.write(msg(&format!("r1-m{i}"), "r1", 75_000 + i * 5_000, "bob"));
            }
            connection_lost(&mut ws);
            ws.open_room("r1");
            let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
            assert!(ws.finish_load_older_ticket("r1", ticket, cursor, Err("offline".into())));
            assert_eq!(time(&ws, "r1"), Some(60_000));
            srv.write(msg("gap", "r1", 200_000, "bob"));
            connected(&mut ws);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            resync(&mut ws, R::Reconnected);
            let marks = read_marks(&mut ws, &["r1"]);
            assert_eq!(marks, vec![("r1".to_owned(), ts(60_000))]);
            // `on_reconnect` loads the failed first page again.
            first_page(&mut ws, &srv, "r1");
            apply(&mut ws, answer(&srv, &marks));
            assert!(has(&ws, "r1", "gap") && has(&ws, "r1", "r1-m1"));
            assert!(!ws.timeline("r1").unwrap().is_held());
            assert_eq!(time(&ws, "r1"), Some(300_000));
        }

        /// Edits and a deletion made during the outage by others, and the
        /// user's own edit sent over REST meanwhile, with a live message
        /// before the resync: all of them reach the timeline.
        #[test]
        fn edits_and_a_deletion_during_the_outage() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            connection_lost(&mut ws);
            srv.edit("r1-m2", 200_000, "edited meanwhile");
            srv.delete("r1-m3", 210_000);
            let mine = srv.edit("r1-m4", 250_000, "my edit");
            ws.apply_message(mine);
            connected(&mut ws);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            resync(&mut ws, R::Reconnected);
            resync_rooms(&mut ws, &srv, &["r1"]);
            assert_eq!(text(&ws, "r1", "r1-m2"), "edited meanwhile");
            assert!(!has(&ws, "r1", "r1-m3"), "deleted during the outage");
            assert_eq!(text(&ws, "r1", "r1-m4"), "my edit");
            assert_eq!(time(&ws, "r1"), Some(300_000));
        }

        /// The laptop wakes: the user's own edit goes out over REST before
        /// the dead socket is noticed; a deletion made during the sleep
        /// still comes with the resync.
        #[test]
        fn own_edit_before_the_loss_is_noticed_keeps_a_deletion() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            srv.delete("r1-m3", 200_000);
            let mine = srv.edit("r1-m4", 300_000, "my edit");
            ws.apply_message(mine);
            connection_lost(&mut ws);
            connected(&mut ws);
            resync(&mut ws, R::Reconnected);
            resync_rooms(&mut ws, &srv, &["r1"]);
            assert!(!has(&ws, "r1", "r1-m3"), "deleted during the sleep");
        }

        /// A thread open beside its room: a reply written during the outage
        /// reaches the thread timeline through the room's room sync.
        #[test]
        fn thread_reply_during_the_outage() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            ws.open_thread("r1", "r1-m1");
            connection_lost(&mut ws);
            let mut reply = msg("reply", "r1", 200_000, "bob");
            reply.tmid = Some("r1-m1".into());
            srv.write(reply);
            let mut parent = srv.get("r1-m1");
            parent.tcount = Some(1);
            parent.tlm = Some(ts(200_000));
            parent.updated_at = Some(ts(200_000));
            srv.write(parent);
            connected(&mut ws);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            resync(&mut ws, R::Reconnected);
            resync_rooms(&mut ws, &srv, &["r1"]);
            assert!(ws.thread("r1-m1").unwrap().contains("reply"));
            assert_eq!(
                ws.timeline("r1")
                    .unwrap()
                    .get("r1-m1")
                    .unwrap()
                    .message
                    .tcount,
                Some(1)
            );
        }

        /// A start from the offline cache: cached messages shown, a live
        /// message of the new session before the full load and the first
        /// page. The first page brings what was written while the app was
        /// closed; the time it leaves is the newest the client holds.
        #[test]
        fn start_from_the_cache_with_a_live_message_first() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            subscribe(&mut ws, "r1");
            for i in 1..=5 {
                srv.write(msg(&format!("r1-m{i}"), "r1", 75_000 + i * 5_000, "bob"));
            }
            ws.open_room("r1");
            assert!(ws.seed_cached_messages("r1", None, None, srv.page("r1")));
            srv.write(msg("gap", "r1", 200_000, "bob"));
            event(
                &mut ws,
                rocketchat::SessionEvent::Connection(
                    rocketchat::session::ConnectionState::Connecting,
                ),
            );
            ready(&mut ws);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            apply_initial_load(
                &mut ws,
                InitialData {
                    subscriptions: vec![crate::test_util::sub("r1", "r1", RoomType::Channel)],
                    ..Default::default()
                },
            );
            first_page(&mut ws, &srv, "r1");
            assert!(has(&ws, "r1", "gap") && has(&ws, "r1", "live"));
            assert_eq!(time(&ws, "r1"), Some(300_000));
            assert!(!ws.timeline("r1").unwrap().is_held());
        }

        /// The same start, but the first page is in flight across a loss:
        /// the server read it before "gap2" was written, it arrives after
        /// the loss, and a live message comes before the resync.
        #[test]
        fn start_from_the_cache_first_page_in_flight_across_a_loss() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            subscribe(&mut ws, "r1");
            for i in 1..=5 {
                srv.write(msg(&format!("r1-m{i}"), "r1", 75_000 + i * 5_000, "bob"));
            }
            ws.open_room("r1");
            assert!(ws.seed_cached_messages("r1", None, None, srv.page("r1")));
            ready(&mut ws);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
            let page = srv.page("r1");
            connection_lost(&mut ws);
            srv.write(msg("gap2", "r1", 350_000, "bob"));
            assert!(ws.finish_load_older_ticket("r1", ticket, cursor, Ok(page)));
            connected(&mut ws);
            live_in(&mut ws, &mut srv, msg("live2", "r1", 400_000, "bob"));
            resync(&mut ws, R::Reconnected);
            resync_rooms(&mut ws, &srv, &["r1"]);
            assert!(has(&ws, "r1", "gap2"));
            assert_eq!(time(&ws, "r1"), Some(400_000));
        }

        /// The facade's suspension: the session is dropped without an event,
        /// an own send settles over REST and a first page is loaded again
        /// meanwhile; the resume's new session (`Ready`) resyncs at once
        /// and a live message comes before its answer.
        #[test]
        fn suspension_and_resume() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            open_with_page(&mut ws, &mut srv, "r2");
            live_in(&mut ws, &mut srv, msg("before", "r1", 150_000, "bob"));
            // Suspended: no event reaches the core.
            srv.write(msg("gap1", "r1", 200_000, "bob"));
            srv.write(msg("gap2", "r2", 200_000, "bob"));
            let mine = msg("mine", "r1", 250_000, "me");
            srv.write(mine.clone());
            ws.apply_message(mine);
            // r2 is loaded again meanwhile (the facade's `sync_filled`).
            ws.reset_room_timelines("r2");
            first_page(&mut ws, &srv, "r2");
            srv.write(msg("gap2b", "r2", 260_000, "bob"));
            // Resumed: a new session.
            ready(&mut ws);
            let marks = read_marks(&mut ws, &["r1", "r2"]);
            assert_eq!(
                marks,
                vec![
                    ("r1".to_owned(), ts(150_000)),
                    ("r2".to_owned(), ts(200_000))
                ]
            );
            let rooms = answer(&srv, &marks);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            apply(&mut ws, rooms);
            assert!(has(&ws, "r1", "gap1") && has(&ws, "r2", "gap2") && has(&ws, "r2", "gap2b"));
            assert_eq!(time(&ws, "r1"), Some(300_000));
        }

        /// The normal case's cost, one room whole the whole time: after the
        /// first page, after live messages, after an own message (its REST
        /// echo, then its stream copy) and after older pages, a reconnect's
        /// room sync asks from the newest message the client has.
        #[test]
        fn normal_case_asks_from_the_newest_message() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            let quiet = |ws: &mut Workspace, srv: &Server| {
                connection_lost(ws);
                connected(ws);
                resync(ws, R::Reconnected);
                resync_rooms(ws, srv, &["r1"])[0].1.timestamp_millis()
            };
            assert_eq!(quiet(&mut ws, &srv), 100_000);
            live_in(&mut ws, &mut srv, msg("a", "r1", 200_000, "bob"));
            assert_eq!(quiet(&mut ws, &srv), 200_000);
            let mine = msg("mine", "r1", 300_000, "me");
            srv.write(mine.clone());
            ws.apply_message(mine.clone());
            live_in(&mut ws, &mut srv, mine);
            assert_eq!(quiet(&mut ws, &srv), 300_000);
            let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
            assert!(ws.finish_load_older_ticket(
                "r1",
                ticket,
                cursor,
                Ok(vec![msg("old", "r1", 1_000, "bob")])
            ));
            assert_eq!(quiet(&mut ws, &srv), 300_000);
            assert_eq!(quiet(&mut ws, &srv), 300_000);
        }

        /// A quiet room: the resync's room sync brings the outage's message
        /// and nothing comes live; the time moves to it, so the next
        /// reconnect does not ask for the outage again.
        #[test]
        fn room_sync_moves_the_time_without_a_live_message() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            connection_lost(&mut ws);
            srv.write(msg("gap", "r1", 200_000, "bob"));
            connected(&mut ws);
            resync(&mut ws, R::Reconnected);
            assert_eq!(resync_rooms(&mut ws, &srv, &["r1"])[0].1, ts(100_000));
            assert_eq!(time(&ws, "r1"), Some(200_000));
            connection_lost(&mut ws);
            connected(&mut ws);
            resync(&mut ws, R::Reconnected);
            assert_eq!(
                read_marks(&mut ws, &["r1"]),
                vec![("r1".to_owned(), ts(200_000))]
            );
        }

        /// The room sync brings a message newer than the live messages held
        /// meanwhile (its stream copy is still on its way): the end of the
        /// catch-up keeps the newer time.
        #[test]
        fn end_of_the_catch_up_keeps_the_newer_time() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            connection_lost(&mut ws);
            connected(&mut ws);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            resync(&mut ws, R::Reconnected);
            let marks = read_marks(&mut ws, &["r1"]);
            srv.write(msg("late", "r1", 310_000, "bob"));
            apply(&mut ws, answer(&srv, &marks));
            assert_eq!(time(&ws, "r1"), Some(310_000));
        }

        // --- the session's `Resync` at its deadline ----------------------------

        /// The session's `Resync` at its 15 s deadline while a renewed stream
        /// is still down (refused by the DDP rate limiter, retried only after
        /// `timeToReset`): `Degraded` said so, but the `Resync` counts as
        /// "whole". With the room's deletion stream down, a deletion made
        /// meanwhile is missed, live messages on `__my_messages__` move the
        /// time past it, and the resync once the stream is back skips it.
        #[test]
        fn deadline_resync_while_the_room_deletion_stream_is_down() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            connection_lost(&mut ws);
            connected(&mut ws);
            degraded(&mut ws, &["stream-notify-room:r1/deleteMessage"]);
            partial(&mut ws, R::Reconnected);
            resync_rooms(&mut ws, &srv, &["r1"]);
            srv.delete("r1-m3", 200_000);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            degraded(&mut ws, &[]);
            resync(&mut ws, R::Reconnected);
            let marks = resync_rooms(&mut ws, &srv, &["r1"]);
            assert!(
                !has(&ws, "r1", "r1-m3"),
                "deleted while the room's deletion stream was down; the room sync asked from {:?}",
                marks[0].1.timestamp_millis() - 30_000
            );
        }

        /// The same with `__my_messages__` down at the deadline: a message
        /// written meanwhile, and a live message on the restored stream
        /// before the session's next `Resync`.
        #[test]
        fn deadline_resync_while_my_messages_is_down() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            connection_lost(&mut ws);
            connected(&mut ws);
            degraded(&mut ws, &["stream-room-messages:__my_messages__"]);
            partial(&mut ws, R::Reconnected);
            resync_rooms(&mut ws, &srv, &["r1"]);
            srv.write(msg("gap", "r1", 200_000, "bob"));
            degraded(&mut ws, &[]);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            resync(&mut ws, R::Reconnected);
            resync_rooms(&mut ws, &srv, &["r1"]);
            assert!(has(&ws, "r1", "gap"));
        }

        /// The deadline `Resync` while the room's deletion stream is only
        /// slow to be renewed (pending, not down): only its `complete: false`
        /// tells the core.
        #[test]
        fn deadline_resync_while_a_stream_is_pending() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            connection_lost(&mut ws);
            connected(&mut ws);
            partial(&mut ws, R::Reconnected);
            resync_rooms(&mut ws, &srv, &["r1"]);
            srv.delete("r1-m3", 200_000);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            resync(&mut ws, R::Reconnected);
            resync_rooms(&mut ws, &srv, &["r1"]);
            assert!(!has(&ws, "r1", "r1-m3"));
        }

        /// A `Lagged` or `Overflow` `Resync` from the event pump while the
        /// reconnect's subscriptions are still being renewed: it reports
        /// dropped events, not renewed streams, so the catch-up goes on until
        /// the session's own `Resync`.
        #[test]
        fn dropped_events_resync_while_the_subscriptions_are_renewed() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            connection_lost(&mut ws);
            connected(&mut ws);
            resync(&mut ws, R::Overflow);
            resync_rooms(&mut ws, &srv, &["r1"]);
            assert!(ws.timeline("r1").unwrap().is_held());
            srv.delete("r1-m3", 200_000);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            resync(&mut ws, R::Reconnected);
            resync_rooms(&mut ws, &srv, &["r1"]);
            assert!(!has(&ws, "r1", "r1-m3"));
            assert!(!ws.timeline("r1").unwrap().is_held());
        }

        /// The same while a timeline stream is down without a lost
        /// connection (stopped by the server): an `Overflow` `Resync` does
        /// not end it.
        #[test]
        fn dropped_events_resync_while_a_stream_is_down() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            degraded(&mut ws, &["stream-notify-room:r1/deleteMessageBulk"]);
            resync(&mut ws, R::Overflow);
            resync_rooms(&mut ws, &srv, &["r1"]);
            assert!(ws.timeline("r1").unwrap().is_held());
            srv.delete("r1-m3", 200_000);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            degraded(&mut ws, &[]);
            resync(&mut ws, R::StreamsRestored);
            resync_rooms(&mut ws, &srv, &["r1"]);
            assert!(!has(&ws, "r1", "r1-m3"));
        }

        /// A stream that brings no timeline change (a user's notifications,
        /// a room's typing) down: the open rooms' times keep following the
        /// live messages, and the resync once it is back asks from the last.
        #[test]
        fn other_streams_down_cost_nothing() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            degraded(
                &mut ws,
                &[
                    "stream-notify-user:me/notification",
                    "stream-notify-room:r1/user-activity",
                ],
            );
            assert!(!ws.timeline("r1").unwrap().is_held());
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            assert_eq!(time(&ws, "r1"), Some(300_000));
            degraded(&mut ws, &[]);
            resync(&mut ws, R::StreamsRestored);
            assert_eq!(
                resync_rooms(&mut ws, &srv, &["r1"]),
                vec![("r1".to_owned(), ts(300_000))]
            );
            assert!(!ws.timeline("r1").unwrap().is_held());
        }

        /// A first page asked while the streams were whole, answered after a
        /// loss and the `Resync` that followed: asked before that sign, it
        /// does not end the catch-up.
        #[test]
        fn first_page_asked_before_a_loss_and_answered_after_its_resync() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            subscribe(&mut ws, "r1");
            for i in 1..=5 {
                srv.write(msg(&format!("r1-m{i}"), "r1", 75_000 + i * 5_000, "bob"));
            }
            ws.open_room("r1");
            let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
            let page = srv.page("r1");
            connection_lost(&mut ws);
            srv.write(msg("gap", "r1", 200_000, "bob"));
            connected(&mut ws);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            resync(&mut ws, R::Reconnected);
            assert!(ws.finish_load_older_ticket("r1", ticket, cursor, Ok(page)));
            assert!(ws.timeline("r1").unwrap().is_held());
            assert_eq!(
                read_marks(&mut ws, &["r1"]),
                vec![("r1".to_owned(), ts(100_000))]
            );
        }

        /// A resync whose times were read while a timeline stream was down
        /// does not end the catch-up, even when its room sync succeeds
        ///.
        #[test]
        fn resync_read_while_a_stream_is_down_keeps_the_catch_up() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            degraded(&mut ws, &["stream-room-messages:__my_messages__"]);
            resync_rooms(&mut ws, &srv, &["r1"]);
            assert!(ws.timeline("r1").unwrap().is_held());
            srv.write(msg("gap", "r1", 200_000, "bob"));
            degraded(&mut ws, &[]);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            resync(&mut ws, R::StreamsRestored);
            assert_eq!(
                resync_rooms(&mut ws, &srv, &["r1"]),
                vec![("r1".to_owned(), ts(100_000))]
            );
            assert!(has(&ws, "r1", "gap"));
        }

        /// A room sync that dropped entries resets the timeline: it gives it
        /// no time (its first page does).
        #[test]
        fn room_sync_that_resets_gives_no_time() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            connection_lost(&mut ws);
            connected(&mut ws);
            resync(&mut ws, R::Reconnected);
            let marks = read_marks(&mut ws, &["r1"]);
            let mut rooms = answer(&srv, &marks);
            if let Ok(r) = rooms[0].as_mut() {
                r.updated.push(msg("gap", "r1", 200_000, "bob"));
                r.dropped = 1;
            }
            apply(&mut ws, rooms);
            assert_eq!(time(&ws, "r1"), None);
            assert!(!ws.timeline("r1").unwrap().pagination.loaded);
        }

        /// A room sync with a refused entry (too large to load) resets
        /// nothing; its time passes the refused entry, so the next resync
        /// does not ask for it again.
        #[test]
        fn room_sync_with_a_refused_entry_passes_it() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            let epoch = ws.timeline("r1").unwrap().epoch();
            connection_lost(&mut ws);
            connected(&mut ws);
            resync(&mut ws, R::Reconnected);
            let marks = read_marks(&mut ws, &["r1"]);
            let mut rooms = answer(&srv, &marks);
            if let Ok(r) = rooms[0].as_mut() {
                r.updated.push(msg("gap", "r1", 200_000, "bob"));
                r.refused = 1;
                r.raw_newest_updated = Some(ts(250_000));
            }
            apply(&mut ws, rooms);
            let t = ws.timeline("r1").unwrap();
            assert_eq!(t.epoch(), epoch, "not reset");
            assert!(t.pagination.loaded && has(&ws, "r1", "r1-m5") && has(&ws, "r1", "gap"));
            assert_eq!(time(&ws, "r1"), Some(250_000));
        }

        /// The desktop after a resync: a room whose room sync failed is reset
        /// so that its first page is loaded again, which ends its catch-up
        /// with the outage's message shown.
        #[test]
        fn room_whose_sync_failed_is_loaded_again() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            open_with_page(&mut ws, &mut srv, "r2");
            connection_lost(&mut ws);
            srv.write(msg("gap2", "r2", 200_000, "bob"));
            connected(&mut ws);
            resync(&mut ws, R::Reconnected);
            let marks = read_marks(&mut ws, &["r1", "r2"]);
            let mut rooms = answer(&srv, &marks);
            rooms[1] = Err("room sync timed out");
            apply(&mut ws, rooms);
            assert_eq!(
                reset_left_behind(&mut ws, ["r1", "r2"]),
                vec!["r2".to_owned()]
            );
            assert!(!ws.timeline("r2").unwrap().pagination.loaded);
            first_page(&mut ws, &srv, "r2");
            assert!(has(&ws, "r2", "gap2"));
            assert!(!ws.timeline("r2").unwrap().is_held());
            assert_eq!(
                reset_left_behind(&mut ws, ["r1", "r2"]),
                Vec::<String>::new()
            );
        }

        /// The desktop after a resync: a room whose room sync failed while
        /// an older page was in flight (the user scrolling up) is reset like
        /// any other: an older page does not end the catch-up.
        #[test]
        fn room_whose_sync_failed_with_an_older_page_in_flight_is_loaded_again() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            connection_lost(&mut ws);
            srv.write(msg("gap", "r1", 200_000, "bob"));
            connected(&mut ws);
            resync(&mut ws, R::Reconnected);
            read_marks(&mut ws, &["r1"]);
            let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
            apply(&mut ws, vec![Err("room sync timed out")]);
            assert_eq!(reset_left_behind(&mut ws, ["r1"]), vec!["r1".to_owned()]);
            assert!(
                !ws.finish_load_older_ticket("r1", ticket, cursor, Ok(vec![])),
                "dropped"
            );
            first_page(&mut ws, &srv, "r1");
            assert!(has(&ws, "r1", "gap"));
            assert!(!ws.timeline("r1").unwrap().is_held());
        }

        /// A room sync that failed while a sign came after the times were
        /// read: the resync that follows the sign brings the room up to date,
        /// so it is not reset.
        #[test]
        fn room_whose_sync_failed_waits_for_the_next_resync_after_a_sign() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            open_with_page(&mut ws, &mut srv, "r1");
            connection_lost(&mut ws);
            srv.write(msg("gap", "r1", 200_000, "bob"));
            connected(&mut ws);
            resync(&mut ws, R::Reconnected);
            read_marks(&mut ws, &["r1"]);
            connection_lost(&mut ws);
            apply(&mut ws, vec![Err("room sync failed")]);
            assert_eq!(reset_left_behind(&mut ws, ["r1"]), Vec::<String>::new());
            assert!(ws.timeline("r1").unwrap().pagination.loaded);
            connected(&mut ws);
            resync(&mut ws, R::Reconnected);
            resync_rooms(&mut ws, &srv, &["r1"]);
            assert!(has(&ws, "r1", "gap"));
            assert!(!ws.timeline("r1").unwrap().is_held());
        }

        /// The desktop after a resync: a room whose first page was in flight
        /// from before the resync's sign had no time to sync; it is reset
        /// (its page dropped) and loaded again. A first page asked after the
        /// resync started is left to land.
        #[test]
        fn room_whose_first_page_was_in_flight_is_loaded_again() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            subscribe(&mut ws, "r1");
            subscribe(&mut ws, "r2");
            for i in 1..=5 {
                srv.write(msg(&format!("r1-m{i}"), "r1", 75_000 + i * 5_000, "bob"));
                srv.write(msg(&format!("r2-m{i}"), "r2", 75_000 + i * 5_000, "bob"));
            }
            ws.open_room("r1");
            ws.open_room("r2");
            let (c1, t1) = ws.begin_load_older_ticket("r1").unwrap();
            let p1 = srv.page("r1");
            connection_lost(&mut ws);
            connected(&mut ws);
            resync(&mut ws, R::Reconnected);
            assert_eq!(read_marks(&mut ws, &["r1", "r2"]), vec![]);
            // r2's first page (failed or not asked before) is asked now.
            let (c2, t2) = ws.begin_load_older_ticket("r2").unwrap();
            apply(&mut ws, vec![]);
            assert!(ws.timeline("r2").unwrap().is_held());
            assert_eq!(
                reset_left_behind(&mut ws, ["r1", "r2"]),
                vec!["r1".to_owned()]
            );
            assert!(
                !ws.finish_load_older_ticket("r1", t1, c1, Ok(p1)),
                "dropped"
            );
            first_page(&mut ws, &srv, "r1");
            assert!(ws.finish_load_older_ticket("r2", t2, c2, Ok(srv.page("r2"))));
            assert!(!ws.timeline("r1").unwrap().is_held());
            assert!(!ws.timeline("r2").unwrap().is_held());
        }

        /// A room whose own streams are down misses nothing for the others:
        /// they stay as they are. Its first page does not end its catch-up;
        /// the resync once its streams are back does, and brings what was
        /// written and deleted meanwhile, also where the room was closed and
        /// opened again before.
        #[test]
        fn a_room_without_its_streams_holds_only_itself() {
            for reopened in [false, true] {
                let (mut ws, mut srv) = (Workspace::new(), Server::default());
                for rid in ["r1", "r2"] {
                    subscribe(&mut ws, rid);
                    for i in 1..=5 {
                        srv.write(msg(&format!("{rid}-m{i}"), rid, 75_000 + i * 5_000, "bob"));
                    }
                }
                ready(&mut ws);
                ws.open_room("r1");
                first_page(&mut ws, &srv, "r1");
                ws.open_room("r2");
                degraded(
                    &mut ws,
                    &[
                        "stream-notify-room:r2/deleteMessage",
                        "stream-notify-room:r2/user-activity",
                    ],
                );
                if reopened {
                    ws.close_room("r2");
                    ws.open_room("r2");
                }
                first_page(&mut ws, &srv, "r2");
                assert!(!ws.timeline("r1").unwrap().is_held(), "the other room");
                assert!(ws.timeline("r2").unwrap().is_held());
                // Refused again and again, and resyncs for other reasons: they
                // end nothing here, and the room is not loaded again.
                for _ in 0..7 {
                    degraded(&mut ws, &["stream-notify-room:r2/deleteMessage"]);
                    resync(&mut ws, R::Overflow);
                    resync_rooms(&mut ws, &srv, &["r1", "r2"]);
                    assert!(!ws.timeline("r1").unwrap().is_held());
                    assert!(ws.timeline("r2").unwrap().is_held());
                    let reset = reset_left_behind(&mut ws, ["r1", "r2"]);
                    assert_eq!(reset, Vec::<String>::new());
                }

                srv.write(msg("gap", "r2", 300_000, "bob"));
                srv.delete("r2-m2", 310_000);
                live_in(&mut ws, &mut srv, msg("live", "r2", 320_000, "bob"));
                degraded(&mut ws, &[]);
                resync(&mut ws, R::StreamsRestored);
                resync_rooms(&mut ws, &srv, &["r1", "r2"]);
                assert!(has(&ws, "r2", "gap") && !has(&ws, "r2", "r2-m2"));
                assert!(!ws.timeline("r2").unwrap().is_held());
            }
        }

        /// A room loaded before the session: its rows stay over the full load
        /// and are right after the page that follows, whatever was missed
        /// between the first page and the load. Also when the first page
        /// was asked without the room's own streams.
        #[test]
        fn rows_shown_before_the_full_load_stay_until_its_page() {
            for down in [false, true] {
                let (mut ws, mut srv) = (Workspace::new(), Server::default());
                open_with_page(&mut ws, &mut srv, "r1");
                ready(&mut ws);
                if down {
                    degraded(&mut ws, &["stream-notify-room:r1/deleteMessage"]);
                }
                srv.delete("r1-m2", 200_000);
                srv.edit("r1-m3", 210_000, "edited");
                connection_lost(&mut ws);
                srv.write(msg("gap", "r1", 220_000, "bob"));
                connected(&mut ws);
                resync(&mut ws, R::Reconnected);
                apply_initial_load(
                    &mut ws,
                    InitialData {
                        subscriptions: vec![crate::test_util::sub("r1", "r1", RoomType::Channel)],
                        ..Default::default()
                    },
                );
                let t = ws.timeline("r1").unwrap();
                assert!(t.has_seeded() && !t.pagination.loaded && t.len() == 5);
                first_page(&mut ws, &srv, "r1");
                let t = ws.timeline("r1").unwrap();
                assert!(!t.has_seeded() && !t.contains("r1-m2") && t.contains("gap"));
                assert_eq!(text(&ws, "r1", "r1-m3"), "edited");
                assert_eq!(ws.timeline("r1").unwrap().is_held(), down);
            }
        }

        /// A first page asked before a new session's `Ready` and still in
        /// flight at its full load is dropped and loaded again, which ends
        /// the catch-up.
        #[test]
        fn first_page_in_flight_across_a_full_load_is_loaded_again() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            subscribe(&mut ws, "r1");
            for i in 1..=5 {
                srv.write(msg(&format!("r1-m{i}"), "r1", 75_000 + i * 5_000, "bob"));
            }
            connection_lost(&mut ws);
            ws.open_room("r1");
            let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
            let page = srv.page("r1");
            srv.write(msg("gap", "r1", 200_000, "bob"));
            ready(&mut ws);
            apply_initial_load(
                &mut ws,
                InitialData {
                    subscriptions: vec![crate::test_util::sub("r1", "r1", RoomType::Channel)],
                    ..Default::default()
                },
            );
            assert!(
                !ws.finish_load_older_ticket("r1", ticket, cursor, Ok(page)),
                "dropped"
            );
            first_page(&mut ws, &srv, "r1");
            assert!(has(&ws, "r1", "gap"));
            assert!(!ws.timeline("r1").unwrap().is_held());
        }

        /// A first page asked after the new session's `Ready` and in flight
        /// at its full load is kept: it ends the catch-up when it lands.
        #[test]
        fn first_page_asked_after_ready_survives_the_full_load() {
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            subscribe(&mut ws, "r1");
            for i in 1..=5 {
                srv.write(msg(&format!("r1-m{i}"), "r1", 75_000 + i * 5_000, "bob"));
            }
            connection_lost(&mut ws);
            ws.open_room("r1");
            ready(&mut ws);
            let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
            apply_initial_load(
                &mut ws,
                InitialData {
                    subscriptions: vec![crate::test_util::sub("r1", "r1", RoomType::Channel)],
                    ..Default::default()
                },
            );
            assert!(ws.finish_load_older_ticket("r1", ticket, cursor, Ok(srv.page("r1"))));
            assert!(!ws.timeline("r1").unwrap().is_held());
        }

        /// A first page asked and answered between the new session's `Ready`
        /// and its full load is not loaded a second time: nothing was missed
        /// since. One loaded before the `Ready`, one with a loss after it and
        /// one whose room has a loaded thread, or one whose page is in flight,
        /// are. (The apps ask for the page of a room open at the start before
        /// the session's `Ready` event: that one is still loaded again.)
        #[test]
        fn first_page_loaded_after_ready_is_not_loaded_twice() {
            let load = |ws: &mut Workspace| {
                apply_initial_load(
                    ws,
                    InitialData {
                        subscriptions: vec![crate::test_util::sub("r1", "r1", RoomType::Channel)],
                        ..Default::default()
                    },
                );
            };
            let epoch = |ws: &Workspace| ws.timeline("r1").unwrap().epoch();
            let open = |after_ready: bool| {
                let (mut ws, mut srv) = (Workspace::new(), Server::default());
                subscribe(&mut ws, "r1");
                for i in 1..=5 {
                    srv.write(msg(&format!("r1-m{i}"), "r1", 75_000 + i * 5_000, "bob"));
                }
                ws.open_room("r1");
                if after_ready {
                    ready(&mut ws);
                    first_page(&mut ws, &srv, "r1");
                } else {
                    first_page(&mut ws, &srv, "r1");
                    ready(&mut ws);
                }
                (ws, srv)
            };
            let (mut ws, mut srv) = open(true);
            let before = epoch(&ws);
            live_in(&mut ws, &mut srv, msg("live", "r1", 300_000, "bob"));
            load(&mut ws);
            assert_eq!(epoch(&ws), before);
            let t = ws.timeline("r1").unwrap();
            assert!(t.pagination.loaded && !t.is_held() && t.contains("live"));

            let (mut ws, _) = open(false);
            let before = epoch(&ws);
            load(&mut ws);
            assert_ne!(epoch(&ws), before, "loaded before the session");

            let (mut ws, _) = open(true);
            let before = epoch(&ws);
            connection_lost(&mut ws);
            load(&mut ws);
            assert_ne!(epoch(&ws), before, "a loss since");

            let (mut ws, _) = open(true);
            ws.open_thread("r1", "r1-m1");
            ws.begin_load_thread("r1-m1").unwrap();
            ws.finish_load_thread("r1-m1", Ok(Default::default()));
            let before = epoch(&ws);
            load(&mut ws);
            assert_ne!(epoch(&ws), before, "a loaded thread");

            // The thread's page asked before the session, answered after its
            // load: replies written in between are not in it.
            let (mut ws, mut srv) = (Workspace::new(), Server::default());
            subscribe(&mut ws, "r1");
            srv.write(msg("r1-m1", "r1", 80_000, "bob"));
            ws.open_room("r1");
            ws.open_thread("r1", "r1-m1");
            let (_, ticket) = ws.begin_load_thread_ticket("r1-m1").unwrap();
            ready(&mut ws);
            first_page(&mut ws, &srv, "r1");
            load(&mut ws);
            assert!(
                !ws.finish_load_thread_ticket("r1-m1", ticket, Ok(Default::default())),
                "an old answer taken as the thread's first page"
            );
        }
    }
}
