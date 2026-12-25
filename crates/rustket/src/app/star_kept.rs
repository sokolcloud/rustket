//! The paced star/unstar queue: "Move kept threads to Favorites" (Settings)
//! stars the parents of the signed-in accounts' kept threads, and Later's
//! "Remove done items" unstars messages, one at a time, paced for the
//! `chat.starMessage` / `chat.unStarMessage` rate limits (per IP and route,
//! by default 10 a minute, shared with the user's own stars). Failures are
//! reported together per job when the queue is empty.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use crate::i18n::t;
use iced::Task;
use rocketchat::models::Message as RcMessage;
use rustket_core::ServerId;
use rustket_core::later::{LaterEdit, LaterStatus, ts_ms};
use rustket_ui::widget::BannerKind;

use super::App;
use crate::error::Failure;
use crate::message::Message;
use crate::room::render::plural;

/// Time between two calls of the queue.
pub const STAR_INTERVAL: Duration = Duration::from_secs(7);
/// Pause after a rate-limit response without a reset time.
const RATE_LIMIT_PAUSE: Duration = Duration::from_secs(60);

/// Why a star change is queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StarJob {
    /// Star a kept thread's parent ("Move kept threads to Favorites").
    KeptThread,
    /// Unstar a done Later item ("Remove done items from Later").
    ClearDone,
}

/// One queued change.
#[derive(Debug, Clone)]
struct Queued {
    sid: ServerId,
    /// The session generation it was asked in: another account's change is
    /// not made.
    epoch: u64,
    rid: String,
    mid: String,
    job: StarJob,
    /// The message unstarred at once when it was queued (Later shows the
    /// change while the call waits its turn).
    shown: Option<Box<RcMessage>>,
}

impl Queued {
    fn same(&self, o: &Queued) -> bool {
        self.sid == o.sid && self.mid == o.mid && self.job == o.job
    }
}

/// Star changes waiting to be made.
#[derive(Debug, Default)]
pub struct StarKept {
    queue: VecDeque<Queued>,
    /// A pacing timer is pending.
    running: bool,
    not_before: Option<Instant>,
    failed: BTreeMap<StarJob, usize>,
}

impl StarKept {
    /// Whether changes of `job` wait (Settings shows its job as busy).
    pub fn has_job(&self, job: StarJob) -> bool {
        self.queue.iter().any(|q| q.job == job)
    }

    /// The session generations of what waits.
    #[cfg(test)]
    pub(super) fn waiting(&self) -> Vec<u64> {
        self.queue.iter().map(|q| q.epoch).collect()
    }

    /// Queues `q` once. The user's Later removals go before the kept
    /// threads' bulk job, which can take minutes.
    fn push(&mut self, q: Queued) {
        if self.queue.iter().any(|x| x.same(&q)) {
            return;
        }
        if q.job == StarJob::ClearDone {
            let at = self
                .queue
                .iter()
                .position(|x| x.job != StarJob::ClearDone)
                .unwrap_or(self.queue.len());
            self.queue.insert(at, q);
        } else {
            self.queue.push_back(q);
        }
    }

    /// Starts the pacing loop unless it runs.
    fn start(&mut self) -> Task<Message> {
        if self.running || self.queue.is_empty() {
            return Task::none();
        }
        self.running = true;
        Task::done(Message::StarKeptNext)
    }
}

impl App {
    /// Drops the changes of ended sign-ins, so that the same change asked
    /// again is not taken for one that waits already.
    fn forget_ended_stars(&mut self) {
        let servers = &self.servers;
        let current = |q: &Queued| servers.get(&q.sid).is_some_and(|s| s.is_current(q.epoch));
        self.star_kept.queue.retain(current);
    }

    /// Kept threads of signed-in account `sid` whose parent is not starred
    /// (as far as the sidebar knows: the starred-threads switch is on). A
    /// kept thread whose rid or tmid is over [`rocketchat::bound::MAX_ID`]
    /// bytes (stored by an older build) is left out, as the thread index
    /// leaves it out: it is never counted, queued or requested.
    pub(super) fn kept_unstarred(&self, sid: &ServerId) -> Vec<(String, String)> {
        let (Some(s), Some(entry)) = (self.servers.get(sid), self.config.server(sid)) else {
            return Vec::new();
        };
        let idx = s.workspace.thread_index();
        let id = |s: &str| s.len() <= rocketchat::bound::MAX_ID;
        entry
            .kept_threads()
            .filter(|k| id(&k.rid) && id(&k.tmid))
            .filter(|k| !idx.is_starred(&k.tmid) && s.workspace.subscription(&k.rid).is_some())
            .map(|k| (k.rid.clone(), k.tmid.clone()))
            .collect()
    }

