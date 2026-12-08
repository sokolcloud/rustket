//! The manual-selection inquiry queue (`docs/omnichannel.md` §5.1–5.2): a REST
//! snapshot (`livechat/inquiries.queuedForUser`) kept current by
//! `stream-livechat-inquiry-queue-observer` events.

use std::collections::{HashMap, HashSet};

use rocketchat::RcDate;
use rocketchat::models::{Inquiry, InquiryEventKind, InquiryStatus};
use rocketchat::session::{OmnichannelEvent, SessionEvent};

use super::permissions::settings;

/// `priorityWeight` of an inquiry without priority.
pub const NO_PRIORITY_WEIGHT: i64 = 99;
/// `estimatedWaitingTimeQueue` of an inquiry without SLA.
pub const NO_SLA_MINUTES: i64 = 9_999_999;

/// `Omnichannel_sorting_mechanism` (EE; absent on CE = `Timestamp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortMechanism {
    /// `ts ↑, _updatedAt ↓`.
    #[default]
    Timestamp,
    /// `priorityWeight ↑, ts ↑, _updatedAt ↓`.
    Priority,
    /// `estimatedWaitingTimeQueue ↑, ts ↑, _updatedAt ↓`.
    Slas,
}

impl SortMechanism {
    pub fn from_setting(v: Option<&str>) -> Self {
        match v {
            Some("Priority") => Self::Priority,
            Some("SLAs") => Self::Slas,
            _ => Self::Timestamp,
        }
    }
}

/// Who the queue is filtered for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueueContext {
    /// Current user id.
    pub me: String,
    /// Enabled departments of the agent.
    pub departments: HashSet<String>,
    pub sort: SortMechanism,
    /// `Livechat_guest_pool_max_number_incoming_livechats_displayed`; 0 = no cap.
    pub cap: usize,
}

/// What [`InquiryQueue::apply`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueUpdate {
    Unchanged,
    /// A new inquiry became visible (play the new-room sound).
    Inserted,
    Updated,
    Removed,
}

/// Returned by [`InquiryQueue::begin_snapshot`]; pass it to
/// [`InquiryQueue::apply_snapshot`] with the REST result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct SnapshotToken(u64);

/// Events applied while a snapshot request is in flight.
#[derive(Debug, Clone, Default, PartialEq)]
struct PendingSnapshot {
    generation: u64,
    events: Vec<(InquiryEventKind, Inquiry)>,
}

/// Queued inquiries visible to the agent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InquiryQueue {
    ctx: QueueContext,
    by_id: HashMap<String, Inquiry>,
    revision: u64,
    generation: u64,
    pending: Option<PendingSnapshot>,
}

fn ms(d: Option<RcDate>) -> i64 {
    d.map_or(0, |d| d.timestamp_millis())
}

impl InquiryQueue {
    pub fn new(ctx: QueueContext) -> Self {
        Self {
            ctx,
            ..Default::default()
        }
    }

    pub fn context(&self) -> &QueueContext {
        &self.ctx
    }

    /// Bumped on every visible change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// Number of inquiries [`Self::items`] returns (capped).
    pub fn shown_len(&self) -> usize {
        match self.ctx.cap {
            0 => self.by_id.len(),
            cap => self.by_id.len().min(cap),
        }
    }

    /// Empties the queue and abandons an in-flight snapshot.
    pub fn clear(&mut self) {
        self.pending = None;
        if !self.by_id.is_empty() {
            self.by_id.clear();
            self.revision += 1;
        }
    }

    /// Whether `inq` belongs into this agent's queue (the server's
    /// `queuedForUser` filter applied to stream events).
    pub fn is_visible(&self, inq: &Inquiry) -> bool {
        if inq.status != InquiryStatus::Queued || inq.id.is_empty() || inq.rid.is_empty() {
            return false;
        }
        if let Some(agent) = &inq.default_agent
            && !agent.agent_id.is_empty()
        {
            return agent.agent_id == self.ctx.me;
        }
        match inq.department.as_deref().filter(|d| !d.is_empty()) {
            Some(d) => self.ctx.departments.contains(d),
            None => true,
        }
    }

