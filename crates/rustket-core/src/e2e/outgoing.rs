//! Sending into encrypted rooms (§7.6): when to encrypt and when to block.

use crate::Workspace;
use crate::e2e::{E2eManager, E2eSettings};

/// How a message to a room goes out.
#[derive(Debug, Clone)]
pub enum Mode {
    /// Not an encrypted room (or E2E is off on the server): plaintext.
    Plain,
    /// Encrypt with the room key.
    Encrypt(E2eManager),
    /// The room key is missing and unencrypted messages are not allowed.
    Blocked,
    /// The room key is missing but the server allows unencrypted messages:
    /// plaintext, with the composer hint shown.
    Unencrypted,
}

impl Mode {
    pub fn manager(&self) -> Option<&E2eManager> {
        match self {
            Mode::Encrypt(m) => Some(m),
            _ => None,
        }
    }
}

/// Whether `rid` is encrypted; `None` while only its subscription is known
/// (the room object was dropped as unparsable, or a subscription insert
/// arrived before the room). A subscription holding a room key means an
/// encrypted room.
fn encrypted_state(ws: &Workspace, rid: &str) -> Option<bool> {
    let Some(e) = ws.room(rid) else {
        return Some(false);
    };
    match &e.room {
        Some(_) => Some(e.is_encrypted()),
        None if e.sub.as_ref().is_some_and(|s| s.e2e_key.is_some()) => Some(true),
        None => None,
    }
}

pub fn room_encrypted(ws: &Workspace, rid: &str) -> bool {
    encrypted_state(ws, rid) == Some(true)
}

/// Whether the room object of `rid` is loaded (see [`encrypted_state`]).
pub fn room_known(ws: &Workspace, rid: &str) -> bool {
    encrypted_state(ws, rid).is_some()
}

/// E2E settings as published by the server.
pub fn settings(ws: &Workspace) -> E2eSettings {
    E2eSettings::from_settings(ws.settings())
}

/// Whether the server's E2E settings are known (`settings.public` may have
/// failed during the load; until they are, encrypted rooms fail closed).
pub fn settings_loaded(ws: &Workspace) -> bool {
    E2eSettings::loaded(ws.settings())
}

/// The send mode of `rid`.
pub fn mode(ws: &Workspace, rid: &str) -> Mode {
    let state = encrypted_state(ws, rid);
    if state == Some(false) {
        return Mode::Plain;
    }
    if !settings_loaded(ws) {
        return Mode::Blocked;
    }
    let s = settings(ws);
    if !s.enabled {
        return Mode::Plain;
    }
    if state.is_none() {
        // Whether the room is encrypted is not known yet: fail closed.
        return Mode::Blocked;
    }
    if let Some(m) = ws.e2e().filter(|m| m.can_encrypt(rid)) {
        return Mode::Encrypt(m.clone());
    }
    if s.allow_unencrypted {
        Mode::Unencrypted
    } else {
        Mode::Blocked
    }
}

/// Slash commands are not run in rooms that must stay encrypted (§2.1:
/// `isSlashCommandAllowed`).
pub fn slash_commands_blocked(ws: &Workspace, rid: &str) -> bool {
    let s = settings(ws);
    encrypted_state(ws, rid) != Some(false)
        && (!settings_loaded(ws) || (s.enabled && !s.allow_unencrypted))
}

#[cfg(test)]
mod tests {
    use rocketchat::models::{Room, RoomType, Setting, Subscription};

    use super::*;
    use crate::workspace::Change;

    #[derive(Clone, Copy, Debug)]
    enum RoomIs {
        Plain,
        Encrypted,
        /// Only a subscription, without a room key.
        SubOnly,
        /// Only a subscription holding a room key.
        SubWithKey,
        /// Not in the workspace at all.
        Absent,
    }

