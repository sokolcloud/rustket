//! Omnichannel realtime events and on-demand stream subscriptions.
//!
//! The omnichannel streams (the inquiry queue, canned responses,
//! `stream-room-data`, `{uid}/departmentAgentData`, priority changes) are
//! decoded once in the pump into [`SessionEvent::Omnichannel`], their rooms
//! and inquiries through the gate ([`crate::bound::ROOM`],
//! [`crate::bound::INQUIRY`]), before the cap on [`SessionEvent::Unknown`]
//! applies. Agent availability arrives through [`SessionEvent::MeChanged`]
//! (see [`SessionEvent::agent_status`]).

use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::watch;

use super::events::{
    Gated, NotificationPayload, Over, SessionEvent, gate, id, label, name_within, streams,
};
use super::supervisor::{Registry, StreamSpec, StreamStatus};
use super::{Session, stream_error};
use crate::bound;
use crate::error::{Error, Result};
use crate::models::{
    AgentStatus, CannedResponse, DepartmentAgentChange, Inquiry, InquiryEventKind, Room, RoomType,
};

/// `{uid}/departmentAgentData` (in [`super::NOTIFY_USER_EVENTS`]).
pub const DEPARTMENT_AGENT_DATA: &str = "departmentAgentData";
/// `stream-notify-logged` event of EE priority changes (in [`super::NOTIFY_LOGGED_EVENTS`]).
pub const PRIORITY_CHANGED: &str = "omnichannel.priority-changed";
/// Key of [`streams::CANNED_RESPONSES`].
pub const CANNED_RESPONSES_KEY: &str = "canned-responses";

/// A decoded omnichannel realtime event.
#[derive(Debug, Clone, PartialEq)]
pub enum OmnichannelEvent {
    /// Queue event on `key` (`public`, `agent/{uid}`, `department/{id}`).
    /// `removed` may arrive twice for one close.
    InquiryQueue {
        key: String,
        kind: InquiryEventKind,
        inquiry: Box<Inquiry>,
    },
    /// The user's department membership changed (often delivered twice):
    /// re-initialise the queue.
    DepartmentAgentChanged(Box<DepartmentAgentChange>),
    /// EE canned response saved. With `agents` set, only those users are concerned.
    CannedResponseChanged {
        response: Box<CannedResponse>,
        agents: Option<Vec<String>>,
    },
    CannedResponseRemoved {
        id: String,
        agents: Option<Vec<String>>,
    },
    /// EE priority changed: refetch the priorities.
    PriorityChanged {
        id: String,
        client_action: bool,
        name: Option<String>,
    },
    /// `stream-room-data`: the full document of a watched room.
    RoomData(Box<Room>),
}

impl SessionEvent {
    /// The agent availability of the user re-read from `/me`
    /// ([`SessionEvent::MeChanged`]; no `statusLivechat` is not available).
    /// The raw `userData` is never trusted (other members can forge it).
    pub fn agent_status(&self) -> Option<AgentStatus> {
        match self {
            Self::MeChanged(me, _) => Some(me.status_livechat.unwrap_or(AgentStatus::NotAvailable)),
            _ => None,
        }
    }

    /// The omnichannel event, decoded in the pump.
    pub fn omnichannel(&self) -> Option<&OmnichannelEvent> {
        match self {
            Self::Omnichannel(e) => Some(e),
            _ => None,
        }
    }
}

impl NotificationPayload {
    /// The room to open, if any. Queued-inquiry notifications (manual routing)
    /// carry no `rid` (and `_id: ""`): never open room `""`.
    pub fn room_id(&self) -> Option<&str> {
        Some(self.rid.trim()).filter(|r| !r.is_empty())
    }

    /// A "new chat in queue" notification: omnichannel without a room id. Focus
    /// the queue instead of opening a room.
    pub fn is_queued_inquiry(&self) -> bool {
        self.room_id().is_none() && self.room_type == Some(RoomType::Livechat)
    }
}

fn parse<T: DeserializeOwned>(v: &Value) -> Option<T> {
    match T::deserialize(v) {
        Ok(t) => Some(t),
        Err(e) => {
            tracing::debug!(
                error = %crate::SafeJsonError(&e),
                ty = std::any::type_name::<T>(),
                "invalid omnichannel payload"
            );
            None
        }
    }
}

/// The typed event of an omnichannel stream ([`SessionEvent::Omnichannel`]):
/// [`Gated::Other`] for another stream or a payload that does not decode
/// (then `Unknown`, as before), [`Gated::Refused`] for a record the gate
/// refused or an id over its bound (no event).
///
/// `weight` gains the gate's weight of the record kept.
pub(super) fn decode_typed(
    collection: &str,
    event_name: &str,
    args: &[Value],
    weight: &mut u64,
) -> Gated {
    match decode(collection, event_name, args, weight) {
        Ok(Some(e)) => Gated::Event(SessionEvent::Omnichannel(e)),
        Ok(None) => Gated::Other,
        Err(Over) => Gated::Refused,
    }
}