    /// Queues the kept threads of every signed-in account with a session.
    pub(super) fn star_kept_threads(&mut self) -> Task<Message> {
        self.forget_ended_stars();
        let sids: Vec<ServerId> = self
            .servers
            .values()
            .filter(|s| s.session.is_some())
            .map(|s| s.id.clone())
            .collect();
        for sid in sids {
            let epoch = self.epoch_of(&sid);
            for (rid, tmid) in self.kept_unstarred(&sid) {
                self.star_kept.push(Queued {
                    sid: sid.clone(),
                    epoch,
                    rid,
                    mid: tmid,
                    job: StarJob::KeptThread,
                    shown: None,
                });
            }
        }
        self.star_kept.start()
    }

    /// Queues unstarring `(rid, mid)` of server `sid` (Later's "Remove done
    /// items", "Remove from Later").
    pub(super) fn queue_unstar(
        &mut self,
        sid: &ServerId,
        items: Vec<(String, String)>,
    ) -> Task<Message> {
        self.forget_ended_stars();
        let epoch = self.epoch_of(sid);
        for (rid, mid) in items {
            // Unstarred in the view at once; the call reverts a failure.
            let shown = self.servers.get_mut(sid).and_then(|s| {
                let m = s
                    .workspace
                    .later_index()
                    .starred()
                    .find(|m| m.id == mid)
                    .cloned()?;
                s.workspace.set_message_starred(&m, false);
                Some(Box::new(m))
            });
            self.star_kept.push(Queued {
                sid: sid.clone(),
                epoch,
                rid,
                mid,
                job: StarJob::ClearDone,
                shown,
            });
        }
        self.star_kept.start()
    }

    /// The pacing timer: makes the next queued change.
    pub(super) fn on_star_kept_next(&mut self) -> Task<Message> {
        let now = Instant::now();
        if let Some(at) = self.star_kept.not_before.filter(|at| *at > now) {
            return Task::perform(tokio::time::sleep(at - now), |_| Message::StarKeptNext);
        }
        while let Some(q) = self.star_kept.queue.pop_front() {
            let Some(s) = self.servers.get_mut(&q.sid) else {
                continue;
            };
            if !s.is_current(q.epoch) {
                continue;
            }
            if s.session.is_none() {
                // Signed out meanwhile: the view shows the star again.
                if let Some(m) = &q.shown {
                    s.workspace.set_message_starred(m, true);
                }
                continue;
            }
            let call = match q.job {
                StarJob::KeptThread => {
                    if s.workspace.thread_index().is_starred(&q.mid) {
                        continue;
                    }
                    self.star_thread_call(&q.sid, q.rid, q.mid, true, true)
                }
                StarJob::ClearDone => {
                    let m = match q.shown {
                        Some(m) => *m,
                        None => match unstar_target(&s.workspace, &q.mid) {
                            Some(m) => m,
                            None => continue,
                        },
                    };
                    self.star_message_call(&q.sid, m, false, Some(q.job))
                }
            };
            self.star_kept.not_before = Some(now + STAR_INTERVAL);
            let next = Task::perform(tokio::time::sleep(STAR_INTERVAL), |_| Message::StarKeptNext);
            return Task::batch([call, next]);
        }
        self.star_kept.running = false;
        self.star_kept.not_before = None;
        let failed = std::mem::take(&mut self.star_kept.failed);
        let tasks: Vec<_> = failed
            .into_iter()
            .filter(|(_, n)| *n > 0)
            .map(|(job, n)| {
                let title = match job {
                    StarJob::KeptThread => t!("sidebar.star_kept_failed", count = n),
                    StarJob::ClearDone => t!(
                        format!("later.clear_done_failed_{}", plural(n as u64)),
                        count = n
                    ),
                };
                self.toast(BannerKind::Error, title, String::new())
            })
            .collect();
        Task::batch(tasks)
    }

