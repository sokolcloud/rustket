//! Read receipts (licensed module `message-read-receipt`): which messages get a
//! read mark, when the readers list is offered, and the list itself. Shared by
//! the desktop client and the mobile facade.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use rocketchat::RcDate;
use rocketchat::models::{Message, ReadReceipt, RoomType};

use crate::timeline::{DeliveryState, TimelineItem};
use crate::workspace::Workspace;

/// The read mark of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReadMark {
    /// Some members have not read it yet (`unread`).
    NotEveryone,
    /// Every member has read it.
    Everyone,
}

/// Whether room `rid` shows read receipts: the setting is on, the room is
/// known, not omnichannel, and federated only when federated receipts are
/// processed.
pub fn room_allows(ws: &Workspace, rid: &str) -> bool {
    let settings = ws.settings();
    if !settings.read_receipts_enabled() {
        return false;
    }
    let Some(entry) = ws.room(rid) else {
        return false;
    };
    if matches!(entry.room_type(), RoomType::Livechat | RoomType::Voip) {
        return false;
    }
    let federated = entry.room.as_ref().and_then(|r| r.federated) == Some(true);
    !federated || settings.federation_receipts()
}

/// A message the server keeps receipts for: sent, not a system message, not
/// an ephemeral one.
fn receipted(ws: &Workspace, m: &Message) -> bool {
    m.temp != Some(true) && !m.is_system() && !ws.is_ephemeral(&m.rid, &m.id)
}

/// The mark of `item`: `Some` for a sent, non-system, non-ephemeral message,
/// [`ReadMark::NotEveryone`] iff `unread == Some(true)`. The caller checked
/// [`room_allows`] (once per list).
pub fn mark(ws: &Workspace, item: &TimelineItem) -> Option<ReadMark> {
    let m = &item.message;
    if item.state != DeliveryState::Sent || !receipted(ws, m) {
        return None;
    }
    Some(if m.unread == Some(true) {
        ReadMark::NotEveryone
    } else {
        ReadMark::Everyone
    })
}

/// The "Read receipts" menu entry: the room allows receipts, the server
/// stores who read (`read_receipts_detailed`), and `m` would get a mark.
pub fn offers_list(ws: &Workspace, m: &Message) -> bool {
    room_allows(ws, &m.rid) && ws.settings().read_receipts_detailed() && receipted(ws, m)
}

/// Rows kept by [`Readers::new`].
pub const MAX_READERS: usize = 10_000;

/// The readers of one message.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Readers {
    pub rows: Vec<ReadReceipt>,
    /// Readers before the cap of [`MAX_READERS`].
    pub total: usize,
}

impl Readers {
    /// Deduplicated by `user_id` (earliest `ts` kept), `author_id` left out,
    /// sorted by `ts` (none last) then username (none last), at most [`MAX_READERS`] rows;
    /// `total` counts all.
    pub fn new(receipts: Vec<ReadReceipt>, author_id: &str) -> Self {
        let mut by_user: HashMap<String, ReadReceipt> = HashMap::new();
        for r in receipts {
            if r.user_id == author_id {
                continue;
            }
            match by_user.entry(r.user_id.clone()) {
                Entry::Vacant(e) => {
                    e.insert(r);
                }
                Entry::Occupied(mut e) => {
                    let earlier = match (r.ts, e.get().ts) {
                        (Some(new), Some(old)) => new < old,
                        (Some(_), None) => true,
                        (None, _) => false,
                    };
                    if earlier {
                        e.insert(r);
                    }
                }
            }
        }
        let mut rows: Vec<ReadReceipt> = by_user.into_values().collect();
        rows.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
        let total = rows.len();
        rows.truncate(MAX_READERS);
        Self { rows, total }
    }

    /// Rows whose username or name contains `filter`, case-folded; all when
    /// empty.
    pub fn matching<'a>(&'a self, filter: &'a str) -> impl Iterator<Item = &'a ReadReceipt> + 'a {
        let filter = filter.trim().to_lowercase();
        self.rows.iter().filter(move |r| {
            filter.is_empty()
                || r.user.as_ref().is_some_and(|u| {
                    [u.username.as_deref(), u.name.as_deref()]
                        .into_iter()
                        .flatten()
                        .any(|s| s.to_lowercase().contains(&filter))
                })
        })
    }
}

/// Time (none last), then username (none last), then user id for a stable order.
fn sort_key(r: &ReadReceipt) -> (bool, Option<RcDate>, bool, Option<&str>, &str) {
    let username = r.user.as_ref().and_then(|u| u.username.as_deref());
    (
        r.ts.is_none(),
        r.ts,
        username.is_none(),
        username,
        r.user_id.as_str(),
    )
}

/// What a failed readers request means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptsFailure {
    /// No licence, the module is off, or the server has no such endpoint.
    Unavailable,
    /// The message no longer exists.
    MessageGone,
    /// The user may not read the room.
    NoAccess,
    RateLimited,
    Other,
}

