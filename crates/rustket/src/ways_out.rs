//! Every way a typed text or a chosen file can take to the server, and the
//! files that may take it. All of them ask `outgoing::mode` first
//! (docs/e2e.md §7.6.1); what each does while the question is open is tested
//! with the composer (`every_way_out_is_closed_while_the_question_is_open`).
//! Over saved rooms the answer may be an old one: what a person typed waits in
//! the queue then, or is refused (`outgoing::typed_may_leave`).
//!
//! A test over the sources. A public function of the `rocketchat` crate with a
//! parameter that is not known as an id, a number or the like has to be named
//! here before the tests pass. What the test cannot see: whether a file that
//! may call really asks the rule; an endpoint put together from parts at run
//! time; a text handed over under the name of an id; a request made by another
//! crate; the phones (`rustket-ffi` has its own rule).

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::path::Path;

/// The functions that carry what a person wrote or chose, and the files that
/// name them (function, file, how often). First the protocol's, then those of
/// our own that lead to one.
const CARRIES_TEXT: &[(&str, &[(&str, usize)])] = &[
    // `prepare_send`; `send` there has the encrypted form only.
    ("send_message", &[("rustket/src/e2e/outgoing.rs", 1)]),
    ("e2e_send_message", &[("rustket/src/e2e/outgoing.rs", 2)]),
    // `prepare_edit`. The composer's call is the one of `e2e/outgoing.rs`.
    (
        "update_message",
        &[
            ("rustket/src/e2e/outgoing.rs", 1),
            ("rustket/src/room/composer/send.rs", 1),
        ],
    ),
    ("e2e_update_message", &[("rustket/src/e2e/outgoing.rs", 1)]),
    // `slash_commands_blocked` in `Composer::send`.
    ("commands_run", &[("rustket/src/uikit/commands.rs", 1)]),
    // `upload_mode` at the dialog's button (`Readable` only by the warning's),
    // and `plain_next` before the file leaves and once it is at the
    // server; `upload_file` does not ask again.
    ("send_plain_file", &[("rustket/src/room/upload.rs", 1)]),
    (
        "upload_file_asking",
        &[("rustket-core/src/posted_file.rs", 1)],
    ),
    ("upload_file", &[]),
    // The core's own of this name takes ciphertext only.
    ("upload_media", &[("rustket-core/src/e2e/files.rs", 1)]),
    ("upload_media_with_fields", &[]),
    ("confirm_media", &[("rustket-core/src/e2e/files.rs", 2)]),
    ("e2e_upload_media", &[("rustket-core/src/e2e/files.rs", 1)]),
    ("e2e_confirm_media", &[("rustket-core/src/e2e/files.rs", 1)]),
    // `takes_readable_text`: the composer's text beside an app button.
    ("ui_interaction", &[("rustket/src/uikit/controller.rs", 1)]),
    ("ui_interaction_with_timeout", &[]),
    // `takes_readable_text` in `CreateRoom::submit_request`.
    ("rooms_create_discussion", &[]),
    (
        "rooms_create_discussion_from",
        &[("rustket-core/src/create_room.rs", 1)],
    ),
    // Ours: `None` for the encryption sends readable text.
    (
        "send_outgoing",
        &[
            ("rustket/src/cache/mod.rs", 1),
            ("rustket/src/room/composer/send.rs", 1),
        ],
    ),
    ("commands::run", &[("rustket/src/uikit/controller.rs", 1)]),
    ("send_upload", &[("rustket/src/e2e/outgoing.rs", 1)]),
    ("confirm_upload_with", &[]),
];

/// The functions that take a method or an address and any body: a file that
/// calls one is named with the number of calls.
const TAKES_ANYTHING: &[(&str, &[(&str, usize)])] = &[
    (
        ".post(",
        &[
            ("rustket-core/src/create_room.rs", 1),
            ("rustket-core/src/room_admin.rs", 1),
            ("rustket/src/screens/account/api.rs", 2),
        ],
    ),
    (
        ".post_ok(",
        &[
            ("rustket-core/src/room_admin.rs", 4),
            ("rustket-core/src/room_notify.rs", 1),
            ("rustket/src/room/timeline/interact.rs", 1),
            ("rustket/src/screens/account/api.rs", 2),
            ("rustket/src/screens/account/security.rs", 1),
        ],
    ),
    (".post_with(", &[("rustket/src/screens/account/api.rs", 6)]),
    (".put_with(", &[]),
    (
        ".method_call(",
        &[("rustket/src/screens/account/api.rs", 1)],
    ),
    (
        ".method_call_raw(",
        &[("rustket/src/screens/account/api.rs", 4)],
    ),
    (".method_call_anon(", &[]),
    (
        ".call(",
        &[
            ("rustket/src/desktop/notifications/macos.rs", 2),
            ("rustket/src/omnichannel/glue.rs", 1),
        ],
    ),
    ("Method::POST", &[]),
    ("Method::PUT", &[]),
    ("Method::PATCH", &[]),
    (".multipart(", &[]),
];

