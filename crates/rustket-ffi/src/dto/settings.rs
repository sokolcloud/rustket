//! A room's settings as the phone reads and saves them (`Room.settings`,
//! `Room.save_settings`), and what the room menu offers of archiving and
//! deleting (`RoomActions.archive`, `delete`).
//!
//! Built from the core's form and rules (`rustket_core::room_admin`:
//! `RoomSettings`, its `Locked` texts, `Allowed::compute`) and nothing else.
//! What an editable field shows is exactly what the room holds: a name of
//! at most 300 characters on one line (with the direction marks it has), a
//! topic, announcement or description of at most 2,000 characters with no
//! control character but line feed, carriage return and tab, and no bidi
//! control, as the room has it. Any
//! other text is shown as `RoomDetails` shows it (the name as a label, the
//! texts as paragraphs, cut) and locked, so that a save never writes a
//! reworked or cut text over the room's own; what the host passes in is
//! length-tested before it is copied or compared. The texts are the room
//! members': no `Debug` here prints them.

use std::fmt;

use rustket_core::Workspace;
use rustket_core::room_admin::{self as core, Allowed};

use super::details::MAX_ROOM_TEXT;
use super::text::{MAX_LABEL, is_direction_control, label, line, paragraphs};
use crate::FfiError;

/// Archiving the room, as offered (`Room.set_archived`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum ArchiveAction {
    NotOffered,
    /// The room is not archived: archive it (`archive-room`).
    Archive,
    /// The room is archived: unarchive it (`unarchive-room`).
    Unarchive,
}

/// What `Room.settings` answers: the room's settings form as the account
/// holds the room, and what the user may not change.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct RoomSettings {
    /// The room's name as it is edited (the display name of a discussion,
    /// and of every room where the server allows special characters), on
    /// one line, at most 300 characters. When the room's own name is not
    /// that (longer, or with white space a label does not keep), this is
    /// its label and `locks.name` is set. A new name equal to the room's
    /// address name (its slug, where it differs from the display name) is
    /// no change: the server keeps the name as it is.
    pub name: String,
    /// The room's own text, unchanged (white space, blank lines and
    /// indentation as the room has them), when it has at most 2,000
    /// characters and no control character but line feed, carriage return
    /// and tab, and no bidi control: then an edit of it sends exactly what
    /// the host passes. Otherwise its display form (plain text with line
    /// breaks, white space collapsed, at most 2,000 characters, `…` when
    /// cut) and the field is locked. Empty when none. The same for
    /// `announcement` and `description`.
    pub topic: String,
    pub announcement: String,
    pub description: String,
    /// A private group (`p`); a channel (`c`) otherwise.
    pub private: bool,
    pub read_only: bool,
    /// Members may react while the room is read-only (shown only when
    /// `read_only` is on, as the desktop does).
    pub react_when_read_only: bool,
    /// System messages (joins, leaves, role changes, …) are hidden.
    pub hide_system_messages: bool,
    pub locks: SettingLocks,
}

impl fmt::Debug for RoomSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let chars = |s: &str| s.chars().count();
        f.debug_struct("RoomSettings")
            .field("name_chars", &chars(&self.name))
            .field("topic_chars", &chars(&self.topic))
            .field("announcement_chars", &chars(&self.announcement))
            .field("description_chars", &chars(&self.description))
            .field("private", &self.private)
            .field("read_only", &self.read_only)
            .field("react_when_read_only", &self.react_when_read_only)
            .field("hide_system_messages", &self.hide_system_messages)
            .field("locks", &self.locks)
            .finish()
    }
}

/// Per field: the user may not change it now (`true`). By the desktop's
/// rules: the texts and "hide system messages" with `edit-room`, a text
/// `RoomSettings` cannot show as the room holds it never; the type with `create-c` / `create-p` (a team's
/// room: `create-team-channel` / `create-team-group`), in a default room
/// only for an administrator; read-only with `set-readonly` and reacting
/// with `set-react-when-readonly`, never in a broadcast room. Everything is
/// locked in a direct message, an omnichannel room and a room whose record
/// has not arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Record)]
pub struct SettingLocks {
    pub name: bool,
    pub topic: bool,
    pub announcement: bool,
    pub description: bool,
    pub private: bool,
    pub read_only: bool,
    pub react_when_read_only: bool,
    pub hide_system_messages: bool,
}