    /// Changes the context and drops inquiries that are no longer visible.
    /// Returns whether anything changed. (Newly visible ones need a reload.)
    pub fn set_context(&mut self, ctx: QueueContext) -> bool {
        if ctx == self.ctx {
            return false;
        }
        self.ctx = ctx;
        let ids: Vec<String> = self
            .by_id
            .values()
            .filter(|i| !self.is_visible(i))
            .map(|i| i.id.clone())
            .collect();
        for id in ids {
            self.by_id.remove(&id);
        }
        // Sort or cap may have changed even when nothing was dropped.
        self.revision += 1;
        true
    }

    /// Call right before requesting `queuedForUser` (after subscribing the
    /// streams): stream events applied from now on are recorded and re-applied
    /// on top of the snapshot, so an inquiry queued while the request is in
    /// flight is not lost. A newer call supersedes older tokens.
    pub fn begin_snapshot(&mut self) -> SnapshotToken {
        self.generation += 1;
        self.pending = Some(PendingSnapshot {
            generation: self.generation,
            events: Vec::new(),
        });
        SnapshotToken(self.generation)
    }

    /// Replaces the queue with the REST snapshot requested under `token`, then
    /// re-applies the events recorded since. A superseded token, or one
    /// abandoned by [`Self::clear`], is ignored. Returns whether the shown
    /// (capped) queue grew (new-room sound).
    pub fn apply_snapshot(&mut self, token: SnapshotToken, snapshot: Vec<Inquiry>) -> bool {
        let Some(pending) = self.pending.take_if(|p| p.generation == token.0) else {
            return false;
        };
        let before = self.shown_len();
        self.by_id.clear();
        for inq in snapshot {
            if self.is_visible(&inq) {
                self.insert_dedup(inq);
            }
        }
        for (kind, inq) in pending.events {
            self.apply(kind, inq);
        }
        self.revision += 1;
        self.shown_len() > before
    }

    /// [`Self::begin_snapshot`] and [`Self::apply_snapshot`] in one step, for a
    /// snapshot with no events in between (tests, fixtures).
    pub fn replace(&mut self, snapshot: Vec<Inquiry>) -> bool {
        let token = self.begin_snapshot();
        self.apply_snapshot(token, snapshot)
    }

    fn insert_dedup(&mut self, inq: Inquiry) {
        // One inquiry per room: a different id for the same room replaces it.
        let stale: Vec<String> = self
            .by_id
            .values()
            .filter(|o| o.rid == inq.rid && o.id != inq.id)
            .map(|o| o.id.clone())
            .collect();
        for id in stale {
            self.by_id.remove(&id);
        }
        self.by_id.insert(inq.id.clone(), inq);
    }

    /// Applies one stream event. `added` is treated like `changed`.
    pub fn apply(&mut self, kind: InquiryEventKind, inq: Inquiry) -> QueueUpdate {
        if let Some(p) = &mut self.pending {
            p.events.push((kind, inq.clone()));
        }
        if kind == InquiryEventKind::Removed || !self.is_visible(&inq) {
            return if self.by_id.remove(&inq.id).is_some() {
                self.revision += 1;
                QueueUpdate::Removed
            } else {
                QueueUpdate::Unchanged
            };
        }
        let update = match self.by_id.get(&inq.id) {
            Some(old) if *old == inq => return QueueUpdate::Unchanged,
            Some(old)
                if old.updated_at.is_some()
                    && inq.updated_at.is_some()
                    && inq.updated_at < old.updated_at =>
            {
                return QueueUpdate::Unchanged;
            }
            Some(_) => QueueUpdate::Updated,
            None => QueueUpdate::Inserted,
        };
        self.insert_dedup(inq);
        self.revision += 1;
        update
    }

    /// Applies a decoded session event; non-queue events are ignored.
    pub fn apply_event(&mut self, ev: &OmnichannelEvent) -> QueueUpdate {
        match ev {
            OmnichannelEvent::InquiryQueue { kind, inquiry, .. } => {
                self.apply(*kind, (**inquiry).clone())
            }
            _ => QueueUpdate::Unchanged,
        }
    }