/// Functions with a parameter of their own kind that carry no text for a room:
/// administration, the account itself, names and settings of rooms, searches,
/// keys, live chat (never encrypted).
const NO_ROOM_TEXT: &str = "admin_rooms admin_save_room_settings admin_send_welcome_email admin_set_user_avatar \
    admin_user_create admin_user_update admin_users_list assets_set assets_unset channels_create \
    create_service_room custom_sound_create custom_sound_update custom_user_status_create \
    custom_user_status_update delete delete_with directory_page download download_now \
    e2e_provide_users_suggested_group_keys e2e_reset_room_key e2e_set_user_keys \
    e2e_update_group_key email_inbox_save emoji_custom_create emoji_custom_update get get_with \
    groups_create groups_set_custom_fields integration_create integration_update \
    livechat_close_chat livechat_forward_chat livechat_request_email_transcript \
    livechat_save_room_info livechat_send_transcript login login_cas login_ldap login_oauth \
    login_password login_raw login_resume login_saml mailer_send \
    moderation_delete_reported_messages moderation_dismiss_message_reports \
    moderation_dismiss_reports_of_user moderation_dismiss_user_reports moderation_report_message \
    moderation_report_user moderation_reports_by_users moderation_user_reports oauth_app_create \
    oauth_app_update permissions_update provider_search push_token_register push_token_remove \
    react role_create role_update room_files room_member_total rooms_join saml_parse_metadata \
    save_canned_response save_settings search_messages send_confirmation_email \
    send_email_2fa_code send_invitation_email set_app_settings set_user_activity \
    setting_action_endpoint settings_add_custom_oauth settings_lookup \
    settings_remove_custom_oauth teams_create teams_update update_own_basic_info \
    users_delete_own_account users_set_avatar users_set_status users_set_status_message \
    validate_invite_token videoconf_rename videoconf_start watch_streams write_service_fields";

/// Addresses and methods that take a text or a file and that no function of
/// the protocol crate uses.
const OTHER_ADDRESSES: &[&str] = &[
    "chat.postMessage",
    "chat.sendMessage",
    "chat.update",
    "rooms.upload",
    "sendMessage",
    "updateMessage",
    "slashCommand",
    "createDiscussion",
    "sendFileMessage",
];

/// Files that name such an address in a log line only.
const IN_A_LOG_LINE: &[(&str, &str)] = &[
    ("rustket/src/uikit/commands.rs", "commands.run"),
    ("rustket/src/room/composer/send.rs", "chat.sendMessage"),
];

/// Parameters that are ids or names the server gave.
const ID_NAMES: &str = "rid id msg_id tmid pmid prid uid user_id room_id call_id file_id team_id \
    role_id app_id permission_id department_id agent_id inquiry_id priority_id history_id key_id \
    banner_id session_id trigger_id target_uid report_id setting_id visitor_id username usernames \
    users partner role roles team method first_unread_message_id rids rooms rooms_to_remove ids \
    room_ids members";

/// Types that hold no text.
const PLAIN_TYPES: &str = "bool u8 u16 u32 u64 usize i64 f64 RcDate Duration Instant Page \
    LivechatPage RoomType UserStatus TwoFactorCode ProgressFn TeamRef Sort ConnectionPresence \
    AgentStatus TeamType IntegrationType PushTokenKind RestClient TlsContext ServerUrl Query \
    HistoryOptions RoomMembersOptions RequestBuilder Credentials SessionOptions VideoConfAction \
    crate";

type Source = (String, String);

/// The sources below `dir` without their tests, without comments.
fn sources(dir: &Path, name: &str, out: &mut Vec<Source>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let name = format!("{name}/{}", p.file_name().unwrap().to_str().unwrap());
        if p.is_dir() {
            sources(&p, &name, out);
        } else if name.ends_with(".rs")
            && !name.ends_with("tests.rs")
            && name != "rustket/src/ways_out.rs"
        {
            out.push((name, code(&std::fs::read_to_string(&p).unwrap())));
        }
    }
}

