//! A room's notification settings as a phone shows and changes them
//! (`RoomDetails.notifications`, `Room.save_notifications`): the core's rules
//! and form (`rustket_core::room_notify`) without the fields for computers
//! and e-mail, which nothing here reads or sends.

use rustket_core::Workspace;
use rustket_core::room_notify::{self as core, Alert, Changes, NotificationPrefs};

/// What a phone is told of a room's messages (`mobilePushNotifications`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum PhoneAlert {
    /// The room has no value of its own: the account's preference counts.
    Default,
    All,
    Mentions,
    Nothing,
}

impl From<Alert> for PhoneAlert {
    fn from(a: Alert) -> Self {
        match a {
            Alert::Default => Self::Default,
            Alert::All => Self::All,
            Alert::Mentions => Self::Mentions,
            Alert::Nothing => Self::Nothing,
        }
    }
}

impl From<PhoneAlert> for Alert {
    fn from(a: PhoneAlert) -> Self {
        match a {
            PhoneAlert::Default => Self::Default,
            PhoneAlert::All => Self::All,
            PhoneAlert::Mentions => Self::Mentions,
            PhoneAlert::Nothing => Self::Nothing,
        }
    }
}

/// The user's notification settings of a room, as the account holds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Record)]
pub struct RoomNotifications {
    /// Off (`disableNotifications`): nothing on any device of the user, and
    /// `RoomRow.muted`.
    pub on: bool,
    /// `None`: the room has a value of its own that this version does not
    /// know. Show none as chosen; it stays until the user chooses one.
    pub phones: Option<PhoneAlert>,
    /// What `Default` means now; never `Default`, `None` when not known.
    pub phones_default: Option<PhoneAlert>,
    /// `@all` and `@here` do not count as mentions of the user
    /// (`muteGroupMentions`).
    pub mute_group_mentions: bool,
    pub show_counter: bool,
    pub show_mentions: bool,
}

/// What `Room.save_notifications` changes: each field the user changed,
/// `None` for the others. A field with the value the room has is not sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct RoomNotificationsChanges {
    #[uniffi(default)]
    pub on: Option<bool>,
    #[uniffi(default)]
    pub phones: Option<PhoneAlert>,
    #[uniffi(default)]
    pub mute_group_mentions: Option<bool>,
    #[uniffi(default)]
    pub show_counter: Option<bool>,
    #[uniffi(default)]
    pub show_mentions: Option<bool>,
}

impl From<RoomNotificationsChanges> for Changes {
    fn from(c: RoomNotificationsChanges) -> Self {
        Self {
            turn_on: c.on,
            mute_group_mentions: c.mute_group_mentions,
            show_counter: c.show_counter,
            show_mentions: c.show_mentions,
            mobile: c.phones.map(Alert::from),
        }
    }
}

/// The settings of `rid`; `None` where the desktop does not offer them (a
/// room the user is not in).
pub(crate) fn notifications(ws: &Workspace, rid: &str) -> Option<RoomNotifications> {
    if !core::offered(ws, rid) {
        return None;
    }
    let sub = ws.subscription(rid)?;
    let form = NotificationPrefs::from_subscription(sub);
    Some(RoomNotifications {
        on: form.turn_on,
        phones: core::known_mobile(sub).map(Into::into),
        phones_default: core::mobile_default(ws, sub).map(Into::into),
        mute_group_mentions: form.mute_group_mentions,
        show_counter: form.show_counter,
        show_mentions: form.show_mentions,
    })
}