    /// Stars or unstars message `m`: Later shows the change right away, the
    /// realtime echo confirms it, a failure reverts it. `job`: queued.
    pub(super) fn star_message_call(
        &mut self,
        sid: &ServerId,
        m: RcMessage,
        on: bool,
        job: Option<StarJob>,
    ) -> Task<Message> {
        let Some(s) = self.servers.get_mut(sid) else {
            return Task::none();
        };
        let Some(rest) = s.session.as_ref().map(|h| h.rest().clone()) else {
            return Task::none();
        };
        s.workspace.set_message_starred(&m, on);
        let (sid, epoch) = (sid.clone(), s.generation);
        let mid = m.id.clone();
        let m = Box::new(m);
        Task::perform(
            async move {
                if on {
                    rest.star_message(&mid).await
                } else {
                    rest.unstar_message(&mid).await
                }
                .map_err(Failure::from)
            },
            move |result| Message::MessageStarred {
                sid: sid.clone(),
                epoch,
                m: m.clone(),
                on,
                job,
                result,
            },
        )
    }

    /// A star change of [`Self::star_message_call`] ended.
    pub(super) fn on_message_starred(
        &mut self,
        sid: ServerId,
        epoch: u64,
        m: RcMessage,
        on: bool,
        job: Option<StarJob>,
        result: Result<(), Failure>,
    ) -> Task<Message> {
        if !self.is_current(&sid, epoch) {
            return Task::none();
        }
        match result {
            Ok(()) => {
                if !on {
                    if let Some(s) = self.servers.get_mut(&sid) {
                        s.workspace.later_unstarred(&m.id);
                    }
                    return self.set_later(&sid, LaterEdit::Forget { mid: m.id });
                }
                Task::none()
            }
            Err(e) => {
                tracing::warn!(server = %sid, on, error = %e, "message star failed");
                if let Some(s) = self.servers.get_mut(&sid) {
                    s.workspace.set_message_starred(&m, !on);
                }
                if let Some(job) = job {
                    self.star_queue_failed(job, sid, m.rid, m.id, &e);
                    return Task::none();
                }
                self.toast(BannerKind::Error, t!("later.edit_failed"), e.user_text())
            }
        }
    }

    /// A queued star of a kept thread's parent was stored: Later archives it
    /// (moving threads to Favorites is a sidebar matter, not a to-do).
    pub(super) fn star_kept_done(
        &mut self,
        sid: &ServerId,
        rid: &str,
        tmid: &str,
    ) -> Task<Message> {
        if !rustket_core::service_sync::valid_id(rid) || !rustket_core::service_sync::valid_id(tmid)
        {
            return Task::none();
        }
        let ts = self.servers.get(sid).and_then(|s| {
            s.workspace
                .thread_index()
                .parent(tmid)
                .or_else(|| s.workspace.later_message(tmid))
                .and_then(ts_ms)
        });
        self.set_later(
            sid,
            LaterEdit::Status {
                rid: rid.to_owned(),
                mid: tmid.to_owned(),
                ts_ms: ts,
                status: LaterStatus::Archived,
            },
        )
    }

    /// A queued change failed (already reverted): a rate-limited one is
    /// tried again after the pause, others are counted for one message at
    /// the end.
    pub(super) fn star_queue_failed(
        &mut self,
        job: StarJob,
        sid: ServerId,
        rid: String,
        mid: String,
        e: &Failure,
    ) {
        if let rocketchat::Error::RateLimited { retry_after, .. } = e.error() {
            let wait = retry_after
                .unwrap_or(RATE_LIMIT_PAUSE)
                .min(crate::cache::MAX_RETRY_AFTER);
            self.star_kept.not_before = Some(Instant::now() + wait);
            let epoch = self.epoch_of(&sid);
            self.star_kept.queue.push_front(Queued {
                sid,
                epoch,
                rid,
                mid,
                job,
                shown: None,
            });
        } else {
            *self.star_kept.failed.entry(job).or_default() += 1;
        }
    }

    /// A queued star of a kept thread failed ([`Self::star_queue_failed`]).
    pub(super) fn star_kept_failed(
        &mut self,
        sid: ServerId,
        rid: String,
        tmid: String,
        e: &Failure,
    ) {
        self.star_queue_failed(StarJob::KeptThread, sid, rid, tmid, e);
    }
}