fn code(text: &str) -> String {
    text.split("\nmod tests {")
        .next()
        .unwrap()
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// How often `text` names function `name` other than where it is made.
fn named(text: &str, name: &str) -> usize {
    text.match_indices(name)
        .filter(|(at, _)| {
            let before = &text[..*at];
            let next = &text[at + name.len()..];
            let made = ["fn ", "mod ", "\""].iter().any(|w| before.ends_with(w));
            let whole = !before.ends_with(is_word) && !next.starts_with(is_word);
            let after = next.trim_start();
            // A call, a function handed on, or one taken under a new name.
            let used = after.starts_with(['(', ',', ')', ';', '}'])
                || after.starts_with("::<")
                || after.starts_with("as ");
            whole && !made && used
        })
        .count()
}

struct Function {
    name: String,
    /// `name: type` as written.
    params: Vec<(String, String)>,
    strings: Vec<String>,
    reads_only: bool,
}

/// The public functions of the protocol crate that talk to a server.
fn functions(text: &str) -> Vec<Function> {
    const START: &str = "pub async fn ";
    let at: Vec<usize> = text.match_indices(START).map(|(i, _)| i).collect();
    at.iter()
        .enumerate()
        .map(|(i, from)| {
            let body = &text[from + START.len()..at.get(i + 1).copied().unwrap_or(text.len())];
            let name: String = body.chars().take_while(|c| is_word(*c)).collect();
            let head = &body[..body.find('{').unwrap_or(body.len())];
            // The list ends at the bracket that closes it.
            let mut depth = 0;
            let mut list = String::new();
            for c in head[head.find('(').unwrap_or(0)..].chars() {
                match c {
                    '(' | '<' | '[' => depth += 1,
                    ')' | '>' | ']' => depth -= 1,
                    _ => {}
                }
                if depth == 0 {
                    break;
                }
                list.push(if c == ',' && depth == 1 { '\n' } else { c });
            }
            let params = list
                .lines()
                .filter_map(|p| p.split_once(':'))
                .map(|(n, t)| (n.trim_matches(['(', ' ']).to_owned(), t.trim().to_owned()))
                .collect();
            let writes = [
                ".post", ".put", ".delete", ".method", ".call(", "Method::", "upload", "confirm",
            ];
            Function {
                name,
                params,
                strings: body
                    .split('"')
                    .skip(1)
                    .step_by(2)
                    .map(str::to_owned)
                    .collect(),
                reads_only: body.contains("get") && !writes.iter().any(|w| body.contains(w)),
            }
        })
        .collect()
}

/// The type without references and wrappers.
fn holds_no_text(name: &str, kind: &str) -> bool {
    let kind = kind
        .trim_start_matches("Option<")
        .trim_start_matches(['&', '[', '('])
        .trim_start_matches("mut ");
    let word: String = kind.chars().take_while(|c| is_word(*c)).collect();
    ID_NAMES.split_whitespace().any(|n| n == name)
        || PLAIN_TYPES.split_whitespace().any(|t| t == word)
}

/// What is wrong with the sources: one line each, with what to do.
fn faults(protocol: &[Source], app: &[Source]) -> Vec<String> {
    let mut out = Vec::new();
    let mut addresses: BTreeSet<String> = OTHER_ADDRESSES.iter().map(|s| (*s).into()).collect();
    let carries = |name: &str| CARRIES_TEXT.iter().any(|(n, _)| *n == name);
    let generic = |name: &str| {
        TAKES_ANYTHING
            .iter()
            .any(|(n, _)| n.trim_matches(['.', '(']) == name)
    };
    let mut seen = BTreeSet::new();
    for (file, text) in protocol {
        for f in functions(text) {
            seen.insert(f.name.clone());
            if carries(&f.name) {
                addresses.extend(
                    f.strings
                        .iter()
                        .map(|s| s.split("/{").next().unwrap_or(s).to_owned())
                        .filter(|s| s.contains('.') && !s.contains(' ')),
                );
                continue;
            }
            let odd = f.params.iter().find(|(n, t)| !holds_no_text(n, t));
            if let Some((p, t)) = odd
                && !f.reads_only
                && !generic(&f.name)
                && !NO_ROOM_TEXT.split_whitespace().any(|n| n == f.name)
            {
                out.push(format!(
                    "{file}: `{}` sends `{p}: {t}`. Does it carry what a person wrote or chose \
                     for a room? Then name it in CARRIES_TEXT with its callers, which ask \
                     `outgoing::mode`; else in NO_ROOM_TEXT",
                    f.name
                ));
            }
        }
    }
    for name in NO_ROOM_TEXT.split_whitespace() {
        if !seen.contains(name) {
            out.push(format!("NO_ROOM_TEXT names `{name}`, which is gone"));
        }
    }
    for (file, text) in app {
        let allowed =
            |list: &[(&str, usize)]| list.iter().find(|(f, _)| f == file).map_or(0, |(_, n)| *n);
        for (name, files) in CARRIES_TEXT {
            let (n, may) = (named(text, name), allowed(files));
            if n != may {
                out.push(format!(
                    "{file}: names `{name}` {n} times, {may} known. A new way out asks \
                     `outgoing::mode` first and gets its line in CARRIES_TEXT"
                ));
            }
        }
        for (call, files) in TAKES_ANYTHING {
            let generic = call.replace('(', "::<");
            let n = text.matches(call).count()
                + if generic == *call {
                    0
                } else {
                    text.matches(&generic).count()
                };
            let may = allowed(files);
            if n != may {
                out.push(format!(
                    "{file}: `{call}` {n} times, {may} known. It must not carry a room's text; \
                     then it gets its line in TAKES_ANYTHING"
                ));
            }
        }
        for s in text.split('"').skip(1).step_by(2) {
            if let Some(a) = addresses.iter().find(|a| {
                s.strip_prefix(a.as_str())
                    .is_some_and(|rest| !rest.starts_with(is_word))
            }) && !IN_A_LOG_LINE.contains(&(file.as_str(), a.as_str()))
            {
                out.push(format!(
                    "{file}: the address `{a}`. Use the function of the protocol crate, which \
                     CARRIES_TEXT knows"
                ));
            }
        }
    }
    out
}

fn real() -> (Vec<Source>, Vec<Source>) {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut protocol = Vec::new();
    for dir in ["rest", "session"] {
        let name = format!("rocketchat/src/{dir}");
        sources(&crates.join(&name), &name, &mut protocol);
    }
    let mut app = Vec::new();
    for c in ["rustket", "rustket-core"] {
        sources(&crates.join(c).join("src"), &format!("{c}/src"), &mut app);
    }
    (protocol, app)
}

#[test]
fn every_way_out_is_known() {
    let (protocol, app) = real();
    let faults = faults(&protocol, &app);
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// A file or a function that nobody named is found.
#[test]
fn a_new_way_out_is_found() {
    let (protocol, app) = real();
    let app_files = [
        "crate::e2e::outgoing::send_outgoing(rest, out, None).await",
        "crate::e2e::outgoing::update_message(rest, rid, mid, text, None).await",
        "use crate::e2e::outgoing::send_outgoing as quick;",
        "rest.post_ok(\"chat.sendMessage\", &body).await",
        "let to = \"chat.sendMessage\";",
        "rest.post::<Value, _>(path, &body).await",
        "rest.method_call_raw(\"slashCommand\", params, false).await",
        "session.call(name, params).await",
        "let to = \"commands.run\";",
        "let to = format!(\"rooms.media/{rid}\");",
        "rest.upload_media(rid, name, mime, source, None).await",
        "rest.request(reqwest::Method::POST, url).await",
        "rest.commands_run(&c, &p, rid, None, None).await",
        "crate::uikit::commands::run(ws, rest, rid, tmid, c, p, None)",
        "uploads.map(RestClient::upload_file)",
    ];
    for line in app_files {
        let mut app = app.clone();
        app.push(("rustket/src/new.rs".into(), format!("fn f() {{ {line} }}")));
        assert!(!faults(&protocol, &app).is_empty(), "{line}");
    }
    let functions = [
        "pub async fn chat_whisper(&self, rid: &str, text: &str) -> Result<()> { self.post_ok(\"chat.whisper\", &b).await }",
        "pub async fn note(&self, rid: &str, note: &NewNote) -> Result<()> { self.post_ok(\"x.y\", note).await }",
        "pub async fn hand_in(&self, rid: &str, file: Option<UploadSource>) -> Result<()> { self.upload(file).await }",
    ];
    for f in functions {
        let mut protocol = protocol.clone();
        protocol.push(("rocketchat/src/rest/new.rs".into(), f.into()));
        assert!(!faults(&protocol, &app).is_empty(), "{f}");
    }
}
