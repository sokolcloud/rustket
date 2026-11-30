//! System messages (`t`): the i18n key and named arguments of the text for
//! every Rocket.Chat 8.9 message type (`packages/message-types` registrations
//! plus the legacy role/discussion types); unknown types get a generic text.
//! Omnichannel messages with their own texts are handled by the caller first.

use rocketchat::models::Message;
use serde_json::Value;

/// An argument of a [`Described`] text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arg {
    /// Text from the server; callers remove bidi controls before showing it.
    Text(String),
    /// The text of another i18n key.
    Key(&'static str),
}

/// The text of a system message: an i18n key and its arguments, named as the
/// `%{name}` placeholders of the locale files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Described {
    pub key: &'static str,
    pub args: Vec<(&'static str, Arg)>,
}

/// Every key [`describe`] returns, as the text's key or as an [`Arg::Key`].
pub const KEYS: &[&str] = &[
    "room_render.role_owner",
    "room_render.role_moderator",
    "room_render.role_leader",
    "room_render.sys.none",
    "room_render.sys.uj",
    "room_render.sys.ujt",
    "room_render.sys.ut",
    "room_render.sys.ul",
    "room_render.sys.ult",
    "room_render.sys.wm",
    "room_render.sys.r",
    "room_render.sys.au",
    "room_render.sys.ui",
    "room_render.sys.uir",
    "room_render.sys.ru",
    "room_render.sys.added_user_to_team",
    "room_render.sys.removed_user_from_team",
    "room_render.sys.converted_to_team",
    "room_render.sys.converted_to_channel",
    "room_render.sys.removed_room_from_team",
    "room_render.sys.deleted_room_from_team",
    "room_render.sys.added_room_to_team",
    "room_render.sys.rm",
    "room_render.sys.user_muted",
    "room_render.sys.user_unmuted",
    "room_render.sys.mute_unmute",
    "room_render.sys.user_banned",
    "room_render.sys.user_unbanned",
    "room_render.sys.role_added",
    "room_render.sys.role_removed",
    "room_render.sys.room_archived",
    "room_render.sys.room_unarchived",
    "room_render.sys.room_removed_read_only",
    "room_render.sys.room_set_read_only",
    "room_render.sys.room_allowed_reacting",
    "room_render.sys.room_disallowed_reacting",
    "room_render.sys.privacy_public",
    "room_render.sys.privacy_private",
    "room_render.sys.room_changed_privacy",
    "room_render.sys.room_changed_topic",
    "room_render.sys.room_changed_avatar",
    "room_render.sys.room_changed_announcement",
    "room_render.sys.room_changed_description",
    "room_render.sys.e2e_enabled",
    "room_render.sys.e2e_disabled",
    "room_render.sys.message_pinned",
    "room_render.sys.discussion_created",
    "room_render.sys.videoconf",
    "room_render.sys.command",
    "room_render.sys.abac_removed",
    "room_render.sys.livechat_started",
    "room_render.sys.livechat_close",
    "room_render.sys.livechat_close_comment",
    "room_render.sys.livechat_video_call",
    "room_render.sys.livechat_navigation",
    "room_render.sys.livechat_transfer",
    "room_render.sys.livechat_transcript",
    "room_render.sys.on_hold",
    "room_render.sys.on_hold_resumed",
    "room_render.sys.priority_changed",
    "room_render.sys.sla_changed",
    "room_render.sys.unknown",
];

/// Author of a system message as shown in its text.
fn actor(m: &Message, real_names: bool) -> String {
    let name = if real_names {
        m.u.name.as_deref().filter(|n| !n.trim().is_empty())
    } else {
        None
    };
    name.or(m.u.username.as_deref())
        .unwrap_or_default()
        .to_owned()
}

/// Whether `s` is empty once bidi embedding/override/isolate controls
/// (U+202A–U+202E, U+2066–U+2069) are removed and it is trimmed: callers show
/// [`Arg::Text`] without those controls.
fn is_blank(s: &str) -> bool {
    s.chars().all(|c| {
        c.is_whitespace() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
    })
}