/// The message "Remove from Later" unstars: the Later index's copy, or for
/// a starred message dropped from memory for its weight a stand-in with its
/// ids (its row goes with the server's unstarred copy).
fn unstar_target(ws: &rustket_core::Workspace, mid: &str) -> Option<RcMessage> {
    let idx = ws.later_index();
    if let Some(m) = idx.starred().find(|m| m.id == mid) {
        return Some(m.clone());
    }
    idx.dropped_star(mid).map(|d| RcMessage {
        id: mid.to_owned(),
        rid: d.rid.clone(),
        tmid: d.tmid.clone(),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(mid: &str, job: StarJob) -> Queued {
        Queued {
            sid: ServerId("s".into()),
            epoch: 0,
            rid: "r".into(),
            mid: mid.into(),
            job,
            shown: None,
        }
    }

    /// "Remove from Later" of a starred message the Later index dropped for
    /// its weight still unstars it, by its ids.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_later_item_dropped_for_weight_can_still_be_removed() {
        use rustket_core::workspace::{Change, Workspace};
        let mut ws = Workspace::new();
        ws.apply_me(rocketchat::models::User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        });
        ws.apply_subscription(
            Change::Inserted,
            rocketchat::models::Subscription {
                rid: "r".into(),
                open: true,
                ..Default::default()
            },
        );
        ws.set_later_tracking(true);
        let star = |id: &str, ms: i64| {
            let mut m = RcMessage {
                id: id.into(),
                rid: "r".into(),
                tmid: Some("T".into()),
                ts: rocketchat::RcDate::from_millis(ms),
                weight: 40 * 1024 * 1024,
                ..Default::default()
            };
            m.starred = Some(vec![rocketchat::models::IdRef { id: "me".into() }]);
            m
        };
        ws.apply_later_messages(vec![star("old", 1), star("new", 2)]);
        assert!(ws.later_message("old").is_none());
        let m = unstar_target(&ws, "old").unwrap();
        assert_eq!(
            (m.id.as_str(), m.rid.as_str(), m.tmid.as_deref()),
            ("old", "r", Some("T"))
        );
        assert_eq!(unstar_target(&ws, "new").unwrap().weight, 40 * 1024 * 1024);
        assert!(unstar_target(&ws, "none").is_none());
    }

    /// The user's own unstar of a Later item dropped for its weight, once
    /// stored, removes its row from every tab at once, before any echo of
    /// the server; a failed unstar leaves the row as it was.
    #[tokio::test]
    #[allow(clippy::unwrap_used)]
    async fn an_unstarred_later_item_dropped_for_weight_leaves_at_once() {
        use rustket_core::workspace::LaterTab;
        let (mut app, sid) = super::super::rooms::tests::app();
        let star = |id: &str, ms: i64| {
            let mut m = RcMessage {
                id: id.into(),
                rid: "R1".into(),
                ts: rocketchat::RcDate::from_millis(ms),
                weight: 40 * 1024 * 1024,
                ..Default::default()
            };
            m.starred = Some(vec![rocketchat::models::IdRef { id: "me".into() }]);
            m
        };
        let rows = |app: &App| -> Vec<(LaterTab, String)> {
            let ws = &app.servers[&sid].workspace;
            LaterTab::ALL
                .iter()
                .flat_map(|t| ws.later_rows(*t).into_iter().map(move |r| (*t, r.mid)))
                .filter(|(_, mid)| mid == "old")
                .collect()
        };
        let epoch = {
            let s = app.servers.get_mut(&sid).unwrap();
            s.workspace.set_later_tracking(true);
            s.workspace
                .apply_later_messages(vec![star("old", 1), star("new", 2)]);
            assert!(s.workspace.later_index().dropped_star("old").is_some());
            s.generation
        };
        // Later's sync follows the signed-in account after an update.
        app.config.server_mut(&sid).unwrap().user_id = Some("me".into());
        let _ = app.update(Message::Noop);
        let _ = app.set_later(
            &sid,
            LaterEdit::Status {
                rid: "R1".into(),
                mid: "old".into(),
                ts_ms: Some(1),
                status: LaterStatus::Done,
            },
        );
        assert_eq!(rows(&app), [(LaterTab::Done, "old".to_owned())]);
        let m = unstar_target(&app.servers[&sid].workspace, "old").unwrap();
        // What `star_message_call` does before the request.
        app.servers
            .get_mut(&sid)
            .unwrap()
            .workspace
            .set_message_starred(&m, false);
        assert_eq!(rows(&app), [(LaterTab::Done, "old".to_owned())]);
        let starred = |result: Result<(), Failure>| Message::MessageStarred {
            sid: sid.clone(),
            epoch,
            m: Box::new(m.clone()),
            on: false,
            job: None,
            result,
        };
        let failed = Failure::from(rocketchat::Error::Api {
            status: 500,
            error: None,
            error_type: None,
            message: None,
            details: None,
        });
        let _ = app.update(starred(Err(failed)));
        assert_eq!(
            rows(&app),
            [(LaterTab::Done, "old".to_owned())],
            "a failed unstar leaves the row"
        );
        let _ = app.update(starred(Ok(())));
        assert!(rows(&app).is_empty(), "no row in any tab: {:?}", rows(&app));
        let ws = &app.servers[&sid].workspace;
        assert!(ws.later_index().dropped_star("old").is_none());
        assert!(ws.later_message("new").is_some(), "the other item stays");
    }

    /// Later removals go before the kept threads' bulk job (in their own
    /// order), and only that job makes the Settings button busy.
    #[test]
    fn later_removals_jump_the_bulk_job() {
        let mut k = StarKept::default();
        k.push(q("t1", StarJob::ClearDone));
        assert!(!k.has_job(StarJob::KeptThread));
        k.push(q("k1", StarJob::KeptThread));
        k.push(q("k2", StarJob::KeptThread));
        k.push(q("t2", StarJob::ClearDone));
        k.push(q("t2", StarJob::ClearDone));
        let order: Vec<&str> = k.queue.iter().map(|q| q.mid.as_str()).collect();
        assert_eq!(order, ["t1", "t2", "k1", "k2"]);
        assert!(k.has_job(StarJob::KeptThread));
    }

    /// A kept thread whose tmid or rid is over the id bound (a settings file
    /// of an older build), in a subscribed room, is neither counted for
    /// Settings nor queued (`kept_unstarred`), and the thread index holds
    /// neither id; an ordinary kept thread, and one whose tmid is exactly at
    /// the bound, still are.
    #[tokio::test]
    #[allow(clippy::unwrap_used)]
    async fn kept_threads_over_the_id_bound_are_not_starred() {
        use rocketchat::bound::MAX_ID;
        use rocketchat::models::{RoomType, Subscription};
        let (mut app, sid) = super::super::rooms::tests::app();
        let long_rid = "r".repeat(MAX_ID + 1);
        let long_tmid = "k".repeat(MAX_ID + 1);
        let at_bound = "b".repeat(MAX_ID);
        {
            let ws = &mut app.servers.get_mut(&sid).unwrap().workspace;
            ws.apply_subscription(
                rustket_core::workspace::Change::Inserted,
                Subscription {
                    id: "sub-long".into(),
                    rid: long_rid.clone(),
                    name: "long".into(),
                    t: RoomType::Channel,
                    open: true,
                    ..Default::default()
                },
            );
            assert!(ws.subscription(&long_rid).is_some());
        }
        {
            let e = app.config.server_mut(&sid).unwrap();
            e.user_id = Some("me".into());
            assert!(e.set_thread_kept("R1", &long_tmid, true));
            assert!(e.set_thread_kept(&long_rid, "K2", true));
            assert!(e.set_thread_kept("R1", "T", true));
            assert!(e.set_thread_kept("R1", &at_bound, true));
            assert_eq!(e.kept_threads().count(), 4, "the settings file keeps them");
        }
        // The config is mirrored into the index after an update.
        let _ = app.update(Message::Noop);
        let idx = app.servers[&sid].workspace.thread_index();
        let mut kept: Vec<(&str, &str)> = idx.kept().collect();
        kept.sort_unstable();
        assert_eq!(kept, [("R1", "T"), ("R1", at_bound.as_str())]);
        assert!(
            idx.starred()
                .all(|(r, t)| r.len() <= MAX_ID && t.len() <= MAX_ID)
        );
        assert!(!idx.is_starred(&long_tmid) && !idx.is_starred("K2"));
        let mut unstarred = app.kept_unstarred(&sid);
        unstarred.sort_unstable();
        assert_eq!(
            unstarred,
            [
                ("R1".to_owned(), "T".to_owned()),
                ("R1".to_owned(), at_bound.clone())
            ],
            "the Settings count is 2"
        );
    }
}
