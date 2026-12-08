use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::RcDate;
use crate::bound::{Bounded, Marks as _, UserMarks};

/// Presence status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserStatus {
    Online,
    Away,
    Busy,
    #[default]
    Offline,
    #[serde(other)]
    Unknown,
}

impl UserStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Away => "away",
            Self::Busy => "busy",
            Self::Offline | Self::Unknown => "offline",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Email {
    pub address: String,
    pub verified: bool,
}

/// IUser as returned by `users.info`, `me`, login (`data.me`), presence lists, ….
///
/// Every `User` built from JSON passes the gate (`bound::USER`, design
/// §3.3): its `Deserialize` walks the value under the profile, so REST
/// slots, nested and generic contexts and the DDP pump are bounded too (`Me` is this type).
/// The derived code is kept through `remote = "Self"`: the inherent
/// `User::deserialize` and `User::serialize` are that derived code,
/// without the gate. Never call `User::deserialize` on network or cached
/// data; use `serde_json` or `bound::from_value` / `from_ref` / `from_cache`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", default, rename_all = "camelCase")]
pub struct User {
    #[serde(rename = "_id")]
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<UserStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_text: Option<String>,
    /// `me`: the status the user chose (the shown `status` follows the
    /// connections: "offline" without one).
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::lenient::opt"
    )]
    pub status_default: Option<UserStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_connection: Option<String>,
    /// When the server clears the custom status (Rocket.Chat 8.6+; REST
    /// sends an ISO string, streams `{"$date": ms}`).
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::lenient::opt"
    )]
    pub status_expires_at: Option<RcDate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roles: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emails: Option<Vec<Email>>,
    /// `me` only: primary e-mail.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(rename = "avatarETag", skip_serializing_if = "Option::is_none")]
    pub avatar_etag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utc_offset: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_fields: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<UserSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub services: Option<UserServices>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub require_password_change: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_oauth_user: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bio: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<RcDate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_login: Option<RcDate>,
    #[serde(rename = "_updatedAt", skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<RcDate>,
    /// Public E2E key (`e2e.getUsersOfRoomWithoutKey` etc.).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub e2e: Option<Value>,
    /// Omnichannel agent availability (`me` of a `livechat-agent`).
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::lenient::opt"
    )]
    pub status_livechat: Option<super::AgentStatus>,
    /// The availability was last changed by the server (logout, business hours).
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::lenient::opt"
    )]
    pub livechat_status_system_modified: Option<bool>,
    /// What the gate cut (design §3.3.7), under `_rustketBounded` in the
    /// cache only when not empty; set by the gate, read back only by
    /// `bound::from_cache`.
    #[serde(
        rename = "_rustketBounded",
        skip_serializing_if = "UserMarks::is_empty",
        skip_deserializing
    )]
    pub bounded: UserMarks,
}

impl Bounded for User {
    type Marks = UserMarks;

    /// The derived code on the walked value (`Self::deserialize` here is the
    /// inherent one of `remote = "Self"`), then the marks.
    fn from_walked(value: Value, marks: UserMarks, _weight: u32) -> serde_json::Result<Self> {
        let mut u = Self::deserialize(value)?;
        u.bounded = marks;
        Ok(u)
    }
}

gated_serde!(User, crate::bound::USER);

/// The logged-in user (`/api/v1/me`).
pub type Me = User;

impl User {
    pub fn display_name(&self) -> &str {
        self.name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(self.username.as_deref())
            .unwrap_or(&self.id)
    }

    pub fn has_role(&self, role: &str) -> bool {
        self.roles
            .as_ref()
            .is_some_and(|r| r.iter().any(|x| x == role))
    }

    pub fn preferences(&self) -> Option<&serde_json::Map<String, Value>> {
        self.settings.as_ref()?.preferences.as_ref()
    }

    pub fn totp_enabled(&self) -> bool {
        self.services
            .as_ref()
            .and_then(|s| s.totp.as_ref())
            .is_some_and(|t| t.enabled)
    }

    pub fn email_2fa_enabled(&self) -> bool {
        self.services
            .as_ref()
            .and_then(|s| s.email2fa.as_ref())
            .is_some_and(|t| t.enabled)
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UserSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<Value>,
    /// Preferences map (`sendOnEnter`, `desktopNotifications`, `sidebarSortby`, …).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preferences: Option<serde_json::Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UserServices {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub totp: Option<Enabled>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email2fa: Option<Enabled>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Enabled {
    pub enabled: bool,
}