impl SettingLocks {
    const ALL: Self = Self {
        name: true,
        topic: true,
        announcement: true,
        description: true,
        private: true,
        read_only: true,
        react_when_read_only: true,
        hide_system_messages: true,
    };
}

/// What `Room.save_settings` changes: each field the user changed, `None`
/// for the others. A field passed with the value `Room.settings` shows is
/// not sent either.
#[derive(Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct RoomSettingsChanges {
    #[uniffi(default)]
    pub name: Option<String>,
    #[uniffi(default)]
    pub topic: Option<String>,
    #[uniffi(default)]
    pub announcement: Option<String>,
    #[uniffi(default)]
    pub description: Option<String>,
    #[uniffi(default)]
    pub private: Option<bool>,
    #[uniffi(default)]
    pub read_only: Option<bool>,
    #[uniffi(default)]
    pub react_when_read_only: Option<bool>,
    #[uniffi(default)]
    pub hide_system_messages: Option<bool>,
}

impl fmt::Debug for RoomSettingsChanges {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let chars = |s: &Option<String>| s.as_ref().map(|s| s.chars().count());
        f.debug_struct("RoomSettingsChanges")
            .field("name_chars", &chars(&self.name))
            .field("topic_chars", &chars(&self.topic))
            .field("announcement_chars", &chars(&self.announcement))
            .field("description_chars", &chars(&self.description))
            .field("private", &self.private)
            .field("read_only", &self.read_only)
            .field("react_when_read_only", &self.react_when_read_only)
            .field("hide_system_messages", &self.hide_system_messages)
            .finish()
    }
}

/// Whether `s` has more than `max` characters; at most `4 * max` bytes of it
/// are read.
fn over(s: &str, max: usize) -> bool {
    s.len() > max.saturating_mul(4) || s.chars().count() > max
}

/// The facade's bounds on what a host passes to `save_settings`, tested
/// before anything is copied or compared: a name of at most 300
/// characters, texts of at most 2,000 (what `Room.settings` can show).
pub(crate) fn check_changes(c: &RoomSettingsChanges) -> Result<(), FfiError> {
    if c.name.as_deref().is_some_and(|n| over(n, MAX_LABEL)) {
        return Err(FfiError::invalid_argument(
            "the name is longer than 300 characters",
        ));
    }
    let texts = [&c.topic, &c.announcement, &c.description];
    if texts
        .iter()
        .any(|t| t.as_deref().is_some_and(|t| over(t, MAX_ROOM_TEXT)))
    {
        return Err(FfiError::invalid_argument(
            "a topic, announcement or description is longer than 2,000 characters",
        ));
    }
    Ok(())
}

/// The settings of `rid` as shown, with the core's form they come from
/// (`None`: the account holds no record of the room, and everything is
/// locked).
pub(crate) fn form(ws: &Workspace, rid: &str) -> (RoomSettings, Option<core::RoomSettings>) {
    let Some(raw) = core::room_settings(ws, rid) else {
        return (
            RoomSettings {
                name: String::new(),
                topic: String::new(),
                announcement: String::new(),
                description: String::new(),
                private: false,
                read_only: false,
                react_when_read_only: false,
                hide_system_messages: false,
                locks: SettingLocks::ALL,
            },
            None,
        );
    };
    let allowed = Allowed::compute(ws, rid);
    let edit = allowed.edit;
    // The room's own text when it can be shown as it is, else its display
    // form; and whether it is the room's own.
    let text = |t: &str| {
        if over(t, MAX_ROOM_TEXT) || t.chars().any(not_kept) {
            (paragraphs(t, MAX_ROOM_TEXT), false)
        } else {
            (t.to_owned(), true)
        }
    };
    let (topic, own_topic) = text(&raw.topic);
    let (announcement, own_announcement) = text(&raw.announcement);
    let (description, own_description) = text(&raw.description);
    // A name with the marks Hebrew and Arabic need is the room's own: the
    // field edits it as it is, everything else shows it as a label.
    let own_name = !over(&raw.name, MAX_LABEL) && line(&raw.name, MAX_LABEL) == raw.name;
    let name = if own_name {
        raw.name.clone()
    } else {
        label(&raw.name, MAX_LABEL)
    };
    let shown = RoomSettings {
        name,
        topic,
        announcement,
        description,
        private: raw.private,
        read_only: raw.read_only,
        react_when_read_only: raw.react_when_read_only,
        hide_system_messages: raw.hide_system_messages,
        locks: SettingLocks {
            name: !edit || raw.locked.name || !own_name,
            topic: !edit || raw.locked.topic || !own_topic,
            announcement: !edit || raw.locked.announcement || !own_announcement,
            description: !edit || raw.locked.description || !own_description,
            private: !allowed.change_type,
            read_only: !allowed.read_only,
            react_when_read_only: !allowed.react_when_read_only,
            hide_system_messages: !edit,
        },
    };
    (shown, Some(raw))
}