/// Decodes the stream data of an omnichannel event as the pump does;
/// `None` for a refused record or a name over
/// [`MAX_EVENT_NAME`](super::events::MAX_EVENT_NAME) too.
pub fn decode_omnichannel(
    collection: &str,
    event_name: &str,
    args: &[Value],
) -> Option<OmnichannelEvent> {
    if !name_within(event_name) {
        return None;
    }
    decode(collection, event_name, args, &mut 0).ok().flatten()
}

/// A record of an omnichannel stream through its gate, its weight added to
/// `weight`.
fn gated<T: bound::Bounded>(
    v: &Value,
    p: &bound::Profile,
    weight: &mut u64,
) -> Result<Option<T>, Over> {
    match gate::<T>(v, p, weight) {
        Ok(t) => Ok(Some(t)),
        Err(Gated::Refused) => Err(Over),
        Err(_) => Ok(None),
    }
}

/// `agentsId` of a canned response event, read on the borrowed value: an
/// entry over [`bound::MAX_ID`] or not a string is dropped.
fn agent_ids(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter(|s| s.len() <= bound::MAX_ID)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn decode(
    collection: &str,
    event_name: &str,
    args: &[Value],
    weight: &mut u64,
) -> Result<Option<OmnichannelEvent>, Over> {
    let Some(first) = args.first() else {
        return Ok(None);
    };
    let ty = first.get("type").and_then(Value::as_str);
    Ok(match collection {
        streams::INQUIRY_QUEUE => {
            let Some(kind) = ty.and_then(InquiryEventKind::parse) else {
                return Ok(None);
            };
            gated::<Inquiry>(first, &bound::INQUIRY, weight)?
                .filter(|i| !i.id.is_empty())
                .map(|inquiry| OmnichannelEvent::InquiryQueue {
                    key: event_name.to_owned(),
                    kind,
                    inquiry: Box::new(inquiry),
                })
        }
        streams::CANNED_RESPONSES => {
            let agents = args.get(1).and_then(|m| m.get("agentsId")).map(agent_ids);
            match ty {
                Some("removed") => id(first.get("_id"), bound::MAX_ID)?
                    .filter(|s| !s.is_empty())
                    .map(|id| OmnichannelEvent::CannedResponseRemoved { id, agents }),
                Some("changed" | "added" | "inserted" | "updated") => {
                    id(first.get("_id"), bound::MAX_ID)?;
                    parse::<CannedResponse>(first)
                        .filter(|r| !r.id.is_empty())
                        .map(|response| OmnichannelEvent::CannedResponseChanged {
                            response: Box::new(response),
                            agents,
                        })
                }
                _ => None,
            }
        }
        streams::ROOM_DATA => gated::<Room>(first, &bound::ROOM, weight)?
            .filter(|r| !r.id.is_empty())
            .map(|r| OmnichannelEvent::RoomData(Box::new(r))),
        streams::NOTIFY_USER => {
            if event_name.split_once('/').map(|(_, k)| k) != Some(DEPARTMENT_AGENT_DATA) {
                return Ok(None);
            }
            for k in ["_id", "agentId", "departmentId"] {
                id(first.get(k), bound::MAX_ID)?;
            }
            parse::<DepartmentAgentChange>(first)
                .map(|c| OmnichannelEvent::DepartmentAgentChanged(Box::new(c)))
        }
        streams::NOTIFY_LOGGED if event_name == PRIORITY_CHANGED => {
            id(first.get("id"), bound::MAX_ID)?.map(|id| OmnichannelEvent::PriorityChanged {
                id,
                client_action: first
                    .get("clientAction")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                name: label(first.get("name")).0,
            })
        }
        _ => None,
    })
}

/// Inquiry queue keys the web client subscribes: `agent/{uid}`, `public` and
/// `department/{id}` for every enabled department of the agent.
pub fn inquiry_queue_subscriptions<'a>(
    uid: &str,
    departments: impl IntoIterator<Item = &'a str>,
) -> Vec<(&'static str, String)> {
    let mut out = vec![
        (streams::INQUIRY_QUEUE, format!("agent/{uid}")),
        (streams::INQUIRY_QUEUE, "public".to_owned()),
    ];
    out.extend(
        departments
            .into_iter()
            .filter(|d| !d.is_empty() && !d.contains('/'))
            .map(|d| (streams::INQUIRY_QUEUE, format!("department/{d}"))),
    );
    out
}

/// `stream-canned-responses` / `canned-responses`.
pub fn canned_responses_subscription() -> (&'static str, String) {
    (streams::CANNED_RESPONSES, CANNED_RESPONSES_KEY.to_owned())
}

/// `stream-room-data` / `{rid}` (rooms shown without a subscription).
pub fn room_data_subscription(rid: &str) -> (&'static str, String) {
    (streams::ROOM_DATA, rid.to_owned())
}