    /// The E2E settings as loaded: `None` when `settings.public` failed.
    fn ws(settings: Option<(bool, bool)>, room: RoomIs) -> Workspace {
        let mut w = Workspace::new();
        if let Some((enabled, allow)) = settings {
            for (id, v) in [
                ("E2E_Enable", enabled),
                ("E2E_Allow_Unencrypted_Messages", allow),
            ] {
                w.apply_setting(
                    Change::Updated,
                    Setting {
                        id: id.into(),
                        value: serde_json::json!(v),
                        ..Default::default()
                    },
                );
            }
        }
        let (room_object, e2e_key) = match room {
            RoomIs::Plain => (Some(false), None),
            RoomIs::Encrypted => (Some(true), None),
            RoomIs::SubOnly => (None, None),
            RoomIs::SubWithKey => (None, Some("key".to_owned())),
            RoomIs::Absent => return w,
        };
        if let Some(encrypted) = room_object {
            w.apply_room(
                Change::Inserted,
                Room {
                    id: "r".into(),
                    t: RoomType::Private,
                    encrypted: Some(encrypted),
                    ..Default::default()
                },
            );
        }
        w.apply_subscription(
            Change::Inserted,
            Subscription {
                rid: "r".into(),
                t: RoomType::Private,
                e2e_key,
                ..Default::default()
            },
        );
        w
    }

    #[derive(Debug, PartialEq, Eq)]
    enum M {
        Plain,
        Blocked,
        Unencrypted,
    }

    fn kind(m: Mode) -> M {
        match m {
            Mode::Plain => M::Plain,
            Mode::Blocked => M::Blocked,
            Mode::Unencrypted => M::Unencrypted,
            Mode::Encrypt(_) => panic!("no E2E manager in these workspaces"),
        }
    }

    /// The send gate without an E2E manager (no usable room key): an
    /// encrypted room, or one whose state or settings are unknown, never
    /// gives plaintext unless the server allows unencrypted messages.
    #[test]
    fn mode_decision_table() {
        use RoomIs::*;
        let loaded = |enabled, allow| Some((enabled, allow));
        #[rustfmt::skip]
        let table = [
            // settings,         room,        mode,           slash blocked, known, encrypted
            (None,               Plain,       M::Plain,       false, true,  false),
            (None,               Absent,      M::Plain,       false, true,  false),
            (None,               Encrypted,   M::Blocked,     true,  true,  true),
            (None,               SubOnly,     M::Blocked,     true,  false, false),
            (None,               SubWithKey,  M::Blocked,     true,  true,  true),
            (loaded(false, false), Encrypted, M::Plain,       false, true,  true),
            (loaded(false, false), SubOnly,   M::Plain,       false, false, false),
            (loaded(true, false), Plain,      M::Plain,       false, true,  false),
            (loaded(true, false), Encrypted,  M::Blocked,     true,  true,  true),
            (loaded(true, false), SubOnly,    M::Blocked,     true,  false, false),
            (loaded(true, false), SubWithKey, M::Blocked,     true,  true,  true),
            (loaded(true, true), Encrypted,   M::Unencrypted, false, true,  true),
            (loaded(true, true), SubWithKey,  M::Unencrypted, false, true,  true),
            // Unknown room state fails closed even where plaintext is allowed.
            (loaded(true, true), SubOnly,     M::Blocked,     false, false, false),
        ];
        for (settings, room, want, slash, known, encrypted) in table {
            let w = ws(settings, room);
            let case = format!("{settings:?} {room:?}");
            assert_eq!(settings_loaded(&w), settings.is_some(), "{case}");
            assert_eq!(kind(mode(&w, "r")), want, "{case}");
            assert!(mode(&w, "r").manager().is_none(), "{case}");
            assert_eq!(slash_commands_blocked(&w, "r"), slash, "{case}");
            assert_eq!(room_known(&w, "r"), known, "{case}");
            assert_eq!(room_encrypted(&w, "r"), encrypted, "{case}");
        }
    }
}