/// A character an editable text does not keep as it is: a control
/// character but line feed, carriage return and tab, a direction control, a paragraph
/// separator.
fn not_kept(c: char) -> bool {
    is_direction_control(c)
        || c == '\u{2029}'
        || (c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

/// `Room.settings`.
pub(crate) fn settings(ws: &Workspace, rid: &str) -> RoomSettings {
    form(ws, rid).0
}

/// `RoomActions.archive` for `rid`.
pub(crate) fn archive_action(ws: &Workspace, rid: &str) -> ArchiveAction {
    let allowed = Allowed::compute(ws, rid);
    let archived = ws.room(rid).is_some_and(|e| e.is_archived());
    match (archived, allowed.archive, allowed.unarchive) {
        (false, true, _) => ArchiveAction::Archive,
        (true, _, true) => ArchiveAction::Unarchive,
        _ => ArchiveAction::NotOffered,
    }
}

/// Whether `Room.set_archived(archived)` is offered for `rid` now (the rule
/// of [`archive_action`]; the state it asks for may hold already).
pub(crate) fn archive_offered(ws: &Workspace, rid: &str, archived: bool) -> bool {
    let allowed = Allowed::compute(ws, rid);
    if archived {
        allowed.archive
    } else {
        allowed.unarchive
    }
}

/// What a save of `changes` on `rid` comes to at its turn.
pub(crate) enum Prepared {
    /// Nothing differs from what the account holds: nothing to send.
    Nothing,
    /// The core's form with the changes and the room's form before them
    /// (whose `payload` is the body of `rooms.saveRoomSettings`: only the
    /// changed fields), and which fields that body holds.
    Send {
        want: Box<core::RoomSettings>,
        before: Box<core::RoomSettings>,
        fields: Fields,
    },
}

/// The fields a save sends, by their `rooms.saveRoomSettings` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Fields {
    pub(crate) name: bool,
    pub(crate) topic: bool,
    pub(crate) announcement: bool,
    pub(crate) description: bool,
    pub(crate) private: bool,
    pub(crate) read_only: bool,
    pub(crate) react_when_read_only: bool,
    pub(crate) system_messages: bool,
}

impl Fields {
    /// How many fields the save sends.
    pub(crate) fn count(self) -> usize {
        [
            self.name,
            self.topic,
            self.announcement,
            self.description,
            self.private,
            self.read_only,
            self.react_when_read_only,
            self.system_messages,
        ]
        .into_iter()
        .filter(|f| *f)
        .count()
    }
}

/// Checks `changes` against what the account holds of `rid` now: a field
/// that differs from what `Room.settings` shows and is locked refuses the
/// call (`Refused { NotAllowed }`); a changed name is validated as the
/// desktop validates it (`InvalidArgument`); nothing differing, or nothing
/// left once compared with the server's own values, sends nothing.
pub(crate) fn prepare(
    ws: &Workspace,
    rid: &str,
    changes: &RoomSettingsChanges,
) -> Result<Prepared, FfiError> {
    let (shown, raw) = form(ws, rid);
    let locks = shown.locks;
    let not_allowed = || FfiError::Refused {
        refusal: crate::Refusal::NotAllowed,
    };
    let mut want = raw.clone().unwrap_or_default();
    let mut differs = false;
    let mut name_changed = false;
    // The room's address name: a display name equal to it is no change on
    // the server (`saveRoomName` returns early), which would then never
    // show it.
    let slug = ws
        .room(rid)
        .and_then(|e| e.room.as_ref())
        .and_then(|r| r.name.as_deref());
    let texts = [
        (&changes.name, &shown.name, locks.name, &mut want.name),
        (&changes.topic, &shown.topic, locks.topic, &mut want.topic),
        (
            &changes.announcement,
            &shown.announcement,
            locks.announcement,
            &mut want.announcement,
        ),
        (
            &changes.description,
            &shown.description,
            locks.description,
            &mut want.description,
        ),
    ];
    for (i, (asked, shown, locked, field)) in texts.into_iter().enumerate() {
        let Some(asked) = asked else { continue };
        // The name goes out trimmed (`payload`): compared so.
        let same = if i == 0 {
            asked.trim() == shown.as_str() || slug.is_some_and(|n| asked.trim() == n)
        } else {
            asked == shown
        };
        if same {
            continue;
        }
        if locked {
            return Err(not_allowed());
        }
        differs = true;
        name_changed |= i == 0;
        field.clone_from(asked);
    }
    let flags = [
        (
            changes.private,
            shown.private,
            locks.private,
            &mut want.private,
        ),
        (
            changes.read_only,
            shown.read_only,
            locks.read_only,
            &mut want.read_only,
        ),
        (
            changes.react_when_read_only,
            shown.react_when_read_only,
            locks.react_when_read_only,
            &mut want.react_when_read_only,
        ),
        (
            changes.hide_system_messages,
            shown.hide_system_messages,
            locks.hide_system_messages,
            &mut want.hide_system_messages,
        ),
    ];
    for (asked, shown, locked, field) in flags {
        let Some(asked) = asked else { continue };
        if asked == shown {
            continue;
        }
        if locked {
            return Err(not_allowed());
        }
        differs = true;
        *field = asked;
    }
    let Some(before) = raw.filter(|_| differs) else {
        return Ok(Prepared::Nothing);
    };
    if name_changed {
        match want.validate(core::free_form_name(ws, rid)) {
            Some(core::ERR_NAME_SPACES) => {
                return Err(FfiError::invalid_argument(
                    "the name may not contain white space on this server",
                ));
            }
            Some(_) => return Err(FfiError::invalid_argument("the name is empty")),
            None => {}
        }
    }
    let Some(body) = want.payload(rid, &before) else {
        return Ok(Prepared::Nothing);
    };
    let has = |k: &str| body.get(k).is_some();
    let fields = Fields {
        name: has("roomName"),
        topic: has("roomTopic"),
        announcement: has("roomAnnouncement"),
        description: has("roomDescription"),
        private: has("roomType"),
        read_only: has("readOnly"),
        react_when_read_only: has("reactWhenReadOnly"),
        system_messages: has("systemMessages"),
    };
    Ok(Prepared::Send {
        want: Box::new(want),
        before: Box::new(before),
        fields,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn changes() -> RoomSettingsChanges {
        RoomSettingsChanges::default()
    }

    /// The bounds on what a host passes: by characters, read only as far
    /// as needed.
    #[test]
    fn host_bounds() {
        assert!(check_changes(&changes()).is_ok());
        let ok = RoomSettingsChanges {
            name: Some("é".repeat(300)),
            topic: Some("ü".repeat(2000)),
            ..changes()
        };
        assert!(check_changes(&ok).is_ok());
        for bad in [
            RoomSettingsChanges {
                name: Some("a".repeat(301)),
                ..changes()
            },
            RoomSettingsChanges {
                description: Some("a".repeat(2001)),
                ..changes()
            },
            RoomSettingsChanges {
                announcement: Some("a".repeat(1 << 20)),
                ..changes()
            },
        ] {
            let e = check_changes(&bad).unwrap_err();
            assert!(matches!(e, FfiError::InvalidArgument { .. }), "{e:?}");
        }
    }

    /// No `Debug` prints a text of the room.
    #[test]
    fn debug_prints_no_text() {
        let c = RoomSettingsChanges {
            name: Some("secret-name".into()),
            topic: Some("secret topic".into()),
            ..changes()
        };
        let s = RoomSettings {
            name: "secret-name".into(),
            topic: "secret topic".into(),
            announcement: "secret news".into(),
            description: "secret words".into(),
            private: false,
            read_only: false,
            react_when_read_only: false,
            hide_system_messages: false,
            locks: SettingLocks::ALL,
        };
        let out = format!("{c:?} {s:?}");
        assert!(!out.contains("secret"), "{out}");
        assert!(out.contains("topic_chars"));
    }
}
