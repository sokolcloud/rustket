//! A room's own notification settings (`rooms.saveNotification`): where they
//! are offered, what the user's subscription holds of them, and the bodies
//! that change them.
//!
//! The server takes the fields of a body one by one
//! (`saveNotificationSettings`): one that is not named keeps its value, so a
//! client that shows only some of them ([`Changes`]) leaves the others as
//! they are, also a value it does not know.

use rocketchat::models::Subscription;
use rocketchat::{RestClient, Result};
use serde_json::{Map, Value, json};

use crate::Workspace;

/// Alert level of a notification channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Alert {
    #[default]
    Default,
    All,
    Mentions,
    Nothing,
}

impl Alert {
    pub const ALL: [Alert; 4] = [Self::Default, Self::All, Self::Mentions, Self::Nothing];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::All => "all",
            Self::Mentions => "mentions",
            Self::Nothing => "nothing",
        }
    }

    fn level(value: &str) -> Option<Self> {
        match value {
            "all" => Some(Self::All),
            "mentions" => Some(Self::Mentions),
            "nothing" => Some(Self::Nothing),
            _ => None,
        }
    }

    /// The web client's rule: the subscription value counts only when its
    /// origin is `subscription`. `None`: the room has a value of its own
    /// that this client does not know.
    pub fn known(origin: Option<&str>, value: Option<&str>) -> Option<Self> {
        match (origin, value) {
            (Some("subscription"), Some("default" | "") | None) => Some(Self::Default),
            (Some("subscription"), Some(v)) => Self::level(v),
            _ => Some(Self::Default),
        }
    }

    /// [`Self::known`], a value this client does not know as the default.
    pub fn from_sub(origin: Option<&str>, value: Option<&str>) -> Self {
        Self::known(origin, value).unwrap_or_default()
    }
}

/// The notification form, as loaded from the subscription.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NotificationPrefs {
    pub turn_on: bool,
    pub mute_group_mentions: bool,
    pub show_counter: bool,
    pub show_mentions: bool,
    pub desktop: Alert,
    pub mobile: Alert,
    pub email: Alert,
    /// `none`, `default` or a custom sound id.
    pub sound: String,
}

fn flag(b: bool) -> &'static str {
    if b { "1" } else { "0" }
}

impl NotificationPrefs {
    pub fn from_subscription(s: &Subscription) -> Self {
        Self {
            turn_on: s.disable_notifications != Some(true),
            mute_group_mentions: s.mute_group_mentions == Some(true),
            show_counter: s.hide_unread_status != Some(true),
            show_mentions: s.hide_mention_status != Some(true),
            desktop: Alert::from_sub(
                s.desktop_pref_origin.as_deref(),
                s.desktop_notifications.as_deref(),
            ),
            mobile: Alert::from_sub(
                s.mobile_pref_origin.as_deref(),
                s.mobile_push_notifications.as_deref(),
            ),
            email: Alert::from_sub(
                s.email_pref_origin.as_deref(),
                s.email_notifications.as_deref(),
            ),
            sound: s
                .audio_notification_value
                .clone()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "default".into()),
        }
    }

    /// Body of `rooms.saveNotification` with every field (flags are
    /// `"0"`/`"1"` strings).
    pub fn payload(&self, rid: &str) -> Value {
        json!({
            "roomId": rid,
            "notifications": {
                "disableNotifications": flag(!self.turn_on),
                "muteGroupMentions": flag(self.mute_group_mentions),
                "hideUnreadStatus": flag(!self.show_counter),
                "hideMentionStatus": flag(!self.show_mentions),
                "desktopNotifications": self.desktop.as_str(),
                "audioNotificationValue": self.sound,
                "mobilePushNotifications": self.mobile.as_str(),
                "emailNotifications": self.email.as_str(),
            }
        })
    }
}

/// A change of some of the settings: only the fields that are `Some`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Changes {
    pub turn_on: Option<bool>,
    pub mute_group_mentions: Option<bool>,
    pub show_counter: Option<bool>,
    pub show_mentions: Option<bool>,
    pub mobile: Option<Alert>,
}