/// `error-action-not-allowed` or 404 → `Unavailable`; `error-invalid-message`
/// → `MessageGone`; `error-invalid-room` → `NoAccess`; rate limited →
/// `RateLimited`; anything else → `Other`.
pub fn classify(e: &rocketchat::Error) -> ReceiptsFailure {
    if matches!(e, rocketchat::Error::RateLimited { .. }) {
        return ReceiptsFailure::RateLimited;
    }
    match e.api_error_code() {
        Some("error-action-not-allowed") => ReceiptsFailure::Unavailable,
        Some("error-invalid-message") => ReceiptsFailure::MessageGone,
        Some("error-invalid-room") => ReceiptsFailure::NoAccess,
        _ if e.is_endpoint_not_found() => ReceiptsFailure::Unavailable,
        _ => ReceiptsFailure::Other,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::test_util::{fixture, me, msg, room, sub, ts};
    use crate::workspace::Change;
    use rocketchat::models::{Setting, UserRef};
    use serde_json::{Value, json};

    fn setting(ws: &mut Workspace, id: &str, v: Value) {
        ws.apply_setting(
            Change::Updated,
            Setting {
                id: id.into(),
                value: v,
                ..Default::default()
            },
        );
    }

    fn ws_with(t: RoomType) -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_me(me("me", "me"));
        ws.apply_subscription(Change::Inserted, sub("r", "room", t));
        ws.apply_room(Change::Inserted, room("r", "room", t));
        setting(&mut ws, "Message_Read_Receipt_Enabled", json!(true));
        ws
    }

    fn sent(m: Message) -> TimelineItem {
        TimelineItem {
            message: m,
            state: DeliveryState::Sent,
        }
    }

    fn receipt(id: &str, uid: &str, username: Option<&str>, ms: Option<i64>) -> ReadReceipt {
        ReadReceipt {
            id: id.into(),
            room_id: "r".into(),
            user_id: uid.into(),
            message_id: "m".into(),
            ts: ms.map(ts),
            user: username.map(|u| UserRef {
                id: uid.into(),
                username: Some(u.into()),
                name: Some(format!("Name {u}")),
            }),
        }
    }

    #[test]
    fn mark_follows_the_setting() {
        let mut ws = ws_with(RoomType::Channel);
        assert!(room_allows(&ws, "r"));
        assert!(!room_allows(&ws, "unknown"));
        setting(&mut ws, "Message_Read_Receipt_Enabled", json!(false));
        assert!(!room_allows(&ws, "r"));
        assert!(!Workspace::new().settings().read_receipts_enabled());
    }

    #[test]
    fn mark_unread_and_absent() {
        let ws = ws_with(RoomType::Channel);
        let mut m = msg("m", "r", 1000, "u");
        assert_eq!(mark(&ws, &sent(m.clone())), Some(ReadMark::Everyone));
        m.unread = Some(false);
        assert_eq!(mark(&ws, &sent(m.clone())), Some(ReadMark::Everyone));
        m.unread = Some(true);
        assert_eq!(mark(&ws, &sent(m)), Some(ReadMark::NotEveryone));
    }

    #[test]
    fn no_mark_for_system_pending_failed_ephemeral() {
        let mut ws = ws_with(RoomType::Channel);
        setting(&mut ws, "Message_Read_Receipt_Store_Users", json!(true));
        let mut system = msg("s", "r", 1000, "u");
        system.t = Some("uj".into());
        assert_eq!(mark(&ws, &sent(system.clone())), None);
        assert!(!offers_list(&ws, &system));
        let mut e2e = msg("e", "r", 1000, "u");
        e2e.t = Some("e2e".into());
        assert!(mark(&ws, &sent(e2e)).is_some());

        let mut pending = msg("p", "r", 1000, "me");
        pending.temp = Some(true);
        for state in [
            DeliveryState::Sending,
            DeliveryState::Failed { error: "x".into() },
        ] {
            let item = TimelineItem {
                message: pending.clone(),
                state,
            };
            assert_eq!(mark(&ws, &item), None);
        }
        assert!(!offers_list(&ws, &pending));
        let unsent = TimelineItem {
            message: msg("q", "r", 1000, "me"),
            state: DeliveryState::Sending,
        };
        assert_eq!(mark(&ws, &unsent), None);

        ws.open_room("r");
        ws.apply_ephemeral_message(msg("eph", "r", 2000, "u"));
        let eph = ws.timeline("r").unwrap().get("eph").unwrap().clone();
        assert!(ws.is_ephemeral("r", "eph"));
        assert_eq!(mark(&ws, &eph), None);
        assert!(!offers_list(&ws, &eph.message));
    }

    #[test]
    fn no_mark_in_omnichannel() {
        for t in [RoomType::Livechat, RoomType::Voip] {
            assert!(!room_allows(&ws_with(t), "r"), "{t:?}");
        }
        for t in [RoomType::Channel, RoomType::Private, RoomType::Direct] {
            assert!(room_allows(&ws_with(t), "r"), "{t:?}");
        }
    }

    #[test]
    fn federated_needs_edu_setting() {
        let mut ws = ws_with(RoomType::Channel);
        let mut r = room("r", "room", RoomType::Channel);
        r.federated = Some(true);
        ws.apply_room(Change::Updated, r);
        assert!(!room_allows(&ws, "r"));
        setting(
            &mut ws,
            "Federation_Service_EDU_Process_Receipt",
            json!(true),
        );
        assert!(room_allows(&ws, "r"));
    }

    #[test]
    fn marks_every_sender() {
        let ws = ws_with(RoomType::Channel);
        for uid in ["me", "someone"] {
            let mut m = msg("m", "r", 1000, uid);
            m.unread = Some(true);
            assert_eq!(mark(&ws, &sent(m)), Some(ReadMark::NotEveryone), "{uid}");
        }
    }

    #[test]
    fn list_needs_both_settings() {
        let mut ws = ws_with(RoomType::Channel);
        let m = msg("m", "r", 1000, "me");
        assert!(!offers_list(&ws, &m));
        setting(&mut ws, "Message_Read_Receipt_Store_Users", json!(true));
        assert!(offers_list(&ws, &m));
        setting(&mut ws, "Message_Read_Receipt_Enabled", json!(false));
        assert!(!offers_list(&ws, &m));
        let mut ws = ws_with(RoomType::Livechat);
        setting(&mut ws, "Message_Read_Receipt_Store_Users", json!(true));
        assert!(!offers_list(&ws, &m));
    }

    #[test]
    fn readers_sorted_deduped_without_author() {
        let list = vec![
            receipt("1", "carol", Some("carol"), Some(3000)),
            receipt("2", "bob", Some("bob"), Some(2000)),
            receipt("3", "nobody", None, None),
            receipt("4", "bob", Some("bob"), Some(1000)),
            receipt("5", "author", Some("author"), Some(500)),
            receipt("6", "alice", Some("alice"), Some(3000)),
            receipt("7", "dave", Some("dave"), None),
        ];
        let r = Readers::new(list, "author");
        let order: Vec<&str> = r.rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(order, ["4", "6", "1", "7", "3"]);
        assert_eq!(r.total, 5);

        // The synthetic server answer: five elements, four rows, bob twice.
        let c = rocketchat::models::lenient::counted::<ReadReceipt>(
            fixture("synthetic_chat_get_message_read_receipts.json")["receipts"].clone(),
        );
        let r = Readers::new(c.items, "uS3rI4dX5yZ6wV7tQ");
        let users: Vec<&str> = r.rows.iter().map(|r| r.user_id.as_str()).collect();
        assert_eq!(users, ["bO8bU5eR2iD4xY7zK", "dA4vE7uS9eR1iD3xQ"]);
        assert_eq!(
            r.rows[0].user.as_ref().unwrap().name.as_deref(),
            Some("Bob Builder")
        );
    }

    #[test]
    fn readers_capped_total_counts_all() {
        let list: Vec<ReadReceipt> = (0..MAX_READERS + 5)
            .map(|i| receipt(&i.to_string(), &format!("u{i}"), None, Some(i as i64)))
            .collect();
        let r = Readers::new(list, "none");
        assert_eq!(r.rows.len(), MAX_READERS);
        assert_eq!(r.total, MAX_READERS + 5);
        assert_eq!(r.rows[0].user_id, "u0");
    }

    #[test]
    fn readers_matching_folds_case_and_reads_name_and_username() {
        let mut list = vec![
            receipt("1", "a", Some("alice"), Some(1)),
            receipt("2", "b", Some("bob"), Some(2)),
            receipt("3", "n", None, Some(3)),
        ];
        list[1].user.as_mut().unwrap().name = Some("Robert Ölund".into());
        let r = Readers::new(list, "x");
        let ids = |f: &str| r.matching(f).map(|r| r.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(""), ["1", "2", "3"]);
        assert_eq!(ids("  "), ["1", "2", "3"]);
        assert_eq!(ids("ALI"), ["1"]);
        assert_eq!(ids("öLUND"), ["2"]);
        assert_eq!(ids("name"), ["1"]);
        assert!(ids("zzz").is_empty());
    }

    #[test]
    fn classify_error_codes() {
        let api = |status: u16, code: &str| rocketchat::Error::Api {
            status,
            error: None,
            error_type: Some(code.into()),
            message: None,
            details: None,
        };
        assert_eq!(
            classify(&api(400, "error-action-not-allowed")),
            ReceiptsFailure::Unavailable
        );
        assert_eq!(
            classify(&api(400, "error-invalid-message")),
            ReceiptsFailure::MessageGone
        );
        assert_eq!(
            classify(&api(400, "error-invalid-room")),
            ReceiptsFailure::NoAccess
        );
        assert_eq!(classify(&api(404, "x")), ReceiptsFailure::Unavailable);
        assert_eq!(
            classify(&rocketchat::Error::Status {
                status: 404,
                body: String::new()
            }),
            ReceiptsFailure::Unavailable
        );
        assert_eq!(
            classify(&rocketchat::Error::RateLimited {
                retry_after: None,
                message: None
            }),
            ReceiptsFailure::RateLimited
        );
        assert_eq!(classify(&api(400, "error-x")), ReceiptsFailure::Other);
        assert_eq!(classify(&api(401, "x")), ReceiptsFailure::Other);
    }
}