    /// Visible inquiries, sorted by the mechanism and capped.
    pub fn items(&self) -> Vec<&Inquiry> {
        let mut v: Vec<&Inquiry> = self.by_id.values().collect();
        let sort = self.ctx.sort;
        v.sort_by(|a, b| {
            let primary = match sort {
                SortMechanism::Timestamp => std::cmp::Ordering::Equal,
                SortMechanism::Priority => a
                    .priority_weight
                    .unwrap_or(NO_PRIORITY_WEIGHT)
                    .cmp(&b.priority_weight.unwrap_or(NO_PRIORITY_WEIGHT)),
                SortMechanism::Slas => a
                    .estimated_waiting_time_queue
                    .unwrap_or(NO_SLA_MINUTES)
                    .cmp(&b.estimated_waiting_time_queue.unwrap_or(NO_SLA_MINUTES)),
            };
            primary
                .then_with(|| ms(a.ts).cmp(&ms(b.ts)))
                .then_with(|| ms(b.updated_at).cmp(&ms(a.updated_at)))
                .then_with(|| a.id.cmp(&b.id))
        });
        if self.ctx.cap > 0 {
            v.truncate(self.ctx.cap);
        }
        v
    }

    pub fn get(&self, id: &str) -> Option<&Inquiry> {
        self.by_id.get(id)
    }

    /// The queued inquiry of room `rid`.
    pub fn for_room(&self, rid: &str) -> Option<&Inquiry> {
        self.by_id.values().find(|i| i.rid == rid)
    }
}

