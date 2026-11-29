//! When a server's initial load or resync runs, and what follows a finished
//! one ([`SyncDriver`]); the fetch and apply steps around it.

use std::fmt::Display;
use std::time::Duration;

use rocketchat::{RcDate, RestClient};

use super::{DeltaData, InitialData, RoomSync, delta_sync, sync_room};
use crate::Workspace;

/// The sync state of one server session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncDriver {
    pub syncing: bool,
    /// A resync was requested while a sync was running: run once more after it.
    pub pending: bool,
    /// Consecutive failed syncs (backoff).
    pub attempt: u32,
}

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
        Fetch::Delta(since)
    }

    /// Common tail of a finished sync: retry on failure, run a pending resync.
    pub fn finished(&mut self, error: Option<&rocketchat::Error>) -> After {
        self.syncing = false;
        match error {
            None => {
                self.attempt = 0;
                if std::mem::take(&mut self.pending) {
                    After::Resync
                } else {
                    After::Idle
                }
            }
            Some(e) if e.is_unauthorized() => After::SignOut,
            Some(_) => {
                self.pending = false;
                self.attempt = self.attempt.saturating_add(1);
                After::Retry {
                    attempt: self.attempt,
                    delay: backoff(self.attempt),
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

/// Delay before retrying after `attempt` consecutive failed syncs.
pub fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(2u64.saturating_pow(attempt.clamp(1, 6)).min(60))
}

/// The open rooms whose timeline has a `last_updated_at`, with it: the rooms
/// a resync brings up to date with [`sync_room`].
pub fn room_marks<'a>(
    ws: &Workspace,
    open: impl IntoIterator<Item = &'a str>,
) -> Vec<(String, RcDate)> {
    open.into_iter()
        .filter_map(|rid| Some((rid.to_owned(), ws.timeline(rid)?.last_updated_at()?)))
        .collect()
}

/// The delta since `since`, then the room syncs of `rooms` (concurrently).
pub async fn fetch_resync(
    rest: &RestClient,
    since: RcDate,
    rooms: Vec<(String, RcDate)>,
) -> (
    rocketchat::Result<DeltaData>,
    Vec<rocketchat::Result<RoomSync>>,
) {
    let delta = delta_sync(rest, since).await;
    let rooms = futures::future::join_all(rooms.into_iter().map(|(rid, ts)| {
        let rest = rest.clone();
        async move { sync_room(&rest, &rid, ts).await }
    }))
    .await;
    (delta, rooms)
}

/// Applies a resync: the delta if it arrived, and every room sync that did
/// (also when the delta failed). Returns the delta's error.
pub fn apply_resync<E: Display>(
    ws: &mut Workspace,
    delta: Result<DeltaData, E>,
    rooms: Vec<Result<RoomSync, E>>,
) -> Option<E> {
    let error = match delta {
        Ok(d) => {
            ws.apply_delta(d);
            None
        }
        Err(e) => Some(e),
    };
    for r in rooms {
        match r {
            Ok(rs) => ws.apply_room_sync(rs),
            Err(e) => tracing::warn!(error = %e, "room sync failed"),
        }
    }
    error
}

/// Applies a successful initial load; its warnings are logged.
pub fn apply_initial_load(ws: &mut Workspace, data: InitialData) {
    for w in &data.warnings {
        tracing::warn!(what = w.what, error = %w.error, "initial load warning");
    }
    // Realtime events received while the snapshot loaded are kept: the
    // workspace merges by `_updatedAt` and drops only older entries.
    ws.apply_initial(data);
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

    fn unauthorized() -> rocketchat::Error {
        rocketchat::Error::Unauthorized {
            message: None,
            code: None,
        }
    }

    fn driver(syncing: bool, pending: bool, attempt: u32) -> SyncDriver {
        SyncDriver {
            syncing,
            pending,
            attempt,
        }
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
        assert_eq!(d, driver(true, false, 0));
        // A resync and a second `Ready` while the load runs: one more run.
        assert_eq!(d.resync(Some(ts(1000)), true), Fetch::Nothing);
        assert_eq!(d.load(true), Fetch::Nothing);
        assert_eq!(d, driver(true, true, 0));
        assert_eq!(d.finished(None), After::Resync);
        assert_eq!(d, driver(false, false, 0));
        assert_eq!(d.resync(Some(ts(1000)), true), Fetch::Delta(ts(1000)));
        assert_eq!(d, driver(true, false, 0));
        assert_eq!(
            d.finished(Some(&timeout())),
            After::Retry {
                attempt: 1,
                delay: Duration::from_secs(2)
            }
        );
        assert_eq!(d, driver(false, false, 1));
        // The retry (`RetrySync` → resync) fails again, then succeeds.
        assert_eq!(d.resync(Some(ts(1000)), true), Fetch::Delta(ts(1000)));
        assert_eq!(
            d.finished(Some(&timeout())),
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
            d.finished(Some(&timeout())),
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
        assert_eq!(d, driver(true, false, 1));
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
        ws.apply_message(msg("m1", "r1", 3000, "u1"));
        // r2: open but nothing loaded; r3: no timeline at all.
        let marks = room_marks(&ws, ["r1", "r2", "r3"]);
        assert_eq!(marks, vec![("r1".to_owned(), ts(3000))]);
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
}
