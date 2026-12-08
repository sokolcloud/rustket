use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Message, RoomType, UserRef, lenient};
use crate::RcDate;
use crate::bound::{Bounded, Marks as _, RoomMarks};

/// IRoom (channels, groups, DMs, discussions, teams, omnichannel).
///
/// Every `Room` built from JSON passes the gate (`bound::ROOM`, design
/// §3.3): its `Deserialize` walks the value under the profile, so REST
/// slots, nested and generic contexts and the DDP pump are bounded too.
/// The derived code is kept through `remote = "Self"`: the inherent
/// `Room::deserialize` and `Room::serialize` are that derived code,
/// without the gate. Never call `Room::deserialize` on network or cached
/// data; use `serde_json` or `bound::from_value` / `from_ref` / `from_cache`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", default, rename_all = "camelCase")]
pub struct Room {
    #[serde(rename = "_id")]
    pub id: String,
    pub t: RoomType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub announcement: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ro: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encrypted: Option<bool>,
    #[serde(rename = "e2eKeyId", skip_serializing_if = "Option::is_none")]
    pub e2e_key_id: Option<String>,
    /// Members waiting for the room key (≤ 50); a hint for key distribution.
    #[serde(
        rename = "usersWaitingForE2EKeys",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt_vec"
    )]
    pub users_waiting_for_e2e_keys: Option<Vec<WaitingUser>>,
    /// Parent room of a discussion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_main: Option<bool>,
    /// Child room with auto-join: new team members are subscribed to it.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub team_default: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usernames: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uids: Option<Vec<String>>,
    /// The light last message (`bound::LAST_MESSAGE`); a refused one is `None`.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::bound::last_message"
    )]
    pub last_message: Option<Box<Message>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub lm: Option<RcDate>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub msgs: Option<u64>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub users_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unmuted: Option<Vec<String>>,
    /// `true`, `false` or a list of hidden system message types.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sys_mes: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub featured: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub broadcast: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub react_when_read_only: Option<bool>,
    /// Joining needs a code (`joinCode`) unless the user has
    /// `join-without-join-code`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub join_code_required: Option<bool>,
    #[serde(rename = "avatarETag", skip_serializing_if = "Option::is_none")]
    pub avatar_etag: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub u: Option<UserRef>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub ts: Option<RcDate>,
    #[serde(
        rename = "_updatedAt",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub updated_at: Option<RcDate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_fields: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub federated: Option<bool>,
    // Omnichannel (kept loose).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub served_by: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub department_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_hold: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Value>,
    // Omnichannel, typed (docs/omnichannel.md §1.2). Typed views of `v`,
    // `served_by` and `source`: `Room::visitor()` etc. in `omnichannel.rs`.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt_vec"
    )]
    pub tags: Option<Vec<String>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub queued_at: Option<RcDate>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub closed_at: Option<RcDate>,
    /// `user` or `visitor`.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub closer: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub closed_by: Option<UserRef>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub waiting_response: Option<bool>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub response_by: Option<super::ResponseBy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub livechat_data: Option<Value>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub contact_id: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub priority_id: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub priority_weight: Option<i64>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub sla_id: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub estimated_waiting_time_queue: Option<i64>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub verified: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript_request: Option<Value>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub pdf_transcript_file_id: Option<String>,
    /// What the gate cut (design §3.3.7). Stored under `_rustketBounded` in
    /// the cache only when not empty, so an ordinary room's JSON does not
    /// change; the last message's marks are in `last_message.bounded`, never
    /// here. Never read by the derived code (only `bound::from_cache` reads
    /// stored marks back).
    #[serde(
        rename = "_rustketBounded",
        skip_serializing_if = "RoomMarks::is_empty",
        skip_deserializing
    )]
    pub bounded: RoomMarks,
}

impl Bounded for Room {
    type Marks = RoomMarks;

    /// The derived code on the walked value (`Self::deserialize` here is the
    /// inherent one of `remote = "Self"`), then the marks. The walk derives
    /// the last message's marks into `marks.last_message`; they move into
    /// `last_message.bounded`, where the light message keeps them (its own
    /// walk inside the derived code saw it cut already and derived none), and
    /// are dropped with a refused or absent last message. The room's own go
    /// into `bounded`, which never holds last-message marks.
    fn from_walked(value: Value, mut marks: RoomMarks, _weight: u32) -> serde_json::Result<Self> {
        let mut room = Self::deserialize(value)?;
        let lm = std::mem::take(&mut marks.last_message);
        if let Some(m) = room.last_message.as_deref_mut() {
            m.bounded.merge(&lm);
        }
        room.bounded = marks;
        Ok(room)
    }
}

gated_serde!(Room, crate::bound::ROOM);

impl Room {
    /// `fname` if set, else `name`.
    pub fn display_name(&self) -> &str {
        self.fname
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(self.name.as_deref())
            .unwrap_or_default()
    }

    pub fn is_discussion(&self) -> bool {
        self.prid.is_some()
    }

    pub fn is_team(&self) -> bool {
        self.team_main == Some(true)
    }
}

/// Entry of `usersWaitingForE2EKeys`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WaitingUser {
    pub user_id: String,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub ts: Option<RcDate>,
}
