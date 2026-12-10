//! Teams (`ITeam`, `ITeamMember`) as returned by the `teams.*` endpoints
//! (docs/teams-videoconf.md §1, §2).

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::{Room, RoomType, UserRef, UserStatus, lenient};
use crate::RcDate;
use crate::bound::{self, Bounded, GateError, Refused, RoomMarks, UserMarks};

/// `TeamType`: 0 public (main room `c`), 1 private (main room `p`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TeamType {
    #[default]
    Public,
    Private,
    Unknown(u8),
}

impl TeamType {
    pub fn code(self) -> u8 {
        match self {
            Self::Public => 0,
            Self::Private => 1,
            Self::Unknown(n) => n,
        }
    }

    pub fn from_code(n: u8) -> Self {
        match n {
            0 => Self::Public,
            1 => Self::Private,
            n => Self::Unknown(n),
        }
    }

    /// Type of the main room.
    pub fn room_type(self) -> RoomType {
        match self {
            Self::Private => RoomType::Private,
            _ => RoomType::Channel,
        }
    }
}

impl Serialize for TeamType {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u8(self.code())
    }
}

impl<'de> Deserialize<'de> for TeamType {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        Ok(v.as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .map_or(Self::Unknown(u8::MAX), Self::from_code))
    }
}

/// `ITeam` (`teams.create` → `team`, `teams.info` → `teamInfo`), gated
/// under `bound::TEAM` (also as the `flatten` part of [`TeamListItem`] and
/// [`UserTeam`]).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", default, rename_all = "camelCase")]
pub struct Team {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: TeamType,
    /// The main room.
    pub room_id: String,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub created_by: Option<UserRef>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub created_at: Option<RcDate>,
    #[serde(
        rename = "_updatedAt",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub updated_at: Option<RcDate>,
}

gated_model!(Team, crate::bound::TEAM);

/// Former name of [`Team`].
pub type TeamInfo = Team;

/// Entry of `teams.list` / `teams.listAll`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TeamListItem {
    #[serde(flatten)]
    pub team: Team,
    /// Child rooms (main room excluded).
    #[serde(deserialize_with = "lenient::opt")]
    pub rooms: Option<u64>,
    #[serde(deserialize_with = "lenient::opt")]
    pub number_of_users: Option<u64>,
}

/// `user` of a [`TeamMember`], bounded by its walk (`bound::TEAM_MEMBER_USER`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TeamMemberUser {
    #[serde(rename = "_id")]
    pub id: String,
    pub username: Option<String>,
    pub name: Option<String>,
    #[serde(deserialize_with = "lenient::opt")]
    pub status: Option<UserStatus>,
}

/// Entry of `teams.members`: a display variant of a user, gated under
/// `bound::TEAM_MEMBER` (marks dropped) after [`TeamMember::gate`] checked
/// `user._id`. The inherent `TeamMember::deserialize` is the derived code.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", default, rename_all = "camelCase")]
pub struct TeamMember {
    pub user: TeamMemberUser,
    /// Absent when the member has no team role.
    #[serde(deserialize_with = "lenient::vec")]
    pub roles: Vec<String>,
    /// Who added the member.
    #[serde(deserialize_with = "lenient::opt")]
    pub created_by: Option<UserRef>,
    #[serde(deserialize_with = "lenient::opt")]
    pub created_at: Option<RcDate>,
}

impl TeamMember {
    pub fn has_role(&self, role: &str) -> bool {
        self.roles.iter().any(|r| r == role)
    }

    /// The gate of a member: invalid when it is not an object; refused when
    /// `user._id` is absent, not a string or over [`bound::MAX_ID`] bytes (a
    /// member without an id cannot be acted on, and the walk of a nested
    /// object would only remove it), else walked under `bound::TEAM_MEMBER`.
    pub(crate) fn gate(v: Value) -> Result<Self, GateError> {
        if !v.is_object() {
            return Err(GateError::Invalid(serde::de::Error::invalid_type(
                serde::de::Unexpected::Other("not an object"),
                &"a team member",
            )));
        }
        let id = v.get("user").and_then(|u| u.get("_id"));
        let len = id.and_then(Value::as_str).map(str::len);
        if !len.is_some_and(|n| n <= bound::MAX_ID) {
            tracing::debug!(len, "team member refused");
            return Err(GateError::Refused(Refused {
                field: "user._id",
                len,
            }));
        }
        bound::from_value(v, &bound::TEAM_MEMBER)
    }
}