impl Changes {
    /// Those of the changes that `s` does not hold already. A value of the
    /// room that this client does not know differs from every one it does.
    #[must_use]
    pub fn differing(self, s: &Subscription) -> Self {
        let now = NotificationPrefs::from_subscription(s);
        let mobile = known_mobile(s);
        Self {
            turn_on: self.turn_on.filter(|v| *v != now.turn_on),
            mute_group_mentions: self
                .mute_group_mentions
                .filter(|v| *v != now.mute_group_mentions),
            show_counter: self.show_counter.filter(|v| *v != now.show_counter),
            show_mentions: self.show_mentions.filter(|v| *v != now.show_mentions),
            mobile: self.mobile.filter(|v| Some(*v) != mobile),
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Body of `rooms.saveNotification` with these fields only.
    pub fn payload(&self, rid: &str) -> Value {
        let flags = [
            ("disableNotifications", self.turn_on.map(|v| !v)),
            ("muteGroupMentions", self.mute_group_mentions),
            ("hideUnreadStatus", self.show_counter.map(|v| !v)),
            ("hideMentionStatus", self.show_mentions.map(|v| !v)),
        ];
        let mut fields: Map<String, Value> = flags
            .into_iter()
            .filter_map(|(k, v)| Some((k.to_owned(), flag(v?).into())))
            .collect();
        if let Some(a) = self.mobile {
            fields.insert("mobilePushNotifications".into(), a.as_str().into());
        }
        json!({"roomId": rid, "notifications": fields})
    }

    /// `s` as the server has it once it carried the changes out. Of the
    /// default only that the room has no value of its own is known.
    pub fn apply(&self, s: &mut Subscription) {
        if let Some(v) = self.turn_on {
            s.disable_notifications = Some(!v);
        }
        if let Some(v) = self.mute_group_mentions {
            s.mute_group_mentions = Some(v);
        }
        if let Some(v) = self.show_counter {
            s.hide_unread_status = Some(!v);
        }
        if let Some(v) = self.show_mentions {
            s.hide_mention_status = Some(!v);
        }
        if let Some(a) = self.mobile {
            let own = a != Alert::Default;
            s.mobile_pref_origin = own.then(|| "subscription".to_owned());
            s.mobile_push_notifications = own.then(|| a.as_str().to_owned());
        }
    }
}

/// Whether the room's notification settings are offered: the user's own
/// subscription holds them, whatever the room's type or state.
pub fn offered(ws: &Workspace, rid: &str) -> bool {
    ws.subscription(rid).is_some()
}

/// The room's own alert for phones, `None` for a value not known here.
pub fn known_mobile(s: &Subscription) -> Option<Alert> {
    Alert::known(
        s.mobile_pref_origin.as_deref(),
        s.mobile_push_notifications.as_deref(),
    )
}

/// What [`Alert::Default`] means for phones in the room of `s` now (never
/// `Default`): the user's preference (as the server copied it to the
/// subscription, else as `/me` has it), else the server's setting; the order
/// of the server's `getUserNotificationPreference`. `None` when not known.
pub fn mobile_default(ws: &Workspace, s: &Subscription) -> Option<Alert> {
    let copied = (s.mobile_pref_origin.as_deref() == Some("user"))
        .then_some(s.mobile_push_notifications.as_deref())
        .flatten();
    let own = || {
        ws.me()
            .and_then(|m| m.preferences())
            .and_then(|p| p.get("pushNotifications"))
            .and_then(|v| v.as_str())
            .filter(|v| *v != "default")
    };
    let server = || {
        ws.settings()
            .str("Accounts_Default_User_Preferences_pushNotifications")
    };
    Alert::level(copied.or_else(own).or_else(server)?)
}

/// `rooms.saveNotification` with `body` ([`NotificationPrefs::payload`],
/// [`Changes::payload`]).
pub async fn save(rest: RestClient, body: Value) -> Result<()> {
    rest.post_ok("rooms.saveNotification", &body).await
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::Change;

    fn sub(extra: Value) -> Subscription {
        let mut v = json!({"_id": "s", "rid": "r", "name": "n", "t": "c", "u": {"_id": "u"}});
        for (k, e) in extra.as_object().unwrap() {
            v[k] = e.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn notification_prefs_roundtrip() {
        let p = NotificationPrefs::from_subscription(&sub(json!({
            "disableNotifications": false, "hideMentionStatus": true,
            "audioNotificationValue": "none", "muteGroupMentions": true,
            "desktopNotifications": "mentions", "desktopPrefOrigin": "subscription",
            "emailNotifications": "nothing", "emailPrefOrigin": "user",
            "mobilePushNotifications": "all"
        })));
        assert!(p.turn_on && p.mute_group_mentions && p.show_counter && !p.show_mentions);
        assert_eq!(p.desktop, Alert::Mentions);
        assert_eq!(p.email, Alert::Default, "origin user is not the room's");
        assert_eq!(p.mobile, Alert::Default, "no origin");
        assert_eq!(
            p.payload("r"),
            json!({"roomId": "r", "notifications": {
                "disableNotifications": "0", "muteGroupMentions": "1",
                "hideUnreadStatus": "0", "hideMentionStatus": "1",
                "desktopNotifications": "mentions", "audioNotificationValue": "none",
                "mobilePushNotifications": "default", "emailNotifications": "default"
            }})
        );
    }

    #[test]
    fn alert_from_sub() {
        assert_eq!(
            Alert::from_sub(Some("subscription"), Some("all")),
            Alert::All
        );
        assert_eq!(Alert::from_sub(None, Some("all")), Alert::Default);
        assert_eq!(
            Alert::from_sub(Some("subscription"), Some("loud")),
            Alert::Default
        );
    }

    /// Only the fields that differ go out, in the server's words.
    #[test]
    fn a_change_names_only_what_differs() {
        let s = sub(json!({"disableNotifications": true, "hideUnreadStatus": true}));
        let all = Changes {
            turn_on: Some(true),
            mute_group_mentions: Some(false),
            show_counter: Some(false),
            show_mentions: Some(false),
            mobile: Some(Alert::Default),
        };
        let left = all.differing(&s);
        assert_eq!(
            left.payload("r"),
            json!({"roomId": "r", "notifications": {
                "disableNotifications": "0", "hideMentionStatus": "1"
            }})
        );
        let mut after = s.clone();
        left.apply(&mut after);
        assert!(all.differing(&after).is_empty());
    }

    /// A value of the server that this client does not know: read as not
    /// known, not named by a change of another field, and replaced by any
    /// value the user chooses, the default too.
    #[test]
    fn an_unknown_value_stays_until_the_user_replaces_it() {
        let odd = json!({
            "mobilePushNotifications": "loud", "mobilePrefOrigin": "subscription",
            "desktopNotifications": "loud", "desktopPrefOrigin": "subscription"
        });
        let s = sub(odd);
        assert_eq!(known_mobile(&s), None);
        let mute = Changes {
            turn_on: Some(false),
            ..Changes::default()
        };
        assert_eq!(
            mute.differing(&s).payload("r"),
            json!({"roomId": "r", "notifications": {"disableNotifications": "1"}})
        );
        let mut after = s.clone();
        mute.apply(&mut after);
        assert_eq!(after.mobile_push_notifications.as_deref(), Some("loud"));
        assert_eq!(after.desktop_notifications.as_deref(), Some("loud"));
        for a in Alert::ALL {
            let c = Changes {
                mobile: Some(a),
                ..Changes::default()
            };
            assert_eq!(c.differing(&s), c, "{a:?}");
            c.apply(&mut after);
            assert_eq!(known_mobile(&after), Some(a));
        }
    }

    /// The default by the user's preference, then the server's setting.
    #[test]
    fn the_default_for_phones() {
        let mut ws = Workspace::new();
        let own = sub(json!({}));
        assert_eq!(mobile_default(&ws, &own), None);
        ws.apply_setting(
            Change::Updated,
            serde_json::from_value(json!({
                "_id": "Accounts_Default_User_Preferences_pushNotifications", "value": "all"
            }))
            .unwrap(),
        );
        assert_eq!(mobile_default(&ws, &own), Some(Alert::All));
        let me = |v: &str| {
            serde_json::from_value(json!({
                "_id": "u", "username": "me",
                "settings": {"preferences": {"pushNotifications": v}}
            }))
            .unwrap()
        };
        ws.apply_me(me("default"));
        assert_eq!(mobile_default(&ws, &own), Some(Alert::All));
        ws.apply_me(me("mentions"));
        assert_eq!(mobile_default(&ws, &own), Some(Alert::Mentions));
        let copied = json!({"mobilePushNotifications": "nothing", "mobilePrefOrigin": "user"});
        assert_eq!(mobile_default(&ws, &sub(copied)), Some(Alert::Nothing));
        // The room's own value is not the default.
        let room =
            json!({"mobilePushNotifications": "nothing", "mobilePrefOrigin": "subscription"});
        assert_eq!(mobile_default(&ws, &sub(room)), Some(Alert::Mentions));
        ws.apply_me(me("loud"));
        assert_eq!(mobile_default(&ws, &own), None);
    }

    /// Offered in every room of the user, not in one only looked at.
    #[test]
    fn offered_where_the_user_has_a_subscription() {
        let mut ws = Workspace::new();
        let room = |id: &str, t: &str| {
            serde_json::from_value(
                json!({"_id": id, "t": t, "name": id, "archived": true, "ro": true}),
            )
            .unwrap()
        };
        ws.apply_room(Change::Updated, room("looked-at", "c"));
        assert!(!offered(&ws, "looked-at"));
        assert!(!offered(&ws, "nowhere"));
        for t in ["c", "p", "d", "l"] {
            ws.apply_room(Change::Updated, room(t, t));
            let mut s = sub(json!({"t": t}));
            s.rid = t.into();
            s.id = t.into();
            ws.apply_subscription(Change::Updated, s);
            assert!(offered(&ws, t), "{t}");
        }
    }
}