impl Session {
    /// Subscribes extra streams on demand (`(stream, event/key)` pairs, e.g. from
    /// [`inquiry_queue_subscriptions`]). Events arrive on the session's event
    /// stream until the returned guard is dropped; decode them with
    /// [`SessionEvent::omnichannel`].
    ///
    /// A `not-allowed` refusal is final for that stream (listed by
    /// [`StreamWatch::refused`], not retried); other failures are retried in the
    /// background. Fails only if every stream failed for another reason.
    pub async fn watch_streams(&self, list: &[(&'static str, String)]) -> Result<StreamWatch> {
        if let Some((s, e)) = list.iter().find(|(_, e)| e.is_empty()) {
            return Err(Error::Protocol(format!("invalid stream key {s}:{e:?}")));
        }
        let (stop, stop_rx) = watch::channel(());
        let mut ids = Vec::with_capacity(list.len());
        let mut names = Vec::with_capacity(list.len());
        for (stream, event) in list {
            let spec = StreamSpec {
                stream,
                event: event.clone(),
                optional: true,
                needs: None,
            };
            names.push(spec.name());
            ids.push(self.spawn_supervisor(spec, Some(stop_rx.clone())));
        }
        let watch = StreamWatch {
            ids,
            names,
            registry: Arc::clone(&self.core.registry),
            _stop: stop,
        };
        if watch.ids.is_empty() {
            return Ok(watch);
        }
        let mut conn = self.ddp.watch_state();
        let offline = async {
            let _ = conn.wait_for(|s| !s.is_connected()).await;
        };
        tokio::select! {
            r = self.wait_settled(&watch.ids) => r?,
            () = offline => {
                self.core.registry.commit(&watch.ids);
                return Ok(watch);
            }
        }
        let down = self.core.registry.down(Some(&watch.ids));
        if down.len() == watch.ids.len() {
            let status = watch
                .ids
                .first()
                .and_then(|id| self.core.registry.status(*id));
            return Err(stream_error(status));
        }
        if !down.is_empty() {
            tracing::warn!(missing = ?down, "some streams unavailable; retrying");
        }
        self.core.registry.commit(&watch.ids);
        Ok(watch)
    }
}

/// Keeps the subscriptions of [`Session::watch_streams`] alive; dropping it
/// unsubscribes.
#[derive(Debug)]
pub struct StreamWatch {
    ids: Vec<u64>,
    names: Vec<String>,
    registry: Arc<Registry>,
    _stop: watch::Sender<()>,
}

impl StreamWatch {
    /// `"<stream>:<key>"` of every watched stream.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Streams the server refused with `not-allowed` (not retried).
    pub fn refused(&self) -> Vec<String> {
        self.ids
            .iter()
            .zip(&self.names)
            .filter(|(id, _)| self.registry.status(**id) == Some(StreamStatus::Refused))
            .map(|(_, n)| n.clone())
            .collect()
    }

    /// Streams not currently subscribed and not refused (retried, or waiting for
    /// the connection).
    pub fn missing(&self) -> Vec<String> {
        self.registry.not_ready(&self.ids)
    }
}

impl Drop for StreamWatch {
    fn drop(&mut self) {
        self.registry.remove(&self.ids);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    /// A payload that does not parse is logged without its text.
    #[test]
    fn invalid_payloads_are_logged_without_their_text() {
        let logged = crate::json_error::captured_logs(|| {
            assert_eq!(parse::<u32>(&json!("SECRETMARK")), None);
        });
        assert!(logged.contains("invalid omnichannel payload"), "{logged}");
        assert!(!logged.contains("SECRETMARK"), "{logged}");
    }

    #[test]
    fn queue_keys() {
        let subs = inquiry_queue_subscriptions("u1", ["d1", "", "x/y"]);
        let keys: Vec<&str> = subs.iter().map(|(_, k)| k.as_str()).collect();
        assert_eq!(keys, ["agent/u1", "public", "department/d1"]);
        assert!(subs.iter().all(|(s, _)| *s == streams::INQUIRY_QUEUE));
    }

    #[test]
    fn canned_and_priority() {
        let ev = decode_omnichannel(
            streams::CANNED_RESPONSES,
            "canned-responses",
            &[
                json!({"type":"changed","_id":"c1","shortcut":"hi","text":"Hello","scope":"user","userId":"u"}),
                json!({"agentsId":["u","v"]}),
            ],
        )
        .unwrap();
        let OmnichannelEvent::CannedResponseChanged { response, agents } = ev else {
            panic!()
        };
        assert_eq!(response.shortcut, "hi");
        assert_eq!(agents.unwrap(), ["u", "v"]);
        let ev = decode_omnichannel(
            streams::CANNED_RESPONSES,
            "canned-responses",
            &[json!({"type":"removed","_id":"c1"})],
        );
        assert_eq!(
            ev,
            Some(OmnichannelEvent::CannedResponseRemoved {
                id: "c1".into(),
                agents: None
            })
        );
        let ev = decode_omnichannel(
            streams::NOTIFY_LOGGED,
            PRIORITY_CHANGED,
            &[json!({"id":"p1","clientAction":true})],
        );
        assert_eq!(
            ev,
            Some(OmnichannelEvent::PriorityChanged {
                id: "p1".into(),
                client_action: true,
                name: None
            })
        );
        assert!(decode_omnichannel(streams::NOTIFY_LOGGED, "user-status", &[json!([])]).is_none());
    }
}