impl Bounded for TeamMember {
    type Marks = UserMarks;

    fn from_walked(value: Value, _marks: UserMarks, _weight: u32) -> serde_json::Result<Self> {
        Self::deserialize(value)
    }
}

/// The gate ([`TeamMember::gate`]) as `Deserialize`, as `gated_serde!` makes it.
impl<'de> Deserialize<'de> for TeamMember {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        Self::gate(v).map_err(|e| <D::Error as serde::de::Error>::custom(e.fixed_text()))
    }
}

impl Serialize for TeamMember {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, s)
    }
}

/// Entry of `teams.autocomplete` (a team **main room**: `id` is the room id):
/// a display variant of a room, gated under `bound::TEAM_AUTOCOMPLETE`
/// (marks dropped).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", default, rename_all = "camelCase")]
pub struct TeamAutocompleteItem {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: Option<String>,
    pub fname: Option<String>,
    pub t: RoomType,
    pub team_id: Option<String>,
    #[serde(rename = "avatarETag")]
    pub avatar_etag: Option<String>,
}

impl Bounded for TeamAutocompleteItem {
    type Marks = RoomMarks;

    fn from_walked(value: Value, _marks: RoomMarks, _weight: u32) -> serde_json::Result<Self> {
        Self::deserialize(value)
    }
}

gated_serde!(TeamAutocompleteItem, crate::bound::TEAM_AUTOCOMPLETE);

/// Entry of `teams.listRoomsOfUser`: a child room plus whether the user is its
/// only owner.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TeamRoomOfUser {
    #[serde(flatten)]
    pub room: Room,
    #[serde(deserialize_with = "lenient::or_default")]
    pub is_last_owner: bool,
}

/// Entry of `users.listTeams`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UserTeam {
    #[serde(flatten)]
    pub team: Team,
    #[serde(deserialize_with = "lenient::or_default")]
    pub is_owner: bool,
}

/// `team` / `parent` added by `rooms.info` for team rooms and discussions:
/// a display variant of a room, gated under `bound::ROOM_PARENT` (marks
/// dropped).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", default, rename_all = "camelCase")]
pub struct RoomParent {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: Option<String>,
    pub fname: Option<String>,
    pub t: RoomType,
    pub prid: Option<String>,
}

impl Bounded for RoomParent {
    type Marks = RoomMarks;

    fn from_walked(value: Value, _marks: RoomMarks, _weight: u32) -> serde_json::Result<Self> {
        Self::deserialize(value)
    }
}

gated_serde!(RoomParent, crate::bound::ROOM_PARENT);

impl RoomParent {
    pub fn display_name(&self) -> &str {
        self.fname
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(self.name.as_deref())
            .unwrap_or_default()
    }
}

/// `rooms.info` with the extras of team rooms and discussions.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RoomInfoExtended {
    pub room: Room,
    /// Team of a main or child room (`{_id, name, type, roomId}`).
    #[serde(deserialize_with = "lenient::opt")]
    pub team: Option<Team>,
    /// Main room of a child room, or the parent of a discussion.
    #[serde(deserialize_with = "lenient::opt")]
    pub parent: Option<RoomParent>,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    #[test]
    fn team_type_codes() {
        let t: Team = serde_json::from_value(json!({"_id": "t", "type": 1})).unwrap();
        assert_eq!(t.kind, TeamType::Private);
        assert_eq!(t.kind.room_type(), RoomType::Private);
        let t: Team = serde_json::from_value(json!({"_id": "t", "type": 7})).unwrap();
        assert_eq!(t.kind, TeamType::Unknown(7));
        let t: Team = serde_json::from_value(json!({"_id": "t", "type": "x"})).unwrap();
        assert!(matches!(t.kind, TeamType::Unknown(_)));
        assert_eq!(serde_json::to_value(TeamType::Public).unwrap(), json!(0));
    }

    #[test]
    fn member_roles_tolerant() {
        let m: TeamMember =
            serde_json::from_value(json!({"user": {"_id": "u", "status": "nope"}, "roles": null}))
                .unwrap();
        assert!(m.roles.is_empty());
        assert_eq!(m.user.status, Some(UserStatus::Unknown));
    }
}