/// The text of system message `m`.
pub fn describe(m: &Message, real_names: bool) -> Described {
    let user = || ("user", Arg::Text(actor(m, real_names)));
    let msg = || Arg::Text(m.msg.clone());
    let role = match m.role.as_deref().unwrap_or_default() {
        "owner" => Arg::Key("room_render.role_owner"),
        "moderator" => Arg::Key("room_render.role_moderator"),
        "leader" => Arg::Key("room_render.role_leader"),
        other => Arg::Text(other.to_owned()),
    };
    let none = || Arg::Key("room_render.sys.none");
    let or_none = |s: &str| {
        if is_blank(s) {
            none()
        } else {
            Arg::Text(s.to_owned())
        }
    };
    let kind = m.t.as_deref().unwrap_or_default();
    let (key, args) = match kind {
        "uj" => ("room_render.sys.uj", vec![user()]),
        "ujt" => ("room_render.sys.ujt", vec![user()]),
        "ut" => ("room_render.sys.ut", vec![user()]),
        "ul" => ("room_render.sys.ul", vec![user()]),
        "ult" => ("room_render.sys.ult", vec![user()]),
        "wm" => ("room_render.sys.wm", vec![user()]),
        "r" => ("room_render.sys.r", vec![user(), ("name", msg())]),
        "au" => ("room_render.sys.au", vec![user(), ("target", msg())]),
        "ui" => ("room_render.sys.ui", vec![user(), ("target", msg())]),
        "uir" => ("room_render.sys.uir", vec![user()]),
        "ru" => ("room_render.sys.ru", vec![user(), ("target", msg())]),
        "added-user-to-team" => (
            "room_render.sys.added_user_to_team",
            vec![user(), ("target", msg())],
        ),
        "removed-user-from-team" => (
            "room_render.sys.removed_user_from_team",
            vec![user(), ("target", msg())],
        ),
        "user-converted-to-team" => (
            "room_render.sys.converted_to_team",
            vec![user(), ("name", msg())],
        ),
        "user-converted-to-channel" => (
            "room_render.sys.converted_to_channel",
            vec![user(), ("name", msg())],
        ),
        "user-removed-room-from-team" => (
            "room_render.sys.removed_room_from_team",
            vec![user(), ("name", msg())],
        ),
        "user-deleted-room-from-team" => (
            "room_render.sys.deleted_room_from_team",
            vec![user(), ("name", msg())],
        ),
        "user-added-room-to-team" => (
            "room_render.sys.added_room_to_team",
            vec![user(), ("name", msg())],
        ),
        "rm" => ("room_render.sys.rm", vec![]),
        "user-muted" => (
            "room_render.sys.user_muted",
            vec![user(), ("target", msg())],
        ),
        "user-unmuted" => (
            "room_render.sys.user_unmuted",
            vec![user(), ("target", msg())],
        ),
        "mute_unmute" => (
            "room_render.sys.mute_unmute",
            vec![user(), ("target", msg())],
        ),
        "user-banned" => (
            "room_render.sys.user_banned",
            vec![user(), ("target", msg())],
        ),
        "user-unbanned" => (
            "room_render.sys.user_unbanned",
            vec![user(), ("target", msg())],
        ),
        "subscription-role-added" => (
            "room_render.sys.role_added",
            vec![user(), ("target", msg()), ("role", role)],
        ),
        "subscription-role-removed" => (
            "room_render.sys.role_removed",
            vec![user(), ("target", msg()), ("role", role)],
        ),
        "new-owner" => (
            "room_render.sys.role_added",
            vec![
                user(),
                ("target", msg()),
                ("role", Arg::Key("room_render.role_owner")),
            ],
        ),
        "owner-removed" => (
            "room_render.sys.role_removed",
            vec![
                user(),
                ("target", msg()),
                ("role", Arg::Key("room_render.role_owner")),
            ],
        ),
        "new-moderator" => (
            "room_render.sys.role_added",
            vec![
                user(),
                ("target", msg()),
                ("role", Arg::Key("room_render.role_moderator")),
            ],
        ),
        "moderator-removed" => (
            "room_render.sys.role_removed",
            vec![
                user(),
                ("target", msg()),
                ("role", Arg::Key("room_render.role_moderator")),
            ],
        ),
        "new-leader" => (
            "room_render.sys.role_added",
            vec![
                user(),
                ("target", msg()),
                ("role", Arg::Key("room_render.role_leader")),
            ],
        ),
        "leader-removed" => (
            "room_render.sys.role_removed",
            vec![
                user(),
                ("target", msg()),
                ("role", Arg::Key("room_render.role_leader")),
            ],
        ),
        "room-archived" => ("room_render.sys.room_archived", vec![user()]),
        "room-unarchived" => ("room_render.sys.room_unarchived", vec![user()]),
        "room-removed-read-only" => ("room_render.sys.room_removed_read_only", vec![user()]),
        "room-set-read-only" => ("room_render.sys.room_set_read_only", vec![user()]),
        "room-allowed-reacting" => ("room_render.sys.room_allowed_reacting", vec![user()]),
        "room-disallowed-reacting" => ("room_render.sys.room_disallowed_reacting", vec![user()]),
        "room_changed_privacy" => {
            let kind = match m.msg.as_str() {
                "public" | "c" => Arg::Key("room_render.sys.privacy_public"),
                "private" | "p" => Arg::Key("room_render.sys.privacy_private"),
                other => Arg::Text(other.to_owned()),
            };
            (
                "room_render.sys.room_changed_privacy",
                vec![user(), ("kind", kind)],
            )
        }
        "room_changed_topic" => (
            "room_render.sys.room_changed_topic",
            vec![user(), ("value", or_none(&m.msg))],
        ),
        "room_changed_avatar" => ("room_render.sys.room_changed_avatar", vec![user()]),
        "room_changed_announcement" => (
            "room_render.sys.room_changed_announcement",
            vec![user(), ("value", or_none(&m.msg))],
        ),
        "room_changed_description" => (
            "room_render.sys.room_changed_description",
            vec![user(), ("value", or_none(&m.msg))],
        ),
        "room_e2e_enabled" => ("room_render.sys.e2e_enabled", vec![user()]),
        "room_e2e_disabled" => ("room_render.sys.e2e_disabled", vec![user()]),
        "message_pinned" | "message_pinned_e2e" => ("room_render.sys.message_pinned", vec![user()]),
        "discussion-created" => (
            "room_render.sys.discussion_created",
            vec![user(), ("name", msg())],
        ),
        "videoconf" => ("room_render.sys.videoconf", vec![user()]),
        "command" => ("room_render.sys.command", vec![user(), ("command", msg())]),
        "abac-removed-user-from-room" => ("room_render.sys.abac_removed", vec![user()]),
        "livechat-started" => ("room_render.sys.livechat_started", vec![]),
        "livechat-close" => {
            if is_blank(&m.msg) {
                ("room_render.sys.livechat_close", vec![])
            } else {
                (
                    "room_render.sys.livechat_close_comment",
                    vec![("comment", msg())],
                )
            }
        }
        "livechat_video_call" => ("room_render.sys.livechat_video_call", vec![]),
        "livechat_navigation_history" => ("room_render.sys.livechat_navigation", vec![]),
        "livechat_transfer_history" | "livechat_transfer_history_fallback" => {
            ("room_render.sys.livechat_transfer", vec![])
        }
        "livechat_transcript_history" => ("room_render.sys.livechat_transcript", vec![]),
        "omnichannel_placed_chat_on_hold" => ("room_render.sys.on_hold", vec![]),
        "omnichannel_on_hold_chat_resumed" => ("room_render.sys.on_hold_resumed", vec![]),
        "omnichannel_priority_change_history" => ("room_render.sys.priority_changed", vec![]),
        "omnichannel_sla_change_history" => ("room_render.sys.sla_changed", vec![]),
        _ => (
            "room_render.sys.unknown",
            vec![user(), ("kind", Arg::Text(kind.to_owned()))],
        ),
    };
    Described { key, args }
}

