//! Creating a channel, private group, team, direct message (1:1 or group) or
//! discussion (`channels.create`, `groups.create`, `teams.create`,
//! `im.create`, `rooms.createDiscussion`): the kinds, the permission each
//! needs, the request and the call that makes the room and fetches it for
//! the workspace ([`crate::open::apply`]). Room names: [`names`].

pub mod names;

use rocketchat::RestClient;
use rocketchat::rest::CreateRoom as CreateParams;
use serde_json::Value;

use crate::Workspace;
use crate::open::{self, Opened, Target};
use crate::permissions;

/// What to create.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Kind {
    #[default]
    Channel,
    Group,
    Team,
    DirectMessage,
    Discussion,
}

/// Whether the user may create `kind`.
pub fn allowed(ws: &Workspace, kind: Kind) -> bool {
    match kind {
        Kind::Channel => permissions::can_create_channel(ws),
        Kind::Group => permissions::can_create_group(ws),
        Kind::Team => permissions::can_create_team(ws),
        Kind::DirectMessage => permissions::can_create_dm(ws),
        Kind::Discussion => permissions::can_create_discussion(ws, None),
    }
}

/// `extraData` of a new channel, group or team room: the topic (when
/// given) and the broadcast flag (when on).
pub fn extra_data(topic: Option<String>, broadcast: bool) -> Value {
    let mut m = serde_json::Map::new();
    if let Some(t) = topic {
        m.insert("topic".into(), Value::String(t));
    }
    if broadcast {
        m.insert("broadcast".into(), Value::Bool(true));
    }
    Value::Object(m)
}

/// The "encrypted" switch of a new private group (the web's
/// `CreateChannelModal`, `docs/e2e.md` §7.5; the server's
/// `beforeCreateRoom`). Public channels are never encrypted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PrivateEncryption {
    /// `E2E_Enable` is on (known): the switch applies. Off or not known, a
    /// new group is not encrypted.
    pub available: bool,
    /// The switch's initial value: `E2E_Enabled_Default_PrivateRooms`, or
    /// forced.
    pub default_on: bool,
    /// `E2E_Force_Encryption_For_Private_Rooms`: every new group is
    /// encrypted; the server refuses `encrypted: false`. The switch is shown
    /// on and cannot be turned off.
    pub forced: bool,
}

/// The switch of a new private group by the server's settings.
pub fn private_encryption(ws: &Workspace) -> PrivateEncryption {
    let s = ws.settings();
    let available = crate::e2e::outgoing::settings_loaded(ws) && s.bool_or("E2E_Enable", false);
    let forced = available && s.bool_or("E2E_Force_Encryption_For_Private_Rooms", false);
    PrivateEncryption {
        available,
        default_on: forced || (available && s.bool_or("E2E_Enabled_Default_PrivateRooms", false)),
        forced,
    }
}

/// A creation request (pure data; see [`create`]).
#[derive(Debug, Clone)]
pub enum Request {
    Room {
        private: bool,
        params: CreateParams,
    },
    Team(Value),
    Direct(Vec<String>),
    Discussion {
        prid: String,
        name: String,
        reply: Option<String>,
        users: Vec<String>,
        /// Parent message (`pmid`).
        pmid: Option<String>,
    },
}