/// Whether `ev` requires re-running the queue initialisation (departments,
/// `queuedForUser`, stream set): reconnect/resync, department membership, or
/// a change of the routing method, pool size or sort setting. Availability
/// changes are found by [`super::OmnichannelState::apply_event`] (comparing
/// the status of the `/me` the session re-read).
/// Role and permission changes are not listed: they only matter when they flip
/// [`super::OmnichannelState::wants_queue`], which `recompute` reports
/// ([`super::OmnichannelState::recompute_update`]).
pub fn needs_reinit(ev: &SessionEvent) -> bool {
    match ev {
        SessionEvent::Resync { .. } => true,
        SessionEvent::SettingChanged { setting, .. } => matches!(
            setting.id.as_str(),
            settings::ROUTING_METHOD | settings::POOL_MAX_DISPLAYED | settings::SORTING_MECHANISM
        ),
        _ => matches!(
            ev.omnichannel(),
            Some(OmnichannelEvent::DepartmentAgentChanged(_))
        ),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use rocketchat::models::SelectedAgent;

    fn ts(ms: i64) -> Option<RcDate> {
        RcDate::from_millis(ms)
    }

    fn inq(id: &str, rid: &str, t: i64) -> Inquiry {
        Inquiry {
            id: id.into(),
            rid: rid.into(),
            name: format!("Visitor {id}"),
            status: InquiryStatus::Queued,
            ts: ts(t),
            updated_at: ts(t),
            ..Default::default()
        }
    }

    fn ctx(depts: &[&str]) -> QueueContext {
        QueueContext {
            me: "me".into(),
            departments: depts.iter().map(|d| (*d).to_owned()).collect(),
            ..Default::default()
        }
    }

    fn ids(q: &InquiryQueue) -> Vec<&str> {
        q.items().iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn visibility_filter() {
        let q = InquiryQueue::new(ctx(&["d1"]));
        let mut i = inq("a", "r", 1);
        assert!(q.is_visible(&i), "no department: public");
        i.department = Some("d1".into());
        assert!(q.is_visible(&i));
        i.department = Some("d2".into());
        assert!(!q.is_visible(&i), "foreign department");
        i.department = None;
        i.default_agent = Some(SelectedAgent {
            agent_id: "other".into(),
            username: None,
        });
        assert!(!q.is_visible(&i), "another agent's default chat");
        i.default_agent = Some(SelectedAgent {
            agent_id: "me".into(),
            username: None,
        });
        i.department = Some("d2".into());
        assert!(q.is_visible(&i), "default agent wins over department");
        let mut t = inq("b", "r2", 1);
        t.status = InquiryStatus::Taken;
        assert!(!q.is_visible(&t));
        let mut v = inq("c", "r3", 1);
        v.status = InquiryStatus::Verifying;
        assert!(!q.is_visible(&v));
        assert!(!q.is_visible(&inq("d", "", 1)), "no rid: never a room");
        // Without departments, department inquiries are excluded (server rule).
        let q = InquiryQueue::new(ctx(&[]));
        let mut i = inq("a", "r", 1);
        i.department = Some("d1".into());
        assert!(!q.is_visible(&i));
    }

    #[test]
    fn events_and_dedupe() {
        let mut q = InquiryQueue::new(ctx(&["d1"]));
        assert_eq!(
            q.apply(InquiryEventKind::Added, inq("a", "r1", 10)),
            QueueUpdate::Inserted
        );
        assert_eq!(
            q.apply(InquiryEventKind::Changed, inq("a", "r1", 10)),
            QueueUpdate::Unchanged
        );
        let mut newer = inq("a", "r1", 10);
        newer.updated_at = ts(20);
        newer.message = Some("hi".into());
        assert_eq!(
            q.apply(InquiryEventKind::Changed, newer),
            QueueUpdate::Updated
        );
        // Older update is ignored.
        let mut older = inq("a", "r1", 10);
        older.updated_at = ts(15);
        older.message = Some("old".into());
        assert_eq!(
            q.apply(InquiryEventKind::Changed, older),
            QueueUpdate::Unchanged
        );
        assert_eq!(q.get("a").unwrap().message.as_deref(), Some("hi"));
        // Taken -> removed; removed twice is harmless (close sends it twice).
        let mut taken = inq("a", "r1", 10);
        taken.status = InquiryStatus::Taken;
        taken.updated_at = ts(30);
        assert_eq!(
            q.apply(InquiryEventKind::Changed, taken),
            QueueUpdate::Removed
        );
        assert_eq!(
            q.apply(InquiryEventKind::Removed, inq("a", "r1", 10)),
            QueueUpdate::Unchanged
        );
        // Re-queued after a return/forward: visible again.
        let mut requeued = inq("a", "r1", 10);
        requeued.updated_at = ts(40);
        assert_eq!(
            q.apply(InquiryEventKind::Changed, requeued),
            QueueUpdate::Inserted
        );
        // Same room, different inquiry id: replaced, not duplicated.
        assert_eq!(
            q.apply(InquiryEventKind::Changed, inq("b", "r1", 50)),
            QueueUpdate::Inserted
        );
        assert_eq!(ids(&q), ["b"]);
        assert_eq!(q.for_room("r1").unwrap().id, "b");
        // Moved to a foreign department: dropped.
        let mut moved = inq("b", "r1", 50);
        moved.department = Some("d9".into());
        moved.updated_at = ts(60);
        assert_eq!(
            q.apply(InquiryEventKind::Changed, moved),
            QueueUpdate::Removed
        );
        assert!(q.is_empty());
    }

    #[test]
    fn snapshot_sort_and_cap() {
        let mut q = InquiryQueue::new(ctx(&["d1"]));
        let mut foreign = inq("x", "rx", 1);
        foreign.department = Some("d2".into());
        let mut b = inq("b", "rb", 200);
        b.priority_weight = Some(1);
        b.estimated_waiting_time_queue = Some(5);
        let mut c = inq("c", "rc", 100);
        c.priority_weight = Some(3);
        let mut c2 = inq("c2", "rc2", 100);
        c2.updated_at = ts(500);
        q.replace(vec![inq("a", "ra", 300), b, c, c2, foreign]);
        assert_eq!(q.len(), 4);
        // Timestamp: ts ↑, then _updatedAt ↓.
        assert_eq!(ids(&q), ["c2", "c", "b", "a"]);
        let mut cx = q.context().clone();
        cx.sort = SortMechanism::Priority;
        q.set_context(cx.clone());
        assert_eq!(ids(&q), ["b", "c", "c2", "a"]);
        cx.sort = SortMechanism::Slas;
        q.set_context(cx.clone());
        assert_eq!(ids(&q), ["b", "c2", "c", "a"]);
        cx.cap = 2;
        q.set_context(cx.clone());
        assert_eq!(ids(&q), ["b", "c2"]);
        assert_eq!(q.len(), 4, "the cap only limits what is shown");
        // After leaving d1, d1 inquiries are not accepted.
        cx.departments.clear();
        q.set_context(cx);
        let mut d = inq("d", "rd", 1);
        d.department = Some("d1".into());
        q.apply(InquiryEventKind::Added, d);
        assert!(q.get("d").is_none());
        assert_eq!(
            SortMechanism::from_setting(Some("SLAs")),
            SortMechanism::Slas
        );
        assert_eq!(SortMechanism::from_setting(None), SortMechanism::Timestamp);
    }

    #[test]
    fn captured_snapshot() {
        let v = crate::test_util::fixture("omnichannel/inquiries_queued_for_user.json");
        let list: Vec<Inquiry> = serde_json::from_value(v["inquiries"].clone()).unwrap();
        let dept = list[0].department.clone().unwrap();
        let mut q = InquiryQueue::new(ctx(&[]));
        q.replace(list.clone());
        assert!(
            q.is_empty(),
            "department inquiry, agent without departments"
        );
        let mut q = InquiryQueue::new(ctx(&[dept.as_str()]));
        q.replace(list);
        assert_eq!(q.items()[0].rid, "CS2PFviwDBkDoQDWP");
    }

    #[test]
    fn snapshot_keeps_events_received_in_flight() {
        let mut q = InquiryQueue::new(ctx(&[]));
        let token = q.begin_snapshot();
        // Queued after the server built the response, delivered before it.
        assert_eq!(
            q.apply(InquiryEventKind::Added, inq("i1", "r1", 10)),
            QueueUpdate::Inserted
        );
        // Taken while in flight: the snapshot still lists it.
        q.apply(InquiryEventKind::Added, inq("i2", "r2", 5));
        let mut taken = inq("i2", "r2", 5);
        taken.status = InquiryStatus::Taken;
        taken.updated_at = ts(20);
        q.apply(InquiryEventKind::Changed, taken);
        assert!(q.apply_snapshot(token, vec![inq("i2", "r2", 5), inq("i0", "r0", 1)]));
        assert_eq!(ids(&q), ["i0", "i1"]);
        // Events after the snapshot are not recorded any more.
        q.apply(InquiryEventKind::Added, inq("i3", "r3", 30));
        assert_eq!(q.len(), 3);

        // A superseded or abandoned token is ignored.
        let old = q.begin_snapshot();
        let new = q.begin_snapshot();
        assert!(!q.apply_snapshot(old, vec![]));
        assert_eq!(q.len(), 3);
        q.clear();
        assert!(!q.apply_snapshot(new, vec![inq("x", "rx", 1)]));
        assert!(q.is_empty());
        // Growth is measured on the capped list.
        let mut q = InquiryQueue::new(QueueContext { cap: 1, ..ctx(&[]) });
        assert!(q.replace(vec![inq("a", "ra", 1)]));
        assert_eq!(q.shown_len(), 1);
        q.apply(InquiryEventKind::Added, inq("b", "rb", 2));
        assert_eq!(q.shown_len(), 1);
    }

    #[test]
    fn context_change_refilters() {
        let mut q = InquiryQueue::new(ctx(&["d1"]));
        let mut a = inq("a", "ra", 1);
        a.department = Some("d1".into());
        q.replace(vec![a, inq("b", "rb", 2)]);
        assert_eq!(q.len(), 2);
        assert!(q.set_context(ctx(&[])));
        assert_eq!(ids(&q), ["b"]);
        assert!(!q.set_context(ctx(&[])));
    }

    #[test]
    fn reinit_triggers() {
        use rocketchat::models::Setting;
        use rocketchat::session::{ChangeKind, ResyncReason};
        use serde_json::json;
        assert!(needs_reinit(&SessionEvent::Resync {
            reason: ResyncReason::Reconnected,
            complete: true,
        }));
        // Availability changes are detected by `OmnichannelState::apply_event`
        // (it compares the `/me` status); a raw `userData` is never trusted.
        assert!(!needs_reinit(&SessionEvent::UserData(
            json!({"type":"updated","diff":{"statusLivechat":"available"}})
        )));
        let setting = |id: &str| SessionEvent::SettingChanged {
            kind: ChangeKind::Updated,
            setting: Box::new(Setting {
                id: id.into(),
                ..Default::default()
            }),
            public: true,
        };
        assert!(needs_reinit(&setting(settings::POOL_MAX_DISPLAYED)));
        assert!(needs_reinit(&setting(settings::ROUTING_METHOD)));
        assert!(!needs_reinit(&setting("Site_Name")));
        assert!(!needs_reinit(&SessionEvent::RolesChanged(Box::new(
            rocketchat::session::RoleAssignment {
                kind: "added".into(),
                role: "moderator".into(),
                user: Some(rocketchat::models::UserRef {
                    id: "someone-else".into(),
                    username: None,
                    name: None,
                }),
                scope: Some("GENERAL".into()),
            }
        ))));
        assert!(needs_reinit(
            &rocketchat::session::decode_stream(
                "stream-notify-user",
                "u/departmentAgentData",
                json!([{"action":"removed","_id":"x","agentId":"u","departmentId":"d"}]),
            )
            .unwrap()
        ));
    }
}