/// Whether `kind` is hidden by `Hide_System_Messages` or the room's `sysMes`.
pub fn is_hidden(kind: &str, global: &[String], room: Option<&Value>) -> bool {
    if global.iter().any(|h| h == kind) {
        return true;
    }
    match room {
        Some(Value::Array(a)) => a.iter().any(|v| v.as_str() == Some(kind)),
        _ => false,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::models::UserRef;

    fn sys(t: &str, msg: &str) -> Message {
        Message {
            id: "m".into(),
            rid: "r".into(),
            t: Some(t.into()),
            msg: msg.into(),
            u: UserRef {
                id: "u1".into(),
                username: Some("alice".into()),
                name: Some("Alice Liddell".into()),
            },
            ..Message::default()
        }
    }

    fn names(d: &Described) -> Vec<&'static str> {
        d.args.iter().map(|(n, _)| *n).collect()
    }

    /// Every type the mapping knows: its key and argument names.
    #[test]
    fn describe_table() {
        let rows: &[(&str, &str, &[&str])] = &[
            ("uj", "room_render.sys.uj", &["user"]),
            ("ujt", "room_render.sys.ujt", &["user"]),
            ("ut", "room_render.sys.ut", &["user"]),
            ("ul", "room_render.sys.ul", &["user"]),
            ("ult", "room_render.sys.ult", &["user"]),
            ("wm", "room_render.sys.wm", &["user"]),
            ("r", "room_render.sys.r", &["user", "name"]),
            ("au", "room_render.sys.au", &["user", "target"]),
            ("ui", "room_render.sys.ui", &["user", "target"]),
            ("uir", "room_render.sys.uir", &["user"]),
            ("ru", "room_render.sys.ru", &["user", "target"]),
            (
                "added-user-to-team",
                "room_render.sys.added_user_to_team",
                &["user", "target"],
            ),
            (
                "removed-user-from-team",
                "room_render.sys.removed_user_from_team",
                &["user", "target"],
            ),
            (
                "user-converted-to-team",
                "room_render.sys.converted_to_team",
                &["user", "name"],
            ),
            (
                "user-converted-to-channel",
                "room_render.sys.converted_to_channel",
                &["user", "name"],
            ),
            (
                "user-removed-room-from-team",
                "room_render.sys.removed_room_from_team",
                &["user", "name"],
            ),
            (
                "user-deleted-room-from-team",
                "room_render.sys.deleted_room_from_team",
                &["user", "name"],
            ),
            (
                "user-added-room-to-team",
                "room_render.sys.added_room_to_team",
                &["user", "name"],
            ),
            ("rm", "room_render.sys.rm", &[]),
            (
                "user-muted",
                "room_render.sys.user_muted",
                &["user", "target"],
            ),
            (
                "user-unmuted",
                "room_render.sys.user_unmuted",
                &["user", "target"],
            ),
            (
                "mute_unmute",
                "room_render.sys.mute_unmute",
                &["user", "target"],
            ),
            (
                "user-banned",
                "room_render.sys.user_banned",
                &["user", "target"],
            ),
            (
                "user-unbanned",
                "room_render.sys.user_unbanned",
                &["user", "target"],
            ),
            (
                "subscription-role-added",
                "room_render.sys.role_added",
                &["user", "target", "role"],
            ),
            (
                "subscription-role-removed",
                "room_render.sys.role_removed",
                &["user", "target", "role"],
            ),
            (
                "new-owner",
                "room_render.sys.role_added",
                &["user", "target", "role"],
            ),
            (
                "owner-removed",
                "room_render.sys.role_removed",
                &["user", "target", "role"],
            ),
            (
                "new-moderator",
                "room_render.sys.role_added",
                &["user", "target", "role"],
            ),
            (
                "moderator-removed",
                "room_render.sys.role_removed",
                &["user", "target", "role"],
            ),
            (
                "new-leader",
                "room_render.sys.role_added",
                &["user", "target", "role"],
            ),
            (
                "leader-removed",
                "room_render.sys.role_removed",
                &["user", "target", "role"],
            ),
            ("room-archived", "room_render.sys.room_archived", &["user"]),
            (
                "room-unarchived",
                "room_render.sys.room_unarchived",
                &["user"],
            ),
            (
                "room-removed-read-only",
                "room_render.sys.room_removed_read_only",
                &["user"],
            ),
            (
                "room-set-read-only",
                "room_render.sys.room_set_read_only",
                &["user"],
            ),
            (
                "room-allowed-reacting",
                "room_render.sys.room_allowed_reacting",
                &["user"],
            ),
            (
                "room-disallowed-reacting",
                "room_render.sys.room_disallowed_reacting",
                &["user"],
            ),
            (
                "room_changed_privacy",
                "room_render.sys.room_changed_privacy",
                &["user", "kind"],
            ),
            (
                "room_changed_topic",
                "room_render.sys.room_changed_topic",
                &["user", "value"],
            ),
            (
                "room_changed_avatar",
                "room_render.sys.room_changed_avatar",
                &["user"],
            ),
            (
                "room_changed_announcement",
                "room_render.sys.room_changed_announcement",
                &["user", "value"],
            ),
            (
                "room_changed_description",
                "room_render.sys.room_changed_description",
                &["user", "value"],
            ),
            ("room_e2e_enabled", "room_render.sys.e2e_enabled", &["user"]),
            (
                "room_e2e_disabled",
                "room_render.sys.e2e_disabled",
                &["user"],
            ),
            (
                "message_pinned",
                "room_render.sys.message_pinned",
                &["user"],
            ),
            (
                "message_pinned_e2e",
                "room_render.sys.message_pinned",
                &["user"],
            ),
            (
                "discussion-created",
                "room_render.sys.discussion_created",
                &["user", "name"],
            ),
            ("videoconf", "room_render.sys.videoconf", &["user"]),
            ("command", "room_render.sys.command", &["user", "command"]),
            (
                "abac-removed-user-from-room",
                "room_render.sys.abac_removed",
                &["user"],
            ),
            ("livechat-started", "room_render.sys.livechat_started", &[]),
            (
                "livechat-close",
                "room_render.sys.livechat_close_comment",
                &["comment"],
            ),
            (
                "livechat_video_call",
                "room_render.sys.livechat_video_call",
                &[],
            ),
            (
                "livechat_navigation_history",
                "room_render.sys.livechat_navigation",
                &[],
            ),
            (
                "livechat_transfer_history",
                "room_render.sys.livechat_transfer",
                &[],
            ),
            (
                "livechat_transfer_history_fallback",
                "room_render.sys.livechat_transfer",
                &[],
            ),
            (
                "livechat_transcript_history",
                "room_render.sys.livechat_transcript",
                &[],
            ),
            (
                "omnichannel_placed_chat_on_hold",
                "room_render.sys.on_hold",
                &[],
            ),
            (
                "omnichannel_on_hold_chat_resumed",
                "room_render.sys.on_hold_resumed",
                &[],
            ),
            (
                "omnichannel_priority_change_history",
                "room_render.sys.priority_changed",
                &[],
            ),
            (
                "omnichannel_sla_change_history",
                "room_render.sys.sla_changed",
                &[],
            ),
            (
                "brand-new-type",
                "room_render.sys.unknown",
                &["user", "kind"],
            ),
        ];
        // The value each argument carries for `sys(kind, "x")` without a role.
        let expected = |kind: &str, name: &'static str| {
            let value = match (kind, name) {
                (_, "user") => Arg::Text("alice".into()),
                ("new-owner" | "owner-removed", "role") => Arg::Key("room_render.role_owner"),
                ("new-moderator" | "moderator-removed", "role") => {
                    Arg::Key("room_render.role_moderator")
                }
                ("new-leader" | "leader-removed", "role") => Arg::Key("room_render.role_leader"),
                (_, "role") => Arg::Text(String::new()),
                ("brand-new-type", "kind") => Arg::Text("brand-new-type".into()),
                _ => Arg::Text("x".into()),
            };
            (name, value)
        };
        for (kind, key, args) in rows {
            let d = describe(&sys(kind, "x"), false);
            assert_eq!(d.key, *key, "{kind}");
            assert_eq!(names(&d), *args, "{kind}");
            let want: Vec<_> = args.iter().map(|n| expected(kind, n)).collect();
            assert_eq!(d.args, want, "{kind}");
            assert!(KEYS.contains(&d.key), "{kind}: {} not in KEYS", d.key);
            for (_, a) in &d.args {
                if let Arg::Key(k) = a {
                    assert!(KEYS.contains(k), "{kind}: {k} not in KEYS");
                }
            }
        }
    }

    #[test]
    fn describe_arguments() {
        let user = |s: &str| ("user", Arg::Text(s.to_owned()));
        assert_eq!(describe(&sys("uj", ""), false).args, vec![user("alice")]);
        assert_eq!(
            describe(&sys("uj", ""), true).args,
            vec![user("Alice Liddell")]
        );
        let mut blank_name = sys("uj", "");
        blank_name.u.name = Some("  ".into());
        assert_eq!(describe(&blank_name, true).args, vec![user("alice")]);
        assert_eq!(
            describe(&sys("au", "bob"), false).args,
            vec![user("alice"), ("target", Arg::Text("bob".into()))]
        );

        let role = |r: Option<&str>| {
            let mut m = sys("subscription-role-added", "bob");
            m.role = r.map(str::to_owned);
            describe(&m, false).args.pop().unwrap()
        };
        assert_eq!(
            role(Some("owner")),
            ("role", Arg::Key("room_render.role_owner"))
        );
        assert_eq!(
            role(Some("moderator")),
            ("role", Arg::Key("room_render.role_moderator"))
        );
        assert_eq!(
            role(Some("leader")),
            ("role", Arg::Key("room_render.role_leader"))
        );
        assert_eq!(role(Some("auditor")), ("role", Arg::Text("auditor".into())));
        assert_eq!(role(None), ("role", Arg::Text(String::new())));
        assert_eq!(
            describe(&sys("new-owner", "bob"), false).args[2],
            ("role", Arg::Key("room_render.role_owner"))
        );

        let privacy = |v: &str| describe(&sys("room_changed_privacy", v), false).args[1].clone();
        assert_eq!(
            privacy("c"),
            ("kind", Arg::Key("room_render.sys.privacy_public"))
        );
        assert_eq!(
            privacy("public"),
            ("kind", Arg::Key("room_render.sys.privacy_public"))
        );
        assert_eq!(
            privacy("p"),
            ("kind", Arg::Key("room_render.sys.privacy_private"))
        );
        assert_eq!(
            privacy("private"),
            ("kind", Arg::Key("room_render.sys.privacy_private"))
        );
        assert_eq!(privacy("d"), ("kind", Arg::Text("d".into())));

        // Blank once bidi controls are removed: "(none)" and the close without a comment.
        for blank in ["", "  ", "\u{202E}", " \u{2066}\u{2069} "] {
            assert_eq!(
                describe(&sys("room_changed_topic", blank), false).args[1],
                ("value", Arg::Key("room_render.sys.none")),
                "{blank:?}"
            );
            let close = describe(&sys("livechat-close", blank), false);
            assert_eq!(close.key, "room_render.sys.livechat_close", "{blank:?}");
            assert!(close.args.is_empty());
        }
        assert_eq!(
            describe(&sys("room_changed_topic", "Release"), false).args[1],
            ("value", Arg::Text("Release".into()))
        );
        assert_eq!(
            describe(&sys("brand-new-type", ""), false).args[1],
            ("kind", Arg::Text("brand-new-type".into()))
        );
        let mut no_type = sys("", "");
        no_type.t = None;
        assert_eq!(describe(&no_type, false).key, "room_render.sys.unknown");
    }

    /// `KEYS` is exactly the set of `room_render.` literals in the code above
    /// the tests (outside `KEYS` itself), so the desktop's locale completeness
    /// test sees every key `describe` can return.
    #[test]
    fn keys_match_literals() {
        let src = include_str!("system_text.rs");
        let code = src.split("#[cfg(test)]").next().unwrap();
        let (_, after) = code.split_once("pub const KEYS").unwrap();
        let (_, code) = after.split_once("\n];").unwrap();
        let mut used = std::collections::BTreeSet::new();
        for part in code.split("\"room_render.").skip(1) {
            let (rest, _) = part.split_once('"').unwrap();
            used.insert(format!("room_render.{rest}"));
        }
        let keys: std::collections::BTreeSet<String> =
            KEYS.iter().map(|k| (*k).to_owned()).collect();
        assert_eq!(keys.len(), KEYS.len(), "duplicate in KEYS");
        assert_eq!(used, keys);
    }

    #[test]
    fn hidden_types() {
        let global = vec!["uj".to_owned()];
        assert!(is_hidden("uj", &global, None));
        assert!(!is_hidden("ul", &global, None));
        let room = serde_json::json!(["ul"]);
        assert!(is_hidden("ul", &global, Some(&room)));
        assert!(!is_hidden("ul", &global, Some(&serde_json::json!(true))));
        assert!(!is_hidden("ul", &[], Some(&serde_json::json!("ul"))));
        assert!(!is_hidden("ul", &[], Some(&serde_json::json!([1, null]))));
    }
}