/// Whether the room `req` asks for has to come encrypted: it is asked for so,
/// the server says that it encrypts every private room, or it is a discussion
/// of an encrypted room (the server's `createDiscussion`). One that comes
/// otherwise is remembered as encrypted ([`Workspace::switched_room_on`]).
pub fn asks_encrypted(ws: &Workspace, req: &Request) -> bool {
    let private_room = |extra: Option<&Value>| {
        private_encryption(ws).forced
            || extra
                .and_then(|e| e.get("encrypted"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
    };
    match req {
        Request::Room { private, params } => *private && private_room(params.extra_data.as_ref()),
        Request::Team(body) => {
            body.get("type").and_then(Value::as_u64) == Some(1)
                && private_room(body.pointer("/room/extraData"))
        }
        Request::Direct(_) => false,
        Request::Discussion { prid, .. } => ws.room(prid).is_some_and(|e| e.is_encrypted()),
    }
}

/// Creates the room and fetches it (with the subscription) for the workspace.
pub async fn create(rest: RestClient, req: Request) -> rocketchat::Result<Opened> {
    let rid = match req {
        Request::Room { private, params } => {
            let room = if private {
                rest.groups_create(&params).await?
            } else {
                rest.channels_create(&params).await?
            };
            room.id
        }
        Request::Team(body) => {
            let v: Value = rest.post("teams.create", &body).await?;
            v.pointer("/team/roomId")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| rocketchat::Error::Protocol("missing team.roomId".into()))?
        }
        Request::Direct(users) => return open::resolve(rest, Target::Users(users)).await,
        Request::Discussion {
            prid,
            name,
            reply,
            users,
            pmid,
        } => {
            let refs: Vec<&str> = users.iter().map(String::as_str).collect();
            rest.rooms_create_discussion_from(
                &prid,
                pmid.as_deref(),
                &name,
                reply.as_deref(),
                &refs,
            )
            .await?
            .id
        }
    };
    open::resolve(rest, Target::Room(rid)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_room_asked_for_as_encrypted_is_known_as_one() {
        use crate::workspace::Change;
        let mut ws = Workspace::new();
        ws.apply_room(
            Change::Updated,
            rocketchat::models::Room {
                id: "E".into(),
                encrypted: Some(true),
                ..Default::default()
            },
        );
        let room = |private: bool, extra: Value| Request::Room {
            private,
            params: CreateParams {
                extra_data: Some(extra),
                ..Default::default()
            },
        };
        let team = |kind: u8, extra: Value| {
            Request::Team(json!({ "type": kind, "room": { "extraData": extra } }))
        };
        let discussion = |prid: &str| Request::Discussion {
            prid: prid.into(),
            name: "d".into(),
            reply: None,
            users: Vec::new(),
            pmid: None,
        };
        let on = || json!({ "encrypted": true });
        assert!(asks_encrypted(&ws, &room(true, on())));
        assert!(asks_encrypted(&ws, &team(1, on())));
        assert!(asks_encrypted(&ws, &discussion("E")));
        let plain = [
            room(false, on()),
            room(true, json!({})),
            team(0, on()),
            team(1, json!({})),
            Request::Direct(vec!["bob".into()]),
            discussion("other"),
        ];
        for r in &plain {
            assert!(!asks_encrypted(&ws, r), "{r:?}");
        }
        for id in ["E2E_Enable", "E2E_Force_Encryption_For_Private_Rooms"] {
            ws.apply_setting(
                Change::Updated,
                rocketchat::models::Setting {
                    id: id.into(),
                    value: true.into(),
                    ..Default::default()
                },
            );
        }
        let forced: Vec<bool> = plain.iter().map(|r| asks_encrypted(&ws, r)).collect();
        assert_eq!(forced, [false, true, false, true, false, false]);
    }

    #[test]
    fn private_encryption_follows_the_settings() {
        use crate::workspace::Change;
        let ws = |pairs: &[(&str, bool)]| {
            let mut w = Workspace::new();
            for (id, v) in pairs {
                w.apply_setting(
                    Change::Updated,
                    rocketchat::models::Setting {
                        id: (*id).into(),
                        value: json!(v),
                        ..Default::default()
                    },
                );
            }
            w
        };
        let off = PrivateEncryption::default();
        // Not known, off, or the other settings without E2E: nothing.
        assert_eq!(private_encryption(&ws(&[])), off);
        assert_eq!(
            private_encryption(&ws(&[
                ("E2E_Enable", false),
                ("E2E_Enabled_Default_PrivateRooms", true),
                ("E2E_Force_Encryption_For_Private_Rooms", true),
            ])),
            off
        );
        let on = |default_on, forced| PrivateEncryption {
            available: true,
            default_on,
            forced,
        };
        assert_eq!(
            private_encryption(&ws(&[("E2E_Enable", true)])),
            on(false, false)
        );
        assert_eq!(
            private_encryption(&ws(&[
                ("E2E_Enable", true),
                ("E2E_Enabled_Default_PrivateRooms", true)
            ])),
            on(true, false)
        );
        assert_eq!(
            private_encryption(&ws(&[
                ("E2E_Enable", true),
                ("E2E_Force_Encryption_For_Private_Rooms", true)
            ])),
            on(true, true)
        );
    }

    #[test]
    fn extra_data_carries_topic_and_broadcast() {
        assert_eq!(extra_data(None, false), json!({}));
        assert_eq!(
            extra_data(Some("Topic".into()), true),
            json!({"topic": "Topic", "broadcast": true})
        );
    }
}
