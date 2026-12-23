//! Tolerant serde models of Rocket.Chat payloads.

/// The gate under `$profile` as `$t`'s `Deserialize` (nested and generic
/// contexts pass it too) and the derived serializer as its `Serialize`, for
/// a model whose derived code is kept by `#[serde(remote = "Self")]`. The
/// inherent `$t::deserialize` is then that derived code without the gate:
/// only `Bounded::from_walked` and tests may call it. Errors are the fixed
/// texts of [`crate::bound::GateError::fixed_text`]; a refusal is told
/// apart by [`crate::bound::is_refusal`].
macro_rules! gated_serde {
    ($t:ty, $profile:expr) => {
        impl<'de> serde::Deserialize<'de> for $t {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
                crate::bound::from_value::<Self>(v, &$profile)
                    .map_err(|e| <D::Error as serde::de::Error>::custom(e.fixed_text()))
            }
        }

        /// The derived serializer (`_rustketBounded` only when there are marks).
        impl serde::Serialize for $t {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                Self::serialize(self, s)
            }
        }
    };
}

/// [`gated_serde!`] for a model with no marks (`#[serde(remote = "Self")]`):
/// its [`crate::bound::Bounded`] reads the walked value with the derived code.
macro_rules! gated_model {
    ($t:ty, $profile:expr) => {
        impl crate::bound::Bounded for $t {
            type Marks = ();

            fn from_walked(
                value: serde_json::Value,
                _marks: (),
                _weight: u32,
            ) -> serde_json::Result<Self> {
                Self::deserialize(value)
            }
        }

        gated_serde!($t, $profile);
    };
}

pub mod admin;
mod apps;
pub mod lenient;
pub mod md;
mod message;
mod misc;
mod omnichannel;
mod quote;
mod read_receipt;
mod room;
mod room_role;
mod search;
mod service_room;
mod settings;
mod subscription;
mod team;
mod user;
mod videoconf;

pub use apps::*;
pub use message::*;
pub use misc::*;
pub use omnichannel::*;
pub use quote::{lone_quote_address, quote_link_address, without_quote_links};
pub use read_receipt::*;
pub use room::*;
pub use room_role::*;
pub use search::*;
pub use service_room::*;
pub use settings::*;
pub use subscription::*;
pub use team::*;
pub use user::*;
pub use videoconf::*;

use serde::{Deserialize, Serialize};

use crate::RcDate;

/// `{_id, username, name}` as embedded in messages, rooms and subscriptions.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UserRef {
    #[serde(rename = "_id")]
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Room type `t`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum RoomType {
    /// Public channel.
    #[serde(rename = "c")]
    #[default]
    Channel,
    /// Private group.
    #[serde(rename = "p")]
    Private,
    /// Direct message (1:1 or group DM).
    #[serde(rename = "d")]
    Direct,
    /// Omnichannel (livechat).
    #[serde(rename = "l")]
    Livechat,
    /// Omnichannel VoIP.
    #[serde(rename = "v")]
    Voip,
    #[serde(other)]
    Unknown,
}

impl RoomType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Channel => "c",
            Self::Private => "p",
            Self::Direct => "d",
            Self::Livechat => "l",
            Self::Voip => "v",
            Self::Unknown => "",
        }
    }
}

/// Paging fields returned by list endpoints, flattened next to the item array.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Paging {
    pub count: u64,
    pub offset: u64,
    pub total: u64,
}

/// A page of items. `items` holds the endpoint-specific array (`messages`, `members`, …).
/// Invalid elements are skipped: decide on more pages with `raw_len`, not `items.len()`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Paginated<T> {
    pub items: Vec<T>,
    pub count: u64,
    pub offset: u64,
    pub total: u64,
    /// Elements the server returned (including refused and dropped ones).
    pub raw_len: usize,
    /// Elements kept out by the client's bounds (see [`lenient::Counted`]).
    pub refused: usize,
    /// Elements skipped because they failed to parse.
    pub dropped: usize,
}

impl<T> Paginated<T> {
    pub(crate) fn from_counted(
        c: lenient::Counted<T>,
        count: u64,
        offset: u64,
        total: u64,
    ) -> Self {
        Self {
            items: c.items,
            count,
            offset,
            total,
            raw_len: c.raw_len,
            refused: c.refused,
            dropped: c.dropped,
        }
    }
}

impl<T> Paginated<T> {
    pub fn has_more(&self) -> bool {
        self.offset + (self.raw_len as u64) < self.total
    }
}

/// `{update: [...], remove: [...]}` delta responses (`updatedSince`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    from = "RawUpdatedSince",
    bound(deserialize = "T: serde::de::DeserializeOwned, R: serde::de::DeserializeOwned")
)]
pub struct UpdatedSince<T, R = Removed> {
    /// Invalid entries are skipped (logged at warn), so one bad room never fails the list.
    pub update: Vec<T>,
    pub remove: Vec<R>,
    /// Number of `update`/`remove` entries kept out by the client's bounds
    /// (see [`lenient::Counted`]).
    #[serde(skip)]
    pub refused: usize,
    /// Number of `update`/`remove` entries skipped because they failed to parse.
    #[serde(skip)]
    pub dropped: usize,
    /// The newest `_updatedAt` of every `update`/`remove` entry read,
    /// refused and dropped ones included.
    #[serde(skip)]
    pub raw_newest_updated: Option<RcDate>,
}

impl<T, R> Default for UpdatedSince<T, R> {
    fn default() -> Self {
        Self {
            update: Vec::new(),
            remove: Vec::new(),
            refused: 0,
            dropped: 0,
            raw_newest_updated: None,
        }
    }
}

impl<T, R> UpdatedSince<T, R> {
    pub(crate) fn from_counted(update: lenient::Counted<T>, remove: lenient::Counted<R>) -> Self {
        Self {
            refused: update.refused + remove.refused,
            dropped: update.dropped + remove.dropped,
            raw_newest_updated: update.raw_newest_updated.max(remove.raw_newest_updated),
            update: update.items,
            remove: remove.items,
        }
    }
}

#[derive(Deserialize)]
#[doc(hidden)]
pub struct RawUpdatedSince {
    #[serde(default)]
    update: serde_json::Value,
    #[serde(default)]
    remove: serde_json::Value,
}

impl<T: serde::de::DeserializeOwned, R: serde::de::DeserializeOwned> From<RawUpdatedSince>
    for UpdatedSince<T, R>
{
    fn from(raw: RawUpdatedSince) -> Self {
        Self::from_counted(lenient::counted(raw.update), lenient::counted(raw.remove))
    }
}

/// An entry of a `remove` list: at least `_id`, often `_deletedAt`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Removed {
    #[serde(rename = "_id")]
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rid: Option<String>,
    #[serde(
        rename = "_deletedAt",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub deleted_at: Option<RcDate>,
}

/// Deserialises a `null` as the default value.
pub(crate) fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}
