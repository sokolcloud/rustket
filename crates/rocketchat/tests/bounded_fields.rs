//! The guard of the bounds (design §3.12, guards 1 to 3): a field, a type or a
//! REST function that takes server input cannot be added around the bounds
//! without a visible decision.
//!
//! - **Guard 1, the rules are complete.** Every serde field of every table's
//!   model has a rule and every rule names a field (recorded from serde's own
//!   `FIELDS` through a recording `Deserializer`); every table a profile
//!   reaches is in [`registry`]; every `pub static …: Profile` of
//!   `src/bound/rules.rs` is in `bounded_common::profiles`; every table's
//!   `model` names exactly one `Deserialize` type of `crates/rocketchat/src`;
//!   `Class::Exempt` only on [`EXEMPT_RULES`]; no raw value at the top of a
//!   profile is kept at any weight.
//! - **Guard 2, every JSON-facing type is known.** A `syn` scan of every
//!   `crates/*/src` finds each type that derives or implements `Deserialize`.
//!   Gated types, their parts, types read only under a rule of a part, and
//!   scalar types need nothing; every other one needs a line in
//!   `tests/bounded_exempt.txt` with a class and a reason. The number of `GAP`
//!   lines is pinned ([`KNOWN_GAPS`]) and each is in exactly one group of
//!   [`GAP_GROUPS`] (who fills it, how large, where it reaches; constants named
//!   there are checked against the sources). Each section of the file allows
//!   its own classes ([`SECTIONS`]). A field of any scanned type that names a
//!   profile's model must be read leniently (`deserialize_with` of `lenient::`
//!   or `bound::`) or be listed as `HAND` (the container check). Stale lines
//!   fail.
//! - **Guard 3, REST reads gated records on the record path.** (3a) A function
//!   of `src/rest/` whose return type names what only a gate's walk bounds (a
//!   profile's model, a part, a type filed `RULE` or under a rule, a type
//!   filed `GAP` whose reason starts with the `TABLE.key` of the rule that
//!   bounds it on another path, or any type of `rocketchat` that holds one; a part made only of numbers and
//!   flags is not counted) calls a record helper of `rest/record.rs`,
//!   `records`/`in_place`/`method_call_into` with a record slot among the
//!   call's arguments (built there or in a `let` of the same function), or a
//!   function that does; `root` passes only together with `root_record`; the
//!   whole-body readers (`get`, `post`, …, `method_call`, `method_call_anon`,
//!   `method_call_raw`, `apps_get`, `apps_send`) never pass, called as a
//!   method or as a path (`RestClient::get(&rest, …)`, `Self::get(…)`). Else it
//!   is listed under `[rest]`; a function that passes and also reads answers
//!   whole is listed there with the number of those reads. A public function
//!   of `src/rest/` that returns a raw `serde_json::Value` is listed under
//!   `[rest-value]`; one that reads an answer whole only to drop it (`let _:
//!   Value`, `.map(|_| …)`, an untyped read as a statement of its own or bound
//!   by `let _ =`) under `[rest-drop]`. A slot only counts when its
//!   type's `Record` is a gate or is listed in [`RECORDS_NOT_A_GATE`] with a
//!   reason; every function of `src/rest/` generic over what it returns is in
//!   [`GENERIC_REST_FNS`] with its kind (a reader is in [`READERS`]).
//!   (3b) Outside `src/rest/`, every function that calls a whole-body reader
//!   (`RestClient::get`, `post`, …, `lenient::counted`,
//!   `lenient::vec_from_value`, as a method or a path) or a DDP method
//!   (`.call(name, params)`, outside `src/session/` and `meteor-ddp`) is listed
//!   under `[whole-body]` with the number of such calls it makes.
//! - **The weighed DDP frame** (`DdpConfig`, `Weigh`, `visit_map`, `CallError`):
//!   see [`ddp_config_sets_the_frame_reader`] and the three tests after it.
//!
//! What the scan reads and skips: every `.rs` file under `crates/*/src`, in
//! sorted order, except files named `tests*.rs`, the files of modules declared
//! under `#[cfg(test)]` (and everything under their folders), items under
//! `#[cfg(test)]` (also `all(test, …)`) and `#[test]` functions. Items under any
//! other `cfg` (android, macOS, Windows, the `mas` feature) are scanned like
//! the rest: the scan does not evaluate `cfg`. Types and functions inside
//! function bodies are scanned. A `derive` is recognised by the last segment
//! (`Deserialize`, `serde::Deserialize`), inside `cfg_attr`, and through a
//! `use … Deserialize as Alias` of the same file. A hand-written
//! `impl Deserialize` makes its type JSON-facing like a derive (its fields
//! are not known, so it is never scalar). The fields of a
//! `#[serde(from/try_from = "…")]` type are filled by the source type, which
//! is checked in their place.
//!
//! A call, for guards 3a and 3b and the frame checks: a call expression or a
//! method call; inside a macro's tokens, which `syn` does not parse
//! (`tokio::join!`, `select!`, `format!`, `matches!`, the project's own), an
//! ident directly followed by a parenthesised group (after an optional
//! turbofish), with or without a leading `.` or `::`. An ident a macro only
//! mentions is not a call.
//!
//! What the guard does not see (design risk 11):
//!
//! - hand-built paths: `session/events.rs` arms that read a `Value` by hand,
//!   the desktop directory's `Entry::parse`, the service blobs' `from_value_at`,
//!   and any other code that takes fields out of a `serde_json::Value` (a type
//!   reached only through a `Value` and parsed later is seen only when it
//!   derives `Deserialize` itself);
//! - code made by a macro: an item macro or a `macro_rules!` body whose tokens
//!   name `Deserialize` fails the scan ([`no_macro_hides_a_deserialize`])
//!   unless it is `gated_serde!` or `gated_model!`, but a macro that builds
//!   the name (`paste!`-style) or a build script is not seen;
//! - `#[path = "…"]` modules are read where the file lies, not where the
//!   attribute puts them (a test module moved that way is scanned, never
//!   skipped);
//! - types are known by their last name: two types of one name are one node
//!   of the graph (guard 1d makes a table's model unique in `rocketchat`);
//! - serde `alias`es (serde records them in `FIELDS` with the field's name);
//! - what a hand-written `Deserialize` reads, and what a `[types]` line's type
//!   holds: a decision covers the type, not the types of its fields, except
//!   that each of those is itself scanned and needs its own decision;
//! - guard 3b finds a whole-body call by its method name, its number of
//!   arguments and a sign that it is a REST call (a turbofish, a receiver
//!   whose name holds `rest` or `client`, or an endpoint string or `format!`
//!   as the first argument), inside macros as outside: a call through a
//!   variable path on a receiver of another name, or a `RestClient::send` of
//!   a request held in a variable, is not seen; a `[whole-body]` line is
//!   keyed by function, so a second read that replaces one of the counted
//!   reads is not seen either (the count is what is compared);
//! - guard 3a goes by names, not by what a function returns from where: a
//!   function that calls a method of another type named like a passing
//!   function (`.items()`, `.list()`: the fixpoint is over bare names) passes,
//!   and a whole read is counted by the reader's name and argument count, so
//!   a reader reached through a closure, a function pointer or a helper of
//!   another name is not; a slot built elsewhere and passed in as a parameter
//!   does not count as a slot (the function needs a line), and one held in a
//!   field or returned by a function of another name is not followed;
//! - what 3a's return check cannot name: a function that returns `Self`, a
//!   `Box<RawValue>`, an alias of `Value` (`type Raw = Value`) or a plain std
//!   string or collection of strings that holds member text (a `String`, a
//!   `Vec<String>`) is not seen as carrying; the generic functions are known
//!   only by their own type parameters (a generic `impl` block's parameter in
//!   a method's return is not);
//! - a DDP method call is known by the name `call` and two arguments; a call
//!   through another name (a wrapper, `call_with`) is seen only as that
//!   wrapper's own call. A `Record` implemented inside a macro other than a
//!   `macro_rules!` whose body says `Record for` is not seen;
//! - a raw `serde_json::Value` read whole by a function outside `src/rest/`
//!   and parsed later (`serde_json::from_value::<Vec<Room>>`): the read is a
//!   `[whole-body]` line, the parse is not seen; inside `src/rest/` only the
//!   public functions that return a `Value` are listed (`[rest-value]`), not
//!   a crate-private helper's;
//! - inside `src/rest/`, a whole-body read bound to a `Value` and then read by
//!   hand or by `lenient` (`let v: Value = self.get(…)?; v["success"]`): a
//!   read is typed when its turbofish names a type other than `Value`, when
//!   it initialises a `let` annotated with another type, or when the function
//!   returns it; of the untyped ones `[rest-drop]` sees only the dropped
//!   shapes (`let _: Value`, `.map(|_| …)`, a statement of its own, `let _ =`).
//!   On 2026-12-15 the untyped rest were 69 functions (one read each:
//!   `settings_public`, `livechat_departments`, `action_buttons`,
//!   `integrations_list`, `method_call`, …), too many to list here; what they
//!   keep is judged by guard 3a through what they return;
//! - the class of a `visit_map` of `rest/record.rs` is checked by the
//!   presence of one call (`value_of`, `skip_map`, `read_map`, `visit_map`),
//!   not by its dataflow: a `visit_map` that reads one key through
//!   `value_of` and another whole passes as `ValueOf`; `visit_seq` and
//!   `Slot::read` are not classified;
//! - the guard judges no reason: the reviewer does.
#![allow(clippy::unwrap_used)]

mod bounded_common;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use bounded_common::{profiles, reached_tables, short};
use rocketchat::bound::{self, Class, Short, Table};
use serde::Deserialize;
use serde::de;
use syn::visit::Visit;

use rocketchat::bound::{
    ADMIN_ROOM_TABLE, ADMIN_USER, ADMIN_USER_ROOM, ADMIN_USER_TABLE, ATTACHMENT, ATTACHMENT_FIELD,
    AUTHOR, CHANNEL_REF, CONTACT, CONTACT_CHANNEL, CONTACT_CHANNEL_TABLE, CONTACT_TABLE,
    CONTACT_VISITOR, DEPARTMENT_REF, DIMENSIONS, DIRECTORY_ENTRY_TABLE, E2E_MENTIONS, EMAIL,
    ENABLED, FILE_INFO, FILE_ITEM, FILE_ITEM_TABLE, ID_REF, INQUIRY, INQUIRY_TABLE, JOINABLE_CALL,
    JOINABLE_CALL_TABLE, LAST_CHAT, LAST_MESSAGE_TABLE, LIGHT_ATTACHMENT, LIGHT_FILE,
    LIGHT_MENTION, LIVECHAT_AGENT, LIVECHAT_AGENT_TABLE, MARKS_KEY, MEMBER_SUBSCRIPTION, MENTION,
    MESSAGE, MESSAGE_TABLE, MESSAGE_URL, MODERATION_REPORT, MODERATION_REPORT_TABLE, OLD_ROOM_KEY,
    OMNICHANNEL_SOURCE, OUTBOX_TABLE, PLAINTEXT, PLAINTEXT_TABLE, RAW_E2E, RAW_USER_WITHOUT_KEY,
    RAW_USER_WITHOUT_KEY_TABLE, REACTION, READ_RECEIPT, READ_RECEIPT_TABLE, REPORT_ROOM,
    REPORT_USER, REPORT_USER_ENTRY, REPORT_USER_TABLE, REPORTED_MESSAGE, REPORTED_MESSAGE_TABLE,
    REPORTED_MESSAGES_ROW, REPORTED_MESSAGES_ROW_TABLE, RESPONSE_BY, ROOM, ROOM_PARENT_TABLE,
    ROOM_ROLE, ROOM_ROLE_TABLE, ROOM_SUMMARY_TABLE, ROOM_TABLE, SELECTED_AGENT, SUBSCRIPTION,
    SUBSCRIPTION_TABLE, TEAM, TEAM_AUTOCOMPLETE_TABLE, TEAM_MEMBER, TEAM_MEMBER_TABLE,
    TEAM_MEMBER_USER, TEAM_TABLE, TRANSFER_ACTOR, TRANSFER_DATA, URL_HEADERS, USER,
    USER_IN_ROLE_TABLE, USER_REF, USER_REPORTS_ROW, USER_REPORTS_ROW_TABLE, USER_SERVICES,
    USER_SETTINGS, USER_SUMMARY, USER_SUMMARY_TABLE, USER_TABLE, VIDEO_CONF_CAPABILITIES,
    VIDEO_CONF_MESSAGES, VIDEO_CONF_USER_ENTRY, VIDEO_CONF_USER_TABLE, VIDEO_CONFERENCE,
    VIDEO_CONFERENCE_TABLE, VISITOR, VISITOR_EMAIL, VISITOR_PHONE, VISITOR_REF, VISITOR_TABLE,
    WAITING_USER,
};
use rocketchat::e2e::E2eMentions;
use rocketchat::models::admin::{
    AdminRoom, AdminUser, AdminUserRoom, ModerationReport, ReportRoom, ReportUser, ReportedMessage,
    ReportedMessagesRow, UserInRole, UserReportsRow,
};
use rocketchat::models::{
    AttachmentField, ChannelRef, Contact, ContactChannel, ContactVisitor, DepartmentRef,
    Dimensions, DirectoryEntry, Email, Enabled, FileInfo, FileItem, IdRef, Inquiry, JoinableCall,
    LastChat, LivechatAgent, MemberSubscription, Mention, Message, MessageAttachment, MessageUrl,
    OldRoomKey, OmnichannelSource, Reaction, ReadReceipt, ResponseBy, Room, RoomParent, RoomRole,
    RoomSummary, SelectedAgent, Subscription, Team, TeamAutocompleteItem, TeamMember,
    TeamMemberUser, TransferActor, TransferData, UrlHeaders, User, UserRef, UserServices,
    UserSettings, UserSummary, VideoConfCapabilities, VideoConfMessages, VideoConfUser,
    VideoConference, Visitor, VisitorEmail, VisitorPhone, VisitorRef, WaitingUser,
};
use rocketchat::rest::{RawE2e, RawUserWithoutKey};

// ===== guard 1: the registry =====

/// A `Deserializer` that records the field list serde's derived code passes
/// to `deserialize_struct`, then stops.
struct Rec<'a>(&'a mut &'static [&'static str]);

#[derive(Debug)]
struct Stop;

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("stop")
    }
}

impl std::error::Error for Stop {}

impl de::Error for Stop {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Stop
    }
}

impl<'de> de::Deserializer<'de> for Rec<'_> {
    type Error = Stop;

    fn deserialize_any<V: de::Visitor<'de>>(self, _: V) -> Result<V::Value, Stop> {
        Err(Stop)
    }

    fn deserialize_struct<V: de::Visitor<'de>>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Stop> {
        *self.0 = fields;
        Err(Stop)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes
        byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct map enum
        identifier ignored_any
    }
}

/// The field list a `deserialize` gives [`Rec`].
fn fields_by(read: impl FnOnce(Rec<'_>)) -> &'static [&'static str] {
    let mut f: &'static [&'static str] = &[];
    read(Rec(&mut f));
    f
}

/// One table of the registry and the fields of its model.
struct Entry {
    /// The model type as written in [`registry`].
    ty: &'static str,
    table: &'static Table,
    /// The fields of the derived code: `<T>::deserialize`, which is the
    /// inherent one of a gated model (`#[serde(remote = "Self")]`).
    fields: &'static [&'static str],
    /// The fields through the `Deserialize` trait: none when it is the gate.
    through_trait: &'static [&'static str],
    /// The keys of a model read by hand, with where it is read.
    hand: Option<&'static str>,
}

macro_rules! registry {
    ($($t:ty => $($table:ident),+;)*) => {
        vec![$($(Entry {
            ty: stringify!($t),
            table: &$table,
            fields: fields_by(|r| {
                let _ = <$t>::deserialize(r);
            }),
            through_trait: fields_by(|r| {
                let _ = <$t as Deserialize>::deserialize(r);
            }),
            hand: None,
        },)+)*]
    };
}

/// Every table a profile reaches, with its model: `Type => TABLE, …;`. A new
/// table needs a line here (guard 1b).
fn registry() -> Vec<Entry> {
    let mut out = registry! {
        Message => MESSAGE_TABLE, LAST_MESSAGE_TABLE, OUTBOX_TABLE;
        MessageAttachment => ATTACHMENT, LIGHT_ATTACHMENT;
        FileInfo => FILE_INFO, LIGHT_FILE;
        UserRef => AUTHOR, USER_REF;
        Mention => MENTION, LIGHT_MENTION;
        ChannelRef => CHANNEL_REF;
        IdRef => ID_REF;
        Reaction => REACTION;
        MessageUrl => MESSAGE_URL;
        UrlHeaders => URL_HEADERS;
        Dimensions => DIMENSIONS;
        AttachmentField => ATTACHMENT_FIELD;
        TransferData => TRANSFER_DATA;
        TransferActor => TRANSFER_ACTOR;
        DepartmentRef => DEPARTMENT_REF;
        E2eMentions => E2E_MENTIONS;
        Room => ROOM_TABLE;
        WaitingUser => WAITING_USER;
        ResponseBy => RESPONSE_BY;
        Subscription => SUBSCRIPTION_TABLE;
        OldRoomKey => OLD_ROOM_KEY;
        VisitorRef => VISITOR_REF;
        User => USER_TABLE;
        Email => EMAIL;
        UserSettings => USER_SETTINGS;
        UserServices => USER_SERVICES;
        Enabled => ENABLED;
        Inquiry => INQUIRY_TABLE;
        SelectedAgent => SELECTED_AGENT;
        UserSummary => USER_SUMMARY_TABLE;
        MemberSubscription => MEMBER_SUBSCRIPTION;
        VideoConfUser => VIDEO_CONF_USER_TABLE, VIDEO_CONF_USER_ENTRY;
        AdminUser => ADMIN_USER_TABLE;
        AdminUserRoom => ADMIN_USER_ROOM;
        AdminRoom => ADMIN_ROOM_TABLE;
        TeamMember => TEAM_MEMBER_TABLE;
        TeamMemberUser => TEAM_MEMBER_USER;
        RoomSummary => ROOM_SUMMARY_TABLE;
        RoomParent => ROOM_PARENT_TABLE;
        TeamAutocompleteItem => TEAM_AUTOCOMPLETE_TABLE;
        DirectoryEntry => DIRECTORY_ENTRY_TABLE;
        FileItem => FILE_ITEM_TABLE;
        UserInRole => USER_IN_ROLE_TABLE;
        VideoConference => VIDEO_CONFERENCE_TABLE;
        VideoConfMessages => VIDEO_CONF_MESSAGES;
        VideoConfCapabilities => VIDEO_CONF_CAPABILITIES;
        ReadReceipt => READ_RECEIPT_TABLE;
        RoomRole => ROOM_ROLE_TABLE;
        JoinableCall => JOINABLE_CALL_TABLE;
        Visitor => VISITOR_TABLE;
        VisitorEmail => VISITOR_EMAIL;
        VisitorPhone => VISITOR_PHONE;
        LastChat => LAST_CHAT;
        ContactChannel => CONTACT_CHANNEL_TABLE;
        Contact => CONTACT_TABLE;
        ContactVisitor => CONTACT_VISITOR;
        OmnichannelSource => OMNICHANNEL_SOURCE;
        LivechatAgent => LIVECHAT_AGENT_TABLE;
        Team => TEAM_TABLE;
        RawUserWithoutKey => RAW_USER_WITHOUT_KEY_TABLE;
        RawE2e => RAW_E2E;
        ReportRoom => REPORT_ROOM;
        ReportUser => REPORT_USER_TABLE, REPORT_USER_ENTRY;
        ReportedMessagesRow => REPORTED_MESSAGES_ROW_TABLE;
        UserReportsRow => USER_REPORTS_ROW_TABLE;
        ReportedMessage => REPORTED_MESSAGE_TABLE;
        ModerationReport => MODERATION_REPORT_TABLE;
    };
    // Read by hand, not by serde: the keys are those its reader takes.
    out.push(Entry {
        ty: "DecryptedMessage",
        table: &PLAINTEXT_TABLE,
        fields: &["msg", "text", "attachments", "files", "file"],
        through_trait: &[],
        hand: Some("DecryptedMessage::from_value (src/e2e/payload.rs)"),
    });
    out
}

/// `(table, key)` pairs whose rule may be `Class::Exempt` (design §3.4: values
/// an editor sends back whole).
const EXEMPT_RULES: &[(&str, &str, &str)] = &[
    (
        "USER_SETTINGS",
        "preferences",
        "own preferences, written back whole by users.setPreferences",
    ),
    (
        "ADMIN_USER",
        "customFields",
        "the admin user editor sends the custom fields back whole",
    ),
];

/// Profile models whose `Deserialize` trait is not the gate, with why.
const TRAIT_NOT_THE_GATE: &[(&str, &str)] = &[
    (
        "RawUserWithoutKey",
        "read only through its Record (rest/e2e.rs), which runs the gate; its trait is the \
         derived code by design",
    ),
    (
        "DecryptedMessage",
        "read by hand (DecryptedMessage::from_value), not through Deserialize",
    ),
];

const RULES_HELP: &str = "Add a Rule to the table in crates/rocketchat/src/bound/rules.rs \
                          (classes: design §3.4)";

/// Guard 1a: every recorded field has a rule, every rule names a field; the
/// trait's `Deserialize` of a gated model is the gate (no field list).
#[test]
fn every_field_has_a_rule() {
    let scan = scan();
    let mut errors = Vec::new();
    for e in registry() {
        let t = e.table;
        if e.fields.is_empty() {
            let flattened: Vec<String> = scan
                .types_named(short(e.ty))
                .filter(|d| d.file.starts_with(ROCKETCHAT_SRC))
                .flat_map(|d| d.fields.iter().filter(|f| f.flatten && !f.skipped))
                .map(|f| f.name.clone())
                .collect();
            if flattened.is_empty() {
                errors.push(format!(
                    "{}: the registry entry {} records no fields: its derived Deserialize is not \
                     reached (a gated model needs #[serde(remote = \"Self\")] and the gate as \
                     its Deserialize, models/mod.rs gated_serde!)",
                    t.name, e.ty
                ));
            } else {
                errors.push(format!(
                    "{}: {} has #[serde(flatten)] on {flattened:?}: with a flatten field serde reads the model as a map and gives no \
                     field list, so this guard cannot hold its fields against the table's rules, \
                     and the flattened field takes every key no other field names. A model of a \
                     table takes no flatten: give each key its own field and rule ({RULES_HELP})",
                    t.name, e.ty
                ));
            }
            continue;
        }
        for f in e.fields {
            if t.rule(f).is_none() {
                errors.push(format!(
                    "{}: no rule for \"{f}\" ({}). {RULES_HELP}.",
                    t.name, e.ty
                ));
            }
        }
        for k in t.keys() {
            if !e.fields.contains(&k) {
                errors.push(format!(
                    "{}: the rule \"{k}\" names no field of {}: remove it from \
                     crates/rocketchat/src/bound/rules.rs, or fix its key",
                    t.name, e.ty
                ));
            }
        }
        if e.hand.is_some() {
            continue;
        }
        let gate = scan.de_impl_in_rocketchat(short(e.ty));
        if gate && !e.through_trait.is_empty() {
            errors.push(format!(
                "{}: {} implements Deserialize by hand or by gated_serde!, yet the trait reads \
                 the fields {:?}: its Deserialize must be the gate",
                t.name, e.ty, e.through_trait
            ));
        }
        if !gate && e.through_trait != e.fields {
            errors.push(format!(
                "{}: {} reads other fields through the trait ({:?}) than its derived code",
                t.name, e.ty, e.through_trait
            ));
        }
        if short(e.ty) != t.model {
            errors.push(format!(
                "{}: the registry pairs it with {} but its model is {}",
                t.name, e.ty, t.model
            ));
        }
    }
    // The model of every profile's top table reads no fields through the
    // trait: its `Deserialize` is the gate (gated_serde!, gated_model! or a
    // hand impl), whatever the scan finds. A model that lost both its gate
    // and `remote = "Self"` has the derive as its trait and fails here.
    for p in profiles() {
        if let Some((_, why)) = TRAIT_NOT_THE_GATE.iter().find(|(m, _)| *m == p.table.model) {
            assert!(!why.is_empty());
            continue;
        }
        let Some(e) = registry()
            .into_iter()
            .find(|e| std::ptr::eq(e.table, p.table))
        else {
            continue;
        };
        if !e.through_trait.is_empty() || !scan.de_impl_in_rocketchat(short(e.ty)) {
            errors.push(format!(
                "{}: the model {} of the profile {} reads the fields {:?} through its \
                 Deserialize, or has no gate: a profile's model keeps its derived code under \
                 #[serde(remote = \"Self\")] and takes the gate as its Deserialize \
                 (gated_serde! or gated_model!, crates/rocketchat/src/models/mod.rs)",
                p.table.name, e.ty, p.name, e.through_trait
            ));
        }
    }
    // A message's marks and weight are not read from the network.
    let message = registry()
        .into_iter()
        .find(|e| std::ptr::eq(e.table, &MESSAGE_TABLE))
        .unwrap();
    assert!(!message.fields.contains(&MARKS_KEY) && !message.fields.contains(&"weight"));
    assert!(message.through_trait.is_empty());
    assert_eq!(MESSAGE.keys().count(), MESSAGE_TABLE.rules.len());
    assert_eq!(
        MESSAGE_TABLE.rule_for_field("edited_by").unwrap().key,
        "editedBy"
    );
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// Guard 1b: every table a profile reaches is in the registry (and every
/// registry table is reached); each reaches its tables as listed.
#[test]
fn every_reached_table_is_registered() {
    let reg = registry();
    let reached = reached_tables();
    let mut errors = Vec::new();
    for t in &reached {
        if !reg.iter().any(|e| std::ptr::eq(e.table, *t)) {
            let by: Vec<&str> = profiles()
                .iter()
                .filter(|p| p.profile.tables().iter().any(|r| std::ptr::eq(*r, *t)))
                .map(|p| p.name)
                .collect();
            errors.push(format!(
                "table {} (model {}) is reached by {} but its fields are not recorded: add \
                 `{} => {};` to registry() in crates/rocketchat/tests/bounded_fields.rs",
                t.name,
                t.model,
                by.join(", "),
                t.model,
                table_static(t.name)
            ));
        }
    }
    for e in &reg {
        if !reached.iter().any(|t| std::ptr::eq(*t, e.table)) {
            errors.push(format!(
                "registry entry {} => {}: no profile reaches this table; remove the entry",
                e.ty, e.table.name
            ));
        }
        for other in &reg {
            if !std::ptr::eq(e, other) && std::ptr::eq(e.table, other.table) {
                errors.push(format!("registry: {} is listed twice", e.table.name));
            }
        }
    }
    for p in profiles() {
        for t in p.profile.tables() {
            assert!(
                bounded_common::path_to(p.profile, t).is_some(),
                "{} {}",
                p.name,
                t.name
            );
        }
    }
    // Each profile reaches these tables (the pairs the in-crate tests held).
    let message_family: [&Table; 17] = [
        &MESSAGE_TABLE,
        &ATTACHMENT,
        &FILE_INFO,
        &AUTHOR,
        &USER_REF,
        &MENTION,
        &CHANNEL_REF,
        &ID_REF,
        &REACTION,
        &MESSAGE_URL,
        &URL_HEADERS,
        &DIMENSIONS,
        &ATTACHMENT_FIELD,
        &TRANSFER_DATA,
        &TRANSFER_ACTOR,
        &DEPARTMENT_REF,
        &E2E_MENTIONS,
    ];
    let mut pairs: Vec<(&bound::Profile, &Table)> =
        message_family.iter().map(|t| (&MESSAGE, *t)).collect();
    pairs.extend([
        (&ROOM, &LAST_MESSAGE_TABLE),
        (&ROOM, &RESPONSE_BY),
        (&ROOM, &LIGHT_ATTACHMENT),
        (&ROOM, &WAITING_USER),
        (&ROOM, &LIGHT_MENTION),
        (&ROOM, &LIGHT_FILE),
        (&SUBSCRIPTION, &OLD_ROOM_KEY),
        (&SUBSCRIPTION, &VISITOR_REF),
        (&USER, &ENABLED),
        (&USER, &EMAIL),
        (&USER, &USER_SETTINGS),
        (&USER, &USER_SERVICES),
        (&INQUIRY, &VISITOR_REF),
        (&INQUIRY, &SELECTED_AGENT),
        (&INQUIRY, &LAST_MESSAGE_TABLE),
        (&PLAINTEXT, &ATTACHMENT),
        (&USER_SUMMARY, &MEMBER_SUBSCRIPTION),
        (&ADMIN_USER, &ADMIN_USER_ROOM),
        (&ADMIN_USER, &EMAIL),
        (&TEAM_MEMBER, &TEAM_MEMBER_USER),
        (&TEAM_MEMBER, &USER_REF),
        (&VIDEO_CONFERENCE, &VIDEO_CONF_USER_ENTRY),
        (&VIDEO_CONFERENCE, &VIDEO_CONF_MESSAGES),
        (&VIDEO_CONFERENCE, &VIDEO_CONF_CAPABILITIES),
        (&VIDEO_CONFERENCE, &USER_REF),
        (&READ_RECEIPT, &USER_REF),
        (&ROOM_ROLE, &USER_REF),
        (&JOINABLE_CALL, &USER_REF),
        (&VISITOR, &VISITOR_EMAIL),
        (&VISITOR, &VISITOR_PHONE),
        (&VISITOR, &LAST_CHAT),
        (&CONTACT, &CONTACT_CHANNEL_TABLE),
        (&CONTACT, &CONTACT_VISITOR),
        (&CONTACT, &OMNICHANNEL_SOURCE),
        (&CONTACT, &VISITOR_EMAIL),
        (&CONTACT, &VISITOR_PHONE),
        (&CONTACT, &LAST_CHAT),
        (&CONTACT_CHANNEL, &OMNICHANNEL_SOURCE),
        (&LIVECHAT_AGENT, &EMAIL),
        (&TEAM, &USER_REF),
        (&RAW_USER_WITHOUT_KEY, &RAW_E2E),
        (&REPORT_USER, &EMAIL),
        (&REPORTED_MESSAGES_ROW, &REPORT_ROOM),
        (&USER_REPORTS_ROW, &REPORT_USER_ENTRY),
        (&USER_REPORTS_ROW, &EMAIL),
        (&REPORTED_MESSAGE, &REPORT_ROOM),
        (&REPORTED_MESSAGE, &MESSAGE_TABLE),
        (&MODERATION_REPORT, &REPORT_USER_ENTRY),
        (&MODERATION_REPORT, &REPORT_ROOM),
        (&MODERATION_REPORT, &MESSAGE_TABLE),
        (&FILE_ITEM, &USER_REF),
    ]);
    for (p, t) in pairs {
        assert!(
            p.tables().iter().any(|r| std::ptr::eq(*r, t)),
            "{} no longer reaches {}",
            p.name,
            t.name
        );
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// The `pub static` of `rules.rs` that holds the table named `name`
/// (`<the static of NAME>` when the text has none).
fn table_static(name: &str) -> String {
    let text = std::fs::read_to_string(crate_src("rocketchat").join("bound").join("rules.rs"))
        .unwrap_or_default();
    let mut last = None;
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("pub static ") {
            last = rest.split(':').next().map(str::to_owned);
        }
        if line.trim() == format!("name: \"{name}\",")
            && let Some(s) = last.take()
        {
            return s;
        }
    }
    format!("<the static of {name}>")
}

/// Guard 1c: `bounded_common::profiles` lists every `pub static …: Profile`
/// of `src/bound/rules.rs`, each once, under its own name, with a model the
/// profile's top table names.
#[test]
fn every_profile_is_listed() {
    let rules = Source::read(&crate_src("rocketchat").join("bound").join("rules.rs"));
    let mut defined = Vec::new();
    for item in &rules.file.items {
        if let syn::Item::Static(s) = item
            && type_last(&s.ty).as_deref() == Some("Profile")
        {
            defined.push(s.ident.to_string());
        }
    }
    let listed: Vec<&str> = profiles().iter().map(|p| p.name).collect();
    let mut errors = Vec::new();
    for d in &defined {
        if !listed.contains(&d.as_str()) {
            errors.push(format!(
                "the profile {d} of crates/rocketchat/src/bound/rules.rs is not in profiles() of \
                 crates/rocketchat/tests/bounded_common/mod.rs: add `{d} => <its model>,` there \
                 (every guard that walks the profiles reads that list)"
            ));
        }
    }
    for p in profiles() {
        if !defined.iter().any(|d| d == p.name) {
            errors.push(format!(
                "profiles() lists {} but rules.rs defines no `pub static {}: Profile`",
                p.name, p.name
            ));
        }
        if p.profile.name != p.name || !std::ptr::eq(p.table, p.profile.table) {
            errors.push(format!("{}: its name is {}", p.name, p.profile.name));
        }
        if short(p.model) != p.table.model {
            errors.push(format!(
                "{}: listed with the model {} but its table {} names {}",
                p.name, p.model, p.table.name, p.table.model
            ));
        }
        if listed.iter().filter(|l| **l == p.name).count() > 1 {
            errors.push(format!("profiles() lists {} twice", p.name));
        }
    }
    assert!(defined.len() > 30, "{defined:?}");
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// Models read by hand, not through `Deserialize`.
const HAND_READ_MODELS: &[(&str, &str)] = &[(
    "DecryptedMessage",
    "src/e2e/payload.rs DecryptedMessage::from_value reads PLAINTEXT by hand",
)];

/// Guard 1d: every table's `model` names exactly one `Deserialize` type of
/// `crates/rocketchat/src`.
#[test]
fn every_model_names_one_type() {
    let scan = scan();
    let mut errors = Vec::new();
    let mut models: BTreeSet<&str> = BTreeSet::new();
    for t in reached_tables() {
        models.insert(t.model);
    }
    for m in models {
        let defs: BTreeSet<&str> = scan
            .types
            .iter()
            .filter(|t| t.name == m && t.file.starts_with(ROCKETCHAT_SRC))
            .map(|t| t.file.as_str())
            .collect();
        let de = scan.is_deserialize_in_rocketchat(m);
        if let Some((_, why)) = HAND_READ_MODELS.iter().find(|(n, _)| *n == m) {
            if defs.len() != 1 {
                errors.push(format!("{m} ({why}): {} definitions", defs.len()));
            }
            continue;
        }
        if defs.len() != 1 || !de {
            errors.push(format!(
                "the model {m} of a table names {} types of crates/rocketchat/src ({}), {} with \
                 Deserialize: a table's model must be one Deserialize type (rename the type, \
                 or the table's `model`)",
                defs.len(),
                defs.into_iter().collect::<Vec<_>>().join(", "),
                if de { "one" } else { "none" }
            ));
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// Guard 1e: `Class::Exempt` only on [`EXEMPT_RULES`].
#[test]
fn exempt_only_where_listed() {
    let mut seen = BTreeSet::new();
    for t in reached_tables() {
        for r in t.rules {
            if matches!(r.class, Class::Exempt) {
                let listed = EXEMPT_RULES
                    .iter()
                    .any(|(tn, k, _)| *tn == t.name && *k == r.key);
                assert!(
                    listed,
                    "{}.{} is Class::Exempt: exempt values are kept unbounded (design §3.4: only \
                     values an editor sends back whole). Give it a class that bounds it, or add \
                     it to EXEMPT_RULES in crates/rocketchat/tests/bounded_fields.rs with the \
                     reason",
                    t.name, r.key
                );
                seen.insert((t.name, r.key));
            }
        }
    }
    for (t, k, _) in EXEMPT_RULES {
        assert!(
            seen.contains(&(*t, *k)),
            "EXEMPT_RULES lists {t}.{k}, which is not Class::Exempt (or not reached): remove it"
        );
    }
}

/// Guard 1f: no raw value at the top of a profile is kept whatever its weight
/// (`Short::Keep`): the budget decides it, or its own weight cap does. The one
/// raw value kept apart from the budget is `preferences` inside USER
/// `settings` (design §3.3.1), which is not at the top.
#[test]
fn no_raw_value_is_kept_at_any_weight() {
    for p in profiles() {
        for r in p.table.rules.iter().filter(|r| !r.omit) {
            if matches!(r.class, Class::Value | Class::Exempt) {
                assert!(
                    r.short != Short::Keep,
                    "{}.{}: a raw value at the top of a profile is Short::Keep, so no budget \
                     bounds it: give it Short::Drop or Short::Capped (design §3.3.4)",
                    p.name,
                    r.key
                );
            }
        }
    }
}

// ===== the source scan =====

/// `crates/rocketchat/src/` as the scan names files.
const ROCKETCHAT_SRC: &str = "crates/rocketchat/src/";

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn crate_src(name: &str) -> PathBuf {
    workspace().join("crates").join(name).join("src")
}

/// One file's text, kept for the messages' line numbers.
struct Text {
    rel: String,
    text: String,
}

impl Text {
    /// The first line holding `needle` (1-based), for messages.
    fn line_of(&self, needle: &str) -> usize {
        self.text
            .lines()
            .position(|l| l.contains(needle))
            .map_or(0, |i| i + 1)
    }

    /// The line of a function: `fn name` after the first `impl` line that
    /// names its owner.
    fn line_of_fn(&self, f: &FnDef) -> usize {
        let lines: Vec<&str> = self.text.lines().collect();
        let from = f.owner.as_ref().map_or(0, |o| {
            lines
                .iter()
                .position(|l| {
                    l.trim_start().starts_with("impl")
                        && (l.contains(&format!(" {o} "))
                            || l.contains(&format!(" {o}<"))
                            || l.contains(&format!(" {o}{{")))
                })
                .unwrap_or(0)
        });
        let pat = format!("fn {}", f.name);
        lines[from..]
            .iter()
            .position(|l| {
                l.contains(&pat) && l[l.find(&pat).unwrap() + pat.len()..].starts_with(['(', '<'])
            })
            .map_or(0, |i| from + i + 1)
    }
}

/// One parsed file.
struct Source {
    /// From the workspace root, `/`-separated on every system.
    rel: String,
    text: String,
    file: syn::File,
}

impl Source {
    fn read(path: &Path) -> Source {
        let text = std::fs::read_to_string(path).unwrap();
        let file = syn::parse_file(&text)
            .unwrap_or_else(|e| panic!("the guard cannot parse {}: {e}", path.display()));
        let rel = path
            .strip_prefix(workspace())
            .unwrap()
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        Source { rel, text, file }
    }
}

/// Every `.rs` file under `dir`, sorted.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// A token of an attribute or a macro, groups flattened.
#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Punct(char),
    Lit(String),
    Open(char),
    Close,
}

fn flatten(mut c: syn::buffer::Cursor<'_>, out: &mut Vec<Tok>) {
    while !c.eof() {
        if let Some((inner, delim, _, next)) = c.any_group() {
            let d = match format!("{delim:?}").as_str() {
                "Parenthesis" => '(',
                "Brace" => '{',
                "Bracket" => '[',
                _ => ' ',
            };
            out.push(Tok::Open(d));
            flatten(inner, out);
            out.push(Tok::Close);
            c = next;
        } else if let Some((i, next)) = c.ident() {
            out.push(Tok::Ident(i.to_string()));
            c = next;
        } else if let Some((p, next)) = c.punct() {
            out.push(Tok::Punct(p.as_char()));
            c = next;
        } else if let Some((l, next)) = c.literal() {
            out.push(Tok::Lit(l.to_string()));
            c = next;
        } else if let Some((_, next)) = c.lifetime() {
            c = next;
        } else {
            break;
        }
    }
}

macro_rules! toks {
    ($ts:expr) => {{
        let buf = syn::buffer::TokenBuffer::new2($ts.clone());
        let mut out = Vec::new();
        flatten(buf.begin(), &mut out);
        out
    }};
}

fn attr_toks(a: &syn::Attribute) -> Vec<Tok> {
    match &a.meta {
        syn::Meta::List(l) => toks!(l.tokens),
        _ => Vec::new(),
    }
}

/// `#[cfg(test)]` or `#[cfg(all(test, …))]`, or a test function.
fn test_only(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        let last = a.path().segments.last().map(|s| s.ident.to_string());
        if last.as_deref() == Some("test") {
            return true;
        }
        if !a.path().is_ident("cfg") {
            return false;
        }
        let t = attr_toks(a);
        let test = Tok::Ident("test".into());
        if t == [test.clone()] {
            return true;
        }
        if t.first() == Some(&Tok::Ident("all".into())) {
            // `all(` … `)`: a top-level `test` among its items.
            let mut depth = 0;
            for (i, x) in t.iter().enumerate() {
                match x {
                    Tok::Open(_) => depth += 1,
                    Tok::Close => depth -= 1,
                    Tok::Ident(s) if s == "test" && depth == 1 => {
                        let prev = &t[i - 1];
                        let next = t.get(i + 1);
                        let alone = matches!(prev, Tok::Open(_) | Tok::Punct(','))
                            && matches!(next, Some(Tok::Close) | Some(Tok::Punct(',')));
                        if alone {
                            return true;
                        }
                    }
                    _ => {}
                }
            }
        }
        false
    })
}

/// The last segment of a type path (`Option<Box<Message>>` → `Option`).
fn type_last(t: &syn::Type) -> Option<String> {
    match t {
        syn::Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()),
        syn::Type::Reference(r) => type_last(&r.elem),
        syn::Type::Group(g) => type_last(&g.elem),
        syn::Type::Paren(p) => type_last(&p.elem),
        _ => None,
    }
}

/// Every path segment named in a type (generic arguments included).
fn type_idents(t: &syn::Type) -> BTreeSet<String> {
    struct V(BTreeSet<String>);
    impl<'ast> Visit<'ast> for V {
        fn visit_path_segment(&mut self, s: &'ast syn::PathSegment) {
            self.0.insert(s.ident.to_string());
            syn::visit::visit_path_segment(self, s);
        }
    }
    let mut v = V(BTreeSet::new());
    v.visit_type(t);
    v.0
}

/// One field of a scanned type, as serde reads it.
#[derive(Debug, Clone)]
struct Field {
    /// The Rust name (`Variant.field` in an enum; the index of a tuple field).
    name: String,
    types: BTreeSet<String>,
    /// `deserialize_with` or `with`.
    with: Option<String>,
    flatten: bool,
    /// `skip` or `skip_deserializing`: serde does not read it.
    skipped: bool,
}

fn serde_args(attrs: &[syn::Attribute]) -> (BTreeMap<String, String>, BTreeSet<String>) {
    let mut kv = BTreeMap::new();
    let mut flags = BTreeSet::new();
    for a in attrs.iter().filter(|a| a.path().is_ident("serde")) {
        let t = attr_toks(a);
        let mut depth = 0;
        for (i, x) in t.iter().enumerate() {
            match x {
                Tok::Open(_) => depth += 1,
                Tok::Close => depth -= 1,
                Tok::Ident(k) if depth == 0 => {
                    if t.get(i + 1) == Some(&Tok::Punct('='))
                        && let Some(Tok::Lit(v)) = t.get(i + 2)
                    {
                        kv.insert(k.clone(), v.trim_matches('"').to_owned());
                    } else {
                        flags.insert(k.clone());
                    }
                }
                _ => {}
            }
        }
    }
    (kv, flags)
}

fn fields_of(fields: &syn::Fields, prefix: &str, out: &mut Vec<Field>) {
    for (i, f) in fields.iter().enumerate() {
        let (kv, flags) = serde_args(&f.attrs);
        let name = f
            .ident
            .as_ref()
            .map_or_else(|| i.to_string(), |n| n.to_string());
        out.push(Field {
            name: format!("{prefix}{name}"),
            types: type_idents(&f.ty),
            with: kv
                .get("deserialize_with")
                .or_else(|| kv.get("with"))
                .cloned(),
            flatten: flags.contains("flatten"),
            skipped: flags.contains("skip") || flags.contains("skip_deserializing"),
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Struct,
    Enum,
    Alias,
}

/// A scanned struct, enum or type alias.
#[derive(Debug, Clone)]
struct TypeDef {
    file: String,
    name: String,
    kind: Kind,
    /// `#[derive(Deserialize)]` (any spelling the scan knows).
    derives: bool,
    /// An enum whose variants hold no data.
    unit_only: bool,
    fields: Vec<Field>,
}

/// How a type implements `Deserialize` by other means than a derive.
#[derive(Debug, Clone)]
struct DeImpl {
    file: String,
    name: String,
    /// `impl`, `gated_serde!` or `gated_model!`.
    how: &'static str,
}

/// One function, with what it names.
#[derive(Debug, Clone, Default)]
struct FnDef {
    file: String,
    /// The `impl`'s self type (or the trait of a default method).
    owner: Option<String>,
    name: String,
    /// Declared `pub` (not `pub(crate)`).
    public: bool,
    ret: BTreeSet<String>,
    /// Method and function names called (last segment): call expressions,
    /// method calls, and inside a macro's tokens an ident directly followed
    /// by a parenthesised group (after an optional turbofish), see
    /// [`Scanner::macro_tokens`].
    calls: BTreeSet<String>,
    /// The paths of the calls, `::`-joined (`ListSlot::new`, `record::history_slots`).
    call_paths: BTreeSet<String>,
    /// Every path, `::`-joined (`Weigh::new`), also from macro tokens.
    paths: BTreeSet<String>,
    idents: BTreeSet<String>,
    /// Struct literals by their last segment (`Self` kept as `Self`).
    literals: BTreeSet<String>,
    /// Assigned fields (`x.frame_reader = …`).
    assigns: BTreeSet<String>,
    /// Calls that may read a body whole (guard 3b), each as `.get("endpoint")`
    /// or the helper's path.
    readers: Vec<String>,
    /// DDP method calls (`Session::call`, `DdpClient::call`): any method call
    /// named `call` with two arguments, whatever its receiver (no other
    /// `call` of the tree takes two; guard 3b, outside `session/` and
    /// `meteor-ddp`).
    ddp_readers: Vec<String>,
    /// Whole-body reads judged without evidence, for `src/rest/` (whose
    /// receiver is `self`): a [`READERS`] name with its argument count
    /// (`send` on a receiver named `self`, `rest` or `client`), the same as
    /// a path call of `Self` or `RestClient` (one argument more), and a slot
    /// helper called with no record slot among its arguments.
    rest_reads: Vec<String>,
    /// Each slot helper call ([`SLOT_HELPERS`]): the record slots among its
    /// arguments (a constructor of [`RECORD_SLOTS`], or a local bound to one).
    slot_calls: Vec<BTreeSet<String>>,
    /// Locals bound to a record slot, with the slots they hold.
    slot_vars: BTreeMap<String, BTreeSet<String>>,
    /// Whole-body reads whose answer is dropped (`let _: Value = …`,
    /// `….map(|_| …)`, an untyped read as a statement or bound by `let _ =`),
    /// each as its reader call.
    drops: Vec<String>,
    /// Whole-body reads that go nowhere typed ([`untyped_reads`]).
    untyped: Vec<(String, Untyped)>,
    /// Generic over what it returns: a type parameter of the function in its
    /// return type, or a `Deserialize`/`DeserializeOwned` bound.
    generic_ret: bool,
}

impl FnDef {
    fn id(&self) -> String {
        match &self.owner {
            Some(o) => format!("{o}::{}", self.name),
            None => self.name.clone(),
        }
    }
}

/// An ident outside any function, or a `use` that renames or reaches into it.
#[derive(Debug, Clone)]
struct Mentioned {
    file: String,
    ident: String,
    /// Where: the item, or `use`.
    at: String,
}

/// A macro whose tokens name `Deserialize`.
#[derive(Debug, Clone)]
struct HiddenMacro {
    file: String,
    name: String,
}

#[derive(Default)]
struct Scan {
    sources: Vec<Text>,
    types: Vec<TypeDef>,
    impls: Vec<DeImpl>,
    fns: Vec<FnDef>,
    mentions: Vec<Mentioned>,
    hidden: Vec<HiddenMacro>,
    /// Test-only files and folders that were skipped (for the stale checks).
    skipped: BTreeSet<String>,
    /// Hand-written `impl Record for T`: `(file, T)`.
    record_impls: Vec<(String, String)>,
    /// `macro_rules!` whose body implements `Record`, and whether that body
    /// calls `gated(`.
    record_macros: BTreeMap<String, bool>,
    /// Item-level macro calls: `(file, macro, tokens)`.
    item_macros: Vec<(String, String, Vec<Tok>)>,
}

/// Idents watched outside functions and in `use` trees.
const WATCHED: &[&str] = &["DdpConfig", "DdpClient", "CallError", "Weigh", "value_of"];

/// Whole-body readers of `RestClient` and their argument counts.
const READERS: &[(&str, usize)] = &[
    ("get", 2),
    ("get_with", 3),
    ("get_by_status", 2),
    ("post", 2),
    ("post_with", 3),
    ("put_with", 3),
    ("delete", 2),
    ("delete_with", 3),
    ("send", 1),
    ("method_call", 2),
    ("method_call_anon", 2),
    ("method_call_raw", 3),
    // rest/apps.rs: `/api/{path}` (the apps engine), private to rest/.
    ("apps_get", 2),
    ("apps_send", 3),
];

struct Scanner<'a> {
    file: &'a str,
    /// Names that mean `Deserialize` in this file.
    de: BTreeSet<String>,
    lenient_in_file: bool,
    owner: Vec<Option<String>>,
    current: Vec<FnDef>,
    item: Vec<String>,
    out: &'a mut Scan,
    /// The `macro_rules!` being defined.
    defining: Option<String>,
}

fn path_string(p: &syn::Path) -> String {
    p.segments
        .iter()
        .map(|s| s.ident.to_string())
        .collect::<Vec<_>>()
        .join("::")
}

fn derives_de(attrs: &[syn::Attribute], de: &BTreeSet<String>) -> bool {
    attrs.iter().any(|a| {
        (a.path().is_ident("derive") || a.path().is_ident("cfg_attr"))
            && attr_toks(a)
                .iter()
                .any(|t| matches!(t, Tok::Ident(i) if de.contains(i)))
    })
}

impl Scanner<'_> {
    fn add_type(
        &mut self,
        name: String,
        kind: Kind,
        derives: bool,
        unit_only: bool,
        fields: Vec<Field>,
    ) {
        self.out.types.push(TypeDef {
            file: self.file.to_owned(),
            name,
            kind,
            derives,
            unit_only,
            fields,
        });
    }

    fn ident_seen(&mut self, i: &str) {
        if let Some(f) = self.current.last_mut() {
            f.idents.insert(i.to_owned());
        } else if WATCHED.contains(&i) {
            let at = self.item.last().cloned().unwrap_or_default();
            self.out.mentions.push(Mentioned {
                file: self.file.to_owned(),
                ident: i.to_owned(),
                at,
            });
        }
    }

    fn enter_fn(&mut self, public: bool, sig: &syn::Signature) {
        let owner = self.owner.last().cloned().unwrap_or_default();
        let ret = match &sig.output {
            syn::ReturnType::Type(_, t) => type_idents(t),
            syn::ReturnType::Default => BTreeSet::new(),
        };
        self.current.push(FnDef {
            file: self.file.to_owned(),
            owner,
            name: sig.ident.to_string(),
            public,
            generic_ret: generic_return(sig),
            ret,
            ..FnDef::default()
        });
    }

    /// The untyped whole-body reads of the function just entered; those
    /// that drop their answer are among its `drops`.
    fn body(&mut self, b: &syn::Block) {
        let f = self.current.last_mut().unwrap();
        f.untyped = untyped_reads(b);
        f.drops.extend(
            f.untyped
                .iter()
                .filter(|(_, u)| *u != Untyped::Other)
                .map(|(t, _)| t.clone()),
        );
    }

    fn leave_fn(&mut self) {
        let f = self.current.pop().unwrap();
        self.out.fns.push(f);
    }

    fn use_tree(&mut self, t: &syn::UseTree) {
        match t {
            syn::UseTree::Path(p) => {
                let i = p.ident.to_string();
                if WATCHED.contains(&i.as_str()) {
                    self.out.mentions.push(Mentioned {
                        file: self.file.to_owned(),
                        ident: i,
                        at: "use (reaching into it)".into(),
                    });
                }
                self.use_tree(&p.tree);
            }
            syn::UseTree::Rename(r) => {
                let i = r.ident.to_string();
                if i == "Deserialize" {
                    self.de.insert(r.rename.to_string());
                }
                if WATCHED.contains(&i.as_str()) {
                    self.out.mentions.push(Mentioned {
                        file: self.file.to_owned(),
                        ident: i,
                        at: format!("use (renamed to {})", r.rename),
                    });
                }
            }
            syn::UseTree::Group(g) => {
                for t in &g.items {
                    self.use_tree(t);
                }
            }
            syn::UseTree::Name(_) | syn::UseTree::Glob(_) => {}
        }
    }

    /// The idents, calls and paths of a macro's tokens (`syn` does not parse
    /// them). A call is an ident directly followed by a parenthesised group,
    /// after an optional turbofish, with or without a leading `.` or `::`:
    /// the same detector for guard 3a (what a function calls) and 3b (a
    /// whole-body reader, judged as outside macros by its argument count and
    /// its evidence, [`tok_reader_evidence`]).
    fn macro_tokens(&mut self, t: &[Tok]) {
        let lenient_in_file = self.lenient_in_file;
        for (i, x) in t.iter().enumerate() {
            let Tok::Ident(s) = x else {
                continue;
            };
            self.ident_seen(s);
            let Some(f) = self.current.last_mut() else {
                continue;
            };
            if t.get(i + 1) == Some(&Tok::Punct(':'))
                && t.get(i + 2) == Some(&Tok::Punct(':'))
                && let Some(Tok::Ident(n)) = t.get(i + 3)
            {
                f.paths.insert(format!("{s}::{n}"));
            }
            if t.get(i + 1) == Some(&Tok::Open('{')) {
                f.literals.insert(s.clone());
            }
            let Some((open, close, turbofish)) = tok_call(t, i) else {
                continue;
            };
            f.calls.insert(s.clone());
            let path = if i >= 3
                && t[i - 1] == Tok::Punct(':')
                && t[i - 2] == Tok::Punct(':')
                && let Tok::Ident(p) = &t[i - 3]
            {
                format!("{p}::{s}")
            } else {
                s.clone()
            };
            f.call_paths.insert(path.clone());
            let args = tok_args(&t[open + 1..close]);
            let dot = t.get(i.wrapping_sub(1)) == Some(&Tok::Punct('.'));
            // `Self::get(self, …)`, `RestClient::get(&rest, …)`: the receiver
            // is the first argument.
            let prefix = path.split_once("::").map(|(p, _)| p);
            if let Some((_, n)) = READERS.iter().find(|(r, _)| r == s) {
                if dot && args.len() == *n && (turbofish || tok_reader_evidence(t, i, s, &args)) {
                    f.readers.push(format!(".{s}({})", tok_first_text(&args)));
                }
                if dot
                    && args.len() == *n
                    && (s != "send" || tok_receiver_names(t, i).iter().any(|r| rest_receiver(r)))
                {
                    f.rest_reads
                        .push(format!(".{s}({})", tok_first_text(&args)));
                }
                if args.len() == *n + 1 && matches!(prefix, Some("Self" | "RestClient")) {
                    f.rest_reads
                        .push(format!("{path}({})", tok_first_text(&args[1..])));
                    if prefix == Some("RestClient") {
                        f.readers
                            .push(format!("{path}({})", tok_first_text(&args[1..])));
                    }
                }
            }
            if SLOT_HELPERS.contains(&s.as_str()) && (dot || prefix.is_some()) {
                let mut slots = BTreeSet::new();
                for x in &t[open + 1..close] {
                    if let Tok::Ident(n) = x {
                        if RECORD_SLOTS.contains(&n.as_str()) || n == "RootSlot" {
                            slots.insert(n.clone());
                        }
                        if let Some(v) = f.slot_vars.get(n) {
                            slots.extend(v.iter().cloned());
                        }
                    }
                }
                slot_call(f, s, slots);
            }
            if s == "call" && dot && args.len() == 2 {
                f.ddp_readers
                    .push(format!(".call({})", tok_first_text(&args)));
            }
            if (s == "counted" || s == "vec_from_value")
                && (path.starts_with("lenient::") || lenient_in_file)
            {
                f.readers.push(path);
            }
        }
    }
}

/// A call at `t[i]` in a macro's tokens: the indexes of its `(` and `)` and
/// whether a turbofish (`::<…>`) stands between the ident and the group.
fn tok_call(t: &[Tok], i: usize) -> Option<(usize, usize, bool)> {
    let mut j = i + 1;
    let mut turbofish = false;
    if t.get(j) == Some(&Tok::Punct(':'))
        && t.get(j + 1) == Some(&Tok::Punct(':'))
        && t.get(j + 2) == Some(&Tok::Punct('<'))
    {
        let mut depth = 0i32;
        j += 2;
        while j < t.len() {
            match t[j] {
                Tok::Punct('<') => depth += 1,
                Tok::Punct('>') if t.get(j.wrapping_sub(1)) != Some(&Tok::Punct('-')) => {
                    depth -= 1;
                }
                _ => {}
            }
            j += 1;
            if depth == 0 {
                break;
            }
        }
        turbofish = true;
    }
    if t.get(j) != Some(&Tok::Open('(')) {
        return None;
    }
    let close = tok_close(t, j)?;
    Some((j, close, turbofish))
}

/// The index of the `Close` that ends the group opened at `open`.
fn tok_close(t: &[Tok], open: usize) -> Option<usize> {
    let mut depth = 0;
    for (k, x) in t.iter().enumerate().skip(open) {
        match x {
            Tok::Open(_) => depth += 1,
            Tok::Close => {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
    }
    None
}

/// The index of the `Open` of the group that ends at `close`.
fn tok_open(t: &[Tok], close: usize) -> Option<usize> {
    let mut depth = 0;
    for k in (0..=close).rev() {
        match t[k] {
            Tok::Close => depth += 1,
            Tok::Open(_) => {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
    }
    None
}

/// A call group's arguments, split at its top-level commas.
fn tok_args(t: &[Tok]) -> Vec<&[Tok]> {
    let mut out = Vec::new();
    let mut depth = 0;
    let mut from = 0;
    for (k, x) in t.iter().enumerate() {
        match x {
            Tok::Open(_) => depth += 1,
            Tok::Close => depth -= 1,
            Tok::Punct(',') if depth == 0 => {
                out.push(&t[from..k]);
                from = k + 1;
            }
            _ => {}
        }
    }
    if from < t.len() {
        out.push(&t[from..]);
    }
    out
}

/// [`reader_evidence`] for a method call inside a macro's tokens: a receiver
/// chain with a name holding `rest` or `client`, or an endpoint string or a
/// `format!` as the first argument, or (`send`) a request built in it.
fn tok_reader_evidence(t: &[Tok], i: usize, method: &str, args: &[&[Tok]]) -> bool {
    if tok_receiver_names(t, i)
        .iter()
        .any(|n| n.contains("rest") || n.contains("client"))
    {
        return true;
    }
    let Some(first) = args.first() else {
        return false;
    };
    if method == "send" {
        return first
            .iter()
            .any(|x| matches!(x, Tok::Ident(n) if n.contains("request") || n == "authed"));
    }
    let first: Vec<&Tok> = first.iter().filter(|x| **x != Tok::Punct('&')).collect();
    match first.as_slice() {
        [Tok::Lit(l), ..] => {
            l.starts_with('"') && (l.contains('.') || l.contains(':') || l.contains('/'))
        }
        [Tok::Ident(m), Tok::Punct('!'), ..] => m == "format",
        _ => false,
    }
}

/// The names along the receiver chain of a method call at `t[i]` in a
/// macro's tokens, lowercased (`self.rest.client().get(` → client, rest, self).
fn tok_receiver_names(t: &[Tok], i: usize) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut p = i;
    while p >= 2 && t[p - 1] == Tok::Punct('.') {
        let mut q = p - 2;
        if t[q] == Tok::Close {
            match tok_open(t, q) {
                Some(o) if o > 0 => q = o - 1,
                _ => break,
            }
        }
        let Tok::Ident(n) = &t[q] else {
            break;
        };
        out.insert(n.to_lowercase());
        p = q;
    }
    out
}

/// A receiver of a `RestClient` inside `src/rest/` (`self.send(…)`), for
/// `send`, whose one argument is also a channel's.
fn rest_receiver(n: &str) -> bool {
    n == "self" || n.contains("rest") || n.contains("client")
}

/// Records a slot helper call with the record slots among its arguments; one
/// with none (or a `RootSlot` alone, which gives the raw body) reads whole.
fn slot_call(f: &mut FnDef, helper: &str, slots: BTreeSet<String>) {
    if !slots.iter().any(|s| RECORD_SLOTS.contains(&s.as_str())) {
        f.rest_reads.push(format!("{helper} without a record slot"));
    }
    f.slot_calls.push(slots);
}

/// The first argument of a call in a macro, for messages.
fn tok_first_text(args: &[&[Tok]]) -> String {
    match args
        .first()
        .and_then(|a| a.iter().find(|x| !matches!(x, Tok::Punct('&'))))
    {
        Some(Tok::Lit(l)) => l.clone(),
        Some(Tok::Ident(m)) if m == "format" => "format!(…)".to_owned(),
        _ => "…".to_owned(),
    }
}

impl<'ast> Visit<'ast> for Scanner<'_> {
    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        if test_only(&m.attrs) {
            return;
        }
        syn::visit::visit_item_mod(self, m);
    }

    fn visit_item_use(&mut self, u: &'ast syn::ItemUse) {
        if test_only(&u.attrs) {
            return;
        }
        self.use_tree(&u.tree);
    }

    fn visit_item_struct(&mut self, s: &'ast syn::ItemStruct) {
        if test_only(&s.attrs) {
            return;
        }
        let mut fields = Vec::new();
        fields_of(&s.fields, "", &mut fields);
        let (kv, _) = serde_args(&s.attrs);
        for k in ["from", "try_from"] {
            if let Some(v) = kv.get(k) {
                fields.push(Field {
                    name: format!("#[serde({k})]"),
                    types: v.split("::").map(str::to_owned).collect(),
                    with: None,
                    flatten: false,
                    skipped: false,
                });
            }
        }
        let derives = derives_de(&s.attrs, &self.de);
        self.add_type(s.ident.to_string(), Kind::Struct, derives, false, fields);
        self.item.push(format!("struct {}", s.ident));
        syn::visit::visit_item_struct(self, s);
        self.item.pop();
    }

    fn visit_item_enum(&mut self, e: &'ast syn::ItemEnum) {
        if test_only(&e.attrs) {
            return;
        }
        let mut fields = Vec::new();
        let mut unit_only = true;
        for v in &e.variants {
            if !matches!(v.fields, syn::Fields::Unit) {
                unit_only = false;
            }
            fields_of(&v.fields, &format!("{}.", v.ident), &mut fields);
        }
        let derives = derives_de(&e.attrs, &self.de);
        self.add_type(e.ident.to_string(), Kind::Enum, derives, unit_only, fields);
        self.item.push(format!("enum {}", e.ident));
        syn::visit::visit_item_enum(self, e);
        self.item.pop();
    }

    fn visit_item_type(&mut self, t: &'ast syn::ItemType) {
        if test_only(&t.attrs) {
            return;
        }
        let field = Field {
            name: "=".into(),
            types: type_idents(&t.ty),
            with: None,
            flatten: false,
            skipped: false,
        };
        self.add_type(t.ident.to_string(), Kind::Alias, false, false, vec![field]);
        self.item.push(format!("type {}", t.ident));
        syn::visit::visit_item_type(self, t);
        self.item.pop();
    }

    fn visit_item_const(&mut self, c: &'ast syn::ItemConst) {
        if test_only(&c.attrs) {
            return;
        }
        self.item.push(format!("const {}", c.ident));
        syn::visit::visit_item_const(self, c);
        self.item.pop();
    }

    fn visit_item_static(&mut self, s: &'ast syn::ItemStatic) {
        if test_only(&s.attrs) {
            return;
        }
        self.item.push(format!("static {}", s.ident));
        syn::visit::visit_item_static(self, s);
        self.item.pop();
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        if test_only(&i.attrs) {
            return;
        }
        let ty = type_last(&i.self_ty);
        let tr = i
            .trait_
            .as_ref()
            .and_then(|(_, p, _)| p.segments.last().map(|s| s.ident.to_string()));
        if let (Some(ty), Some(tr)) = (&ty, &tr)
            && self.de.contains(tr)
        {
            self.out.impls.push(DeImpl {
                file: self.file.to_owned(),
                name: ty.clone(),
                how: "impl",
            });
        }
        if let (Some(ty), Some("Record")) = (&ty, tr.as_deref()) {
            self.out
                .record_impls
                .push((self.file.to_owned(), ty.clone()));
        }
        self.item
            .push(format!("impl {}", ty.clone().unwrap_or_default()));
        self.owner.push(ty);
        syn::visit::visit_item_impl(self, i);
        self.owner.pop();
        self.item.pop();
    }

    fn visit_item_trait(&mut self, t: &'ast syn::ItemTrait) {
        if test_only(&t.attrs) {
            return;
        }
        self.owner.push(Some(t.ident.to_string()));
        syn::visit::visit_item_trait(self, t);
        self.owner.pop();
    }

    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        if test_only(&f.attrs) {
            return;
        }
        // A free function is nobody's method, even inside an impl's method.
        self.owner.push(None);
        let public = matches!(f.vis, syn::Visibility::Public(_));
        self.enter_fn(public, &f.sig);
        self.body(&f.block);
        syn::visit::visit_item_fn(self, f);
        self.leave_fn();
        self.owner.pop();
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        if test_only(&f.attrs) {
            return;
        }
        let public = matches!(f.vis, syn::Visibility::Public(_));
        self.enter_fn(public, &f.sig);
        self.body(&f.block);
        syn::visit::visit_impl_item_fn(self, f);
        self.leave_fn();
    }

    fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
        if test_only(&f.attrs) {
            return;
        }
        self.enter_fn(false, &f.sig);
        syn::visit::visit_trait_item_fn(self, f);
        self.leave_fn();
    }

    fn visit_item_macro(&mut self, m: &'ast syn::ItemMacro) {
        if test_only(&m.attrs) {
            return;
        }
        self.defining = m.ident.as_ref().map(ToString::to_string);
        let t = toks!(m.mac.tokens);
        match &m.ident {
            // `macro_rules! x { … impl Record for $t { … } … }`
            Some(name) => {
                let implements = t.windows(2).any(|w| {
                    w[0] == Tok::Ident("Record".into()) && w[1] == Tok::Ident("for".into())
                });
                if implements {
                    let gate = (0..t.len())
                        .any(|i| t[i] == Tok::Ident("gated".into()) && tok_call(&t, i).is_some());
                    self.out.record_macros.insert(name.to_string(), gate);
                }
            }
            None => {
                let name = m
                    .mac
                    .path
                    .segments
                    .last()
                    .map(|s| s.ident.to_string())
                    .unwrap_or_default();
                self.out.item_macros.push((self.file.to_owned(), name, t));
            }
        }
        syn::visit::visit_item_macro(self, m);
        self.defining = None;
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        let name = m
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default();
        let t = toks!(m.tokens);
        if name == "gated_serde" || name == "gated_model" {
            // `gated_serde!(Type, PROFILE)`: the type is the first argument.
            let ty = t
                .iter()
                .take_while(|x| **x != Tok::Punct(','))
                .filter_map(|x| match x {
                    Tok::Ident(i) => Some(i.clone()),
                    _ => None,
                })
                .last();
            if let Some(ty) = ty {
                self.out.impls.push(DeImpl {
                    file: self.file.to_owned(),
                    name: ty,
                    how: if name == "gated_serde" {
                        "gated_serde!"
                    } else {
                        "gated_model!"
                    },
                });
            }
        } else if t
            .iter()
            .any(|x| matches!(x, Tok::Ident(i) if i == "Deserialize" || self.de.contains(i)))
        {
            let def = self.defining.clone();
            let known_def = self.file == "crates/rocketchat/src/models/mod.rs"
                && matches!(def.as_deref(), Some("gated_serde" | "gated_model"));
            if !known_def {
                self.out.hidden.push(HiddenMacro {
                    file: self.file.to_owned(),
                    name: def.unwrap_or(name),
                });
            }
        }
        self.macro_tokens(&t);
        syn::visit::visit_macro(self, m);
    }

    fn visit_expr_method_call(&mut self, e: &'ast syn::ExprMethodCall) {
        let name = e.method.to_string();
        if let Some(f) = self.current.last_mut() {
            f.calls.insert(name.clone());
            if let Some((_, n)) = READERS.iter().find(|(r, _)| *r == name)
                && e.args.len() == *n
                && reader_evidence(e)
            {
                f.readers.push(format!(".{name}({})", first_arg_text(e)));
            }
            if let Some(r) = rest_read_of_method(e) {
                f.rest_reads.push(r);
            }
            if SLOT_HELPERS.contains(&name.as_str()) {
                let slots = e
                    .args
                    .iter()
                    .flat_map(|a| slots_in(a, &f.slot_vars))
                    .collect();
                slot_call(f, &name, slots);
            }
            if name == "call" && e.args.len() == 2 {
                f.ddp_readers.push(format!(".call({})", first_arg_text(e)));
            }
            // `….map(|_| …)` on a whole-body read: the answer is dropped.
            if name == "map"
                && let Some(syn::Expr::Closure(c)) = e.args.first()
                && c.inputs.len() == 1
                && matches!(c.inputs[0], syn::Pat::Wild(_))
            {
                f.drops.extend(reads_in(&e.receiver));
            }
        }
        syn::visit::visit_expr_method_call(self, e);
    }

    fn visit_expr_call(&mut self, e: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*e.func
            && let Some(last) = p.path.segments.last()
        {
            let turbofish = !matches!(last.arguments, syn::PathArguments::None);
            let last = last.ident.to_string();
            let path = path_string(&p.path);
            let lenient = path.contains("lenient") || self.lenient_in_file;
            if let Some(f) = self.current.last_mut() {
                f.calls.insert(last.clone());
                f.call_paths.insert(path.clone());
                if (last == "counted" || last == "vec_from_value") && lenient {
                    f.readers.push(path.clone());
                }
                // A reader called as a path: the receiver is the first
                // argument (`RestClient::get(&rest, "x.y", &q)`).
                if let Some((_, n)) = READERS.iter().find(|(r, _)| *r == last)
                    && e.args.len() == *n + 1
                    && p.path.segments.len() >= 2
                {
                    let shown = format!("{path}({})", arg_text(e.args.iter().nth(1)));
                    let prefix = &p.path.segments[p.path.segments.len() - 2].ident;
                    let receiver = e.args.first().map(receiver_names).unwrap_or_default();
                    let evidence = prefix == "RestClient"
                        || turbofish
                        || receiver
                            .iter()
                            .any(|r| r.contains("rest") || r.contains("client"))
                        || endpoint_arg(e.args.iter().nth(1));
                    if evidence {
                        f.readers.push(shown.clone());
                    }
                    if prefix == "Self" || prefix == "RestClient" {
                        f.rest_reads.push(shown);
                    }
                }
                if SLOT_HELPERS.contains(&last.as_str()) {
                    let slots = e
                        .args
                        .iter()
                        .flat_map(|a| slots_in(a, &f.slot_vars))
                        .collect();
                    slot_call(f, &last, slots);
                }
            }
        }
        syn::visit::visit_expr_call(self, e);
    }

    fn visit_local(&mut self, l: &'ast syn::Local) {
        syn::visit::visit_local(self, l);
        let Some(f) = self.current.last_mut() else {
            return;
        };
        let Some(init) = &l.init else {
            return;
        };
        let slots = slots_in(&init.expr, &f.slot_vars);
        if !slots.is_empty() {
            for id in pat_idents(&l.pat) {
                f.slot_vars.insert(id, slots.clone());
            }
        }
        // `let _: Value = self.post(…)`: read whole, then dropped.
        if let syn::Pat::Type(t) = &l.pat
            && type_last(&t.ty).as_deref() == Some("Value")
            && match &*t.pat {
                syn::Pat::Wild(_) => true,
                syn::Pat::Ident(i) => i.ident.to_string().starts_with('_'),
                _ => false,
            }
        {
            f.drops.extend(reads_in(&init.expr));
        }
    }

    fn visit_expr_struct(&mut self, e: &'ast syn::ExprStruct) {
        if let Some(f) = self.current.last_mut()
            && let Some(last) = e.path.segments.last()
        {
            f.literals.insert(last.ident.to_string());
        }
        syn::visit::visit_expr_struct(self, e);
    }

    fn visit_expr_assign(&mut self, e: &'ast syn::ExprAssign) {
        if let Some(f) = self.current.last_mut()
            && let syn::Expr::Field(x) = &*e.left
            && let syn::Member::Named(n) = &x.member
        {
            f.assigns.insert(n.to_string());
        }
        syn::visit::visit_expr_assign(self, e);
    }

    fn visit_path(&mut self, p: &'ast syn::Path) {
        if let Some(f) = self.current.last_mut() {
            f.paths.insert(path_string(p));
        }
        syn::visit::visit_path(self, p);
    }

    fn visit_ident(&mut self, i: &'ast syn::Ident) {
        self.ident_seen(&i.to_string());
    }
}

/// A sign that a method call is a `RestClient` call: a turbofish, a receiver
/// whose name holds `rest` or `client`, an endpoint string or a `format!` as
/// the first argument, or (`send`) a request built in the argument.
fn reader_evidence(e: &syn::ExprMethodCall) -> bool {
    if e.turbofish.is_some() {
        return true;
    }
    if receiver_names(&e.receiver)
        .iter()
        .any(|n| n.contains("rest") || n.contains("client"))
    {
        return true;
    }
    let Some(first) = e.args.first() else {
        return false;
    };
    let mut first = first;
    while let syn::Expr::Reference(r) = first {
        first = &r.expr;
    }
    match first {
        syn::Expr::Lit(_) => e.method != "send" && endpoint_arg(Some(first)),
        syn::Expr::Macro(_) => endpoint_arg(Some(first)),
        syn::Expr::MethodCall(_) if e.method == "send" => {
            let mut cur = first;
            while let syn::Expr::MethodCall(m) = cur {
                let n = m.method.to_string();
                if n.contains("request") || n == "authed" {
                    return true;
                }
                cur = &m.receiver;
            }
            false
        }
        _ => false,
    }
}

/// The first argument of a whole-body read, for messages: the endpoint
/// string, `format!(…)` or `…`.
fn first_arg_text(e: &syn::ExprMethodCall) -> String {
    arg_text(e.args.first())
}

/// An argument for messages: the endpoint string, `format!(…)` or `…`.
fn arg_text(a: Option<&syn::Expr>) -> String {
    let mut a = match a {
        Some(a) => a,
        None => return String::new(),
    };
    while let syn::Expr::Reference(r) = a {
        a = &r.expr;
    }
    match a {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(s),
            ..
        }) => format!("{:?}", s.value()),
        syn::Expr::Macro(m) if m.mac.path.is_ident("format") => "format!(…)".to_owned(),
        _ => "…".to_owned(),
    }
}

/// An endpoint as an argument: a string with `.`, `:` or `/`, or a `format!`.
fn endpoint_arg(a: Option<&syn::Expr>) -> bool {
    let Some(mut a) = a else {
        return false;
    };
    while let syn::Expr::Reference(r) = a {
        a = &r.expr;
    }
    match a {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(s),
            ..
        }) => {
            let s = s.value();
            s.contains('.') || s.contains(':') || s.contains('/')
        }
        syn::Expr::Macro(m) => m.mac.path.is_ident("format"),
        _ => false,
    }
}

/// The names along a receiver chain, lowercased (`self.rest.client()` →
/// client, rest, self; `&rest` → rest).
fn receiver_names(e: &syn::Expr) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut recv = e;
    loop {
        match recv {
            syn::Expr::Path(p) => {
                names.insert(path_string(&p.path).to_lowercase());
                break;
            }
            syn::Expr::Field(f) => {
                if let syn::Member::Named(n) = &f.member {
                    names.insert(n.to_string().to_lowercase());
                }
                recv = &f.base;
            }
            syn::Expr::MethodCall(m) => {
                names.insert(m.method.to_string().to_lowercase());
                recv = &m.receiver;
            }
            syn::Expr::Reference(r) => recv = &r.expr,
            syn::Expr::Paren(p) => recv = &p.expr,
            _ => break,
        }
    }
    names
}

/// A whole-body read as `src/rest/` makes it (receiver `self`): a method
/// call named in [`READERS`] with its argument count, `send` only on a
/// receiver named `self`, `rest` or `client` (a channel's `send` takes one
/// argument too). Path calls are judged in [`Scanner::visit_expr_call`].
fn rest_read_of_method(e: &syn::ExprMethodCall) -> Option<String> {
    let name = e.method.to_string();
    let (_, n) = READERS.iter().find(|(r, _)| *r == name)?;
    if e.args.len() != *n {
        return None;
    }
    if name == "send" && !receiver_names(&e.receiver).iter().any(|r| rest_receiver(r)) {
        return None;
    }
    Some(format!(".{name}({})", first_arg_text(e)))
}

/// Every whole-body read inside an expression ([`rest_read_of_method`], and
/// a reader called as a path of `Self` or `RestClient`).
fn reads_in(e: &syn::Expr) -> Vec<String> {
    struct V(Vec<String>);
    impl<'ast> Visit<'ast> for V {
        fn visit_expr_method_call(&mut self, e: &'ast syn::ExprMethodCall) {
            if let Some(r) = rest_read_of_method(e) {
                self.0.push(r);
            }
            syn::visit::visit_expr_method_call(self, e);
        }
        fn visit_expr_call(&mut self, e: &'ast syn::ExprCall) {
            if let syn::Expr::Path(p) = &*e.func
                && p.path.segments.len() >= 2
                && let Some(last) = p.path.segments.last()
                && let Some((_, n)) = READERS.iter().find(|(r, _)| last.ident == r)
                && e.args.len() == *n + 1
            {
                let prefix = &p.path.segments[p.path.segments.len() - 2].ident;
                if prefix == "Self" || prefix == "RestClient" {
                    self.0.push(format!(
                        "{}({})",
                        path_string(&p.path),
                        arg_text(e.args.iter().nth(1))
                    ));
                }
            }
            syn::visit::visit_expr_call(self, e);
        }
    }
    let mut v = V(Vec::new());
    v.visit_expr(e);
    v.0
}

/// How an untyped whole-body read of `src/rest/` uses its answer
/// ([`untyped_reads`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Untyped {
    /// A statement of its own (`self.post::<Value, _>(…).await?;`): dropped.
    Statement,
    /// `let _ = …` or `let _x = …` without a type: dropped.
    LetWild,
    /// Bound or passed on as a `Value` (`let v: Value = …`, then read by
    /// hand): not checked (module doc, "does not see").
    Other,
}

/// What `.await`, `?`, parentheses and `.map_err(…)` wrap.
fn peel(mut e: &syn::Expr) -> &syn::Expr {
    loop {
        e = match e {
            syn::Expr::Await(a) => &a.base,
            syn::Expr::Try(t) => &t.expr,
            syn::Expr::Paren(p) => &p.expr,
            syn::Expr::Group(g) => &g.expr,
            syn::Expr::MethodCall(m) if m.method == "map_err" => &m.receiver,
            _ => return e,
        };
    }
}

/// The type a reader call names in its turbofish (`get::<T>`), if any.
fn reader_turbofish(e: &syn::Expr) -> Option<Option<String>> {
    let args = match e {
        syn::Expr::MethodCall(m) => m.turbofish.as_ref().map(|t| &t.args),
        syn::Expr::Call(c) => match &*c.func {
            syn::Expr::Path(p) => match &p.path.segments.last()?.arguments {
                syn::PathArguments::AngleBracketed(a) => Some(&a.args),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }?;
    Some(args.iter().find_map(|a| match a {
        syn::GenericArgument::Type(t) => type_last(t),
        _ => None,
    }))
}

/// The whole-body reads of a function body of `src/rest/`
/// ([`rest_read_of_method`], path calls of `Self`/`RestClient`) that go
/// nowhere typed, with how each answer is used. A read is typed when its
/// turbofish names a type other than `Value`, when it initialises a `let`
/// annotated with a type other than `Value`, or when it is what the function
/// returns (its last expression or a `return`, through `.await`, `?`, `Ok(…)`):
/// then guard 3a and `[rest-value]` judge it by the return type. Nested
/// items are their own functions.
fn untyped_reads(block: &syn::Block) -> Vec<(String, Untyped)> {
    fn is_read(e: &syn::Expr) -> Option<String> {
        match e {
            syn::Expr::MethodCall(m) => rest_read_of_method(m),
            syn::Expr::Call(c) => {
                let syn::Expr::Path(p) = &*c.func else {
                    return None;
                };
                let n = p.path.segments.len();
                let last = &p.path.segments.last()?.ident;
                let (_, args) = READERS.iter().find(|(r, _)| last == r)?;
                let prefix = &p.path.segments.get(n.checked_sub(2)?)?.ident;
                (c.args.len() == *args + 1 && (prefix == "Self" || prefix == "RestClient")).then(
                    || {
                        format!(
                            "{}({})",
                            path_string(&p.path),
                            arg_text(c.args.iter().nth(1))
                        )
                    },
                )
            }
            _ => None,
        }
    }
    fn returned(e: &syn::Expr) -> &syn::Expr {
        let e = peel(e);
        match e {
            syn::Expr::Call(c)
                if c.args.len() == 1
                    && matches!(&*c.func, syn::Expr::Path(p) if p.path.is_ident("Ok")) =>
            {
                peel(&c.args[0])
            }
            _ => e,
        }
    }
    struct V {
        all: Vec<(*const syn::Expr, String)>,
        typed: BTreeSet<*const syn::Expr>,
        shape: BTreeMap<*const syn::Expr, Untyped>,
    }
    impl<'ast> Visit<'ast> for V {
        fn visit_item(&mut self, _: &'ast syn::Item) {}
        fn visit_expr(&mut self, e: &'ast syn::Expr) {
            if let Some(text) = is_read(e) {
                self.all.push((std::ptr::from_ref(e), text));
                if reader_turbofish(e).is_some_and(|t| t.as_deref() != Some("Value")) {
                    self.typed.insert(std::ptr::from_ref(e));
                }
            }
            if let syn::Expr::Return(r) = e
                && let Some(x) = &r.expr
            {
                self.typed.insert(std::ptr::from_ref(returned(x)));
            }
            syn::visit::visit_expr(self, e);
        }
        fn visit_local(&mut self, l: &'ast syn::Local) {
            if let Some(init) = &l.init {
                let at = std::ptr::from_ref(peel(&init.expr));
                match &l.pat {
                    syn::Pat::Type(t) if type_last(&t.ty).as_deref() != Some("Value") => {
                        self.typed.insert(at);
                    }
                    syn::Pat::Wild(_) => {
                        self.shape.insert(at, Untyped::LetWild);
                    }
                    syn::Pat::Ident(i) if i.ident.to_string().starts_with('_') => {
                        self.shape.insert(at, Untyped::LetWild);
                    }
                    _ => {}
                }
            }
            syn::visit::visit_local(self, l);
        }
        fn visit_stmt(&mut self, s: &'ast syn::Stmt) {
            if let syn::Stmt::Expr(e, Some(_)) = s {
                self.shape
                    .insert(std::ptr::from_ref(peel(e)), Untyped::Statement);
            }
            syn::visit::visit_stmt(self, s);
        }
    }
    let mut v = V {
        all: Vec::new(),
        typed: BTreeSet::new(),
        shape: BTreeMap::new(),
    };
    if let Some(syn::Stmt::Expr(tail, None)) = block.stmts.last() {
        v.typed.insert(std::ptr::from_ref(returned(tail)));
    }
    v.visit_block(block);
    v.all
        .into_iter()
        .filter(|(at, _)| !v.typed.contains(at))
        .map(|(at, text)| (text, v.shape.get(&at).copied().unwrap_or(Untyped::Other)))
        .collect()
}

/// The record slots an expression names: a type or constructor of
/// [`RECORD_SLOTS`] (or `RootSlot`), or a local bound to one, also inside
/// a macro's tokens.
fn slots_in(e: &syn::Expr, vars: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<String> {
    struct V<'a>(BTreeSet<String>, &'a BTreeMap<String, BTreeSet<String>>);
    impl V<'_> {
        fn ident(&mut self, n: &str) {
            if RECORD_SLOTS.contains(&n) || n == "RootSlot" {
                self.0.insert(n.to_owned());
            }
            if let Some(s) = self.1.get(n) {
                self.0.extend(s.iter().cloned());
            }
        }
    }
    impl<'ast> Visit<'ast> for V<'_> {
        fn visit_path_segment(&mut self, s: &'ast syn::PathSegment) {
            self.ident(&s.ident.to_string());
            syn::visit::visit_path_segment(self, s);
        }
        fn visit_macro(&mut self, m: &'ast syn::Macro) {
            for t in toks!(m.tokens) {
                if let Tok::Ident(n) = t {
                    self.ident(&n);
                }
            }
        }
    }
    let mut v = V(BTreeSet::new(), vars);
    v.visit_expr(e);
    v.0
}

/// The names a pattern binds.
fn pat_idents(p: &syn::Pat) -> Vec<String> {
    struct V(Vec<String>);
    impl<'ast> Visit<'ast> for V {
        fn visit_pat_ident(&mut self, i: &'ast syn::PatIdent) {
            self.0.push(i.ident.to_string());
            syn::visit::visit_pat_ident(self, i);
        }
    }
    let mut v = V(Vec::new());
    v.visit_pat(p);
    v.0
}

/// A function generic over what it returns: one of its type parameters in
/// the value its return type carries (in a `Result`, the `Ok` type: a
/// visitor's `Result<Self::Value, A::Error>` is not), or a
/// `Deserialize`/`DeserializeOwned` bound.
fn generic_return(sig: &syn::Signature) -> bool {
    let ret = match &sig.output {
        syn::ReturnType::Type(_, t) => {
            let ok =
                match &**t {
                    syn::Type::Path(p) => p.path.segments.last().and_then(|s| {
                        match (&s.arguments, s.ident == "Result") {
                            (syn::PathArguments::AngleBracketed(a), true) => {
                                a.args.iter().find_map(|g| match g {
                                    syn::GenericArgument::Type(t) => Some(t),
                                    _ => None,
                                })
                            }
                            _ => None,
                        }
                    }),
                    _ => None,
                };
            type_idents(ok.unwrap_or(t))
        }
        syn::ReturnType::Default => BTreeSet::new(),
    };
    struct V(BTreeSet<String>);
    impl<'ast> Visit<'ast> for V {
        fn visit_path_segment(&mut self, s: &'ast syn::PathSegment) {
            self.0.insert(s.ident.to_string());
            syn::visit::visit_path_segment(self, s);
        }
    }
    let params: BTreeSet<String> = sig
        .generics
        .type_params()
        .map(|p| p.ident.to_string())
        .collect();
    let mut bounds = V(BTreeSet::new());
    bounds.visit_generics(&sig.generics);
    ret.iter().any(|r| params.contains(r))
        || bounds
            .0
            .iter()
            .any(|b| b == "DeserializeOwned" || b == "Deserialize")
}

/// The names a `use` gives `Deserialize` (`use serde::Deserialize as De`).
fn de_renames(t: &syn::UseTree, out: &mut BTreeSet<String>) {
    match t {
        syn::UseTree::Path(p) => de_renames(&p.tree, out),
        syn::UseTree::Rename(r) if r.ident == "Deserialize" => {
            out.insert(r.rename.to_string());
        }
        syn::UseTree::Group(g) => {
            for t in &g.items {
                de_renames(t, out);
            }
        }
        _ => {}
    }
}

/// The module folder of a file (`foo/mod.rs`, `lib.rs` → `foo/`; `foo/bar.rs`
/// → `foo/bar/`), `/`-separated.
fn module_dir(rel: &str) -> String {
    let (dir, name) = rel.rsplit_once('/').unwrap();
    if matches!(name, "mod.rs" | "lib.rs" | "main.rs") {
        format!("{dir}/")
    } else {
        format!("{dir}/{}/", name.trim_end_matches(".rs"))
    }
}

/// The files of the modules a file declares under `#[cfg(test)]` without a
/// body (`#[cfg(test)] mod tests;`): `dir/name.rs` and the folder `dir/name/`.
fn test_modules(s: &Source, out: &mut BTreeSet<String>) {
    fn walk(items: &[syn::Item], dir: &str, out: &mut BTreeSet<String>) {
        for item in items {
            if let syn::Item::Mod(m) = item {
                let here = format!("{dir}{}", m.ident);
                if test_only(&m.attrs) {
                    out.insert(format!("{here}.rs"));
                    out.insert(format!("{here}/"));
                } else if let Some((_, items)) = &m.content {
                    walk(items, &format!("{here}/"), out);
                }
            }
        }
    }
    walk(&s.file.items, &module_dir(&s.rel), out);
}

fn scan() -> &'static Scan {
    static SCAN: OnceLock<Scan> = OnceLock::new();
    SCAN.get_or_init(|| {
        let mut crates: Vec<PathBuf> = std::fs::read_dir(workspace().join("crates"))
            .unwrap()
            .map(|e| e.unwrap().path().join("src"))
            .filter(|p| p.is_dir())
            .collect();
        crates.sort();
        let mut paths = Vec::new();
        for c in &crates {
            rust_files(c, &mut paths);
        }
        let all: Vec<Source> = paths.iter().map(|p| Source::read(p)).collect();
        let mut test_files = BTreeSet::new();
        for s in &all {
            test_modules(s, &mut test_files);
        }
        let mut scan = Scan::default();
        let mut sources = Vec::new();
        for s in all {
            let name = s.rel.rsplit('/').next().unwrap();
            let under_test = test_files
                .iter()
                .any(|t| s.rel == *t || (t.ends_with('/') && s.rel.starts_with(t.as_str())));
            if name.starts_with("tests") || under_test {
                scan.skipped.insert(s.rel.clone());
                continue;
            }
            sources.push(s);
        }
        for s in &sources {
            let mut v = Scanner {
                file: &s.rel,
                de: ["Deserialize".to_owned()].into(),
                lenient_in_file: s.text.contains("lenient::"),
                owner: Vec::new(),
                current: Vec::new(),
                item: Vec::new(),
                out: &mut scan,
                defining: None,
            };
            // `use … Deserialize as X` first, so a derive above it is seen.
            for item in &s.file.items {
                if let syn::Item::Use(u) = item {
                    de_renames(&u.tree, &mut v.de);
                }
            }
            v.visit_file(&s.file);
        }
        scan.sources = sources
            .into_iter()
            .map(|s| Text {
                rel: s.rel,
                text: s.text,
            })
            .collect();
        scan
    })
}

impl Scan {
    fn source(&self, rel: &str) -> &Text {
        self.sources.iter().find(|s| s.rel == rel).unwrap()
    }

    /// Whether a type of this name in `crates/rocketchat/src` implements
    /// `Deserialize` other than by a derive (by hand, `gated_serde!`, `gated_model!`).
    fn de_impl_in_rocketchat(&self, name: &str) -> bool {
        self.impls
            .iter()
            .any(|i| i.name == name && i.file.starts_with(ROCKETCHAT_SRC))
    }

    fn is_deserialize_in_rocketchat(&self, name: &str) -> bool {
        self.de_impl_in_rocketchat(name)
            || self
                .types
                .iter()
                .any(|t| t.name == name && t.derives && t.file.starts_with(ROCKETCHAT_SRC))
    }

    /// Every `(file, name)` that derives or implements `Deserialize`.
    fn json_types(&self) -> BTreeSet<(String, String)> {
        let mut out = BTreeSet::new();
        for t in self.types.iter().filter(|t| t.derives) {
            out.insert((t.file.clone(), t.name.clone()));
        }
        for i in &self.impls {
            out.insert((i.file.clone(), i.name.clone()));
        }
        out
    }

    fn types_named(&self, name: &str) -> impl Iterator<Item = &TypeDef> {
        self.types.iter().filter(move |t| t.name == name)
    }
}

// ===== guard 2: the classes =====

/// The classes of `bounded_exempt.txt`, for messages ([`SECTIONS`] says
/// which section allows which).
const CLASSES: &[(&str, &str)] = &[
    ("ADMIN", "set by administrators"),
    ("SERVER", "made by the server, no member sets it"),
    ("APP", "set by an installed app"),
    ("SELF", "the user's own data"),
    ("LOCAL", "written and read by Rustket on this machine"),
    ("TRANSPORT", "the protocol's own frames and envelopes"),
    (
        "BUILT",
        "made from a bounded value in code; the derive is for tests or the cache",
    ),
    (
        "RULE",
        "parsed from the value of a field a rule bounds: the reason starts with that TABLE.key",
    ),
    ("GAP", "member-set data not bounded yet (a known gap)"),
    (
        "WALKED",
        "[whole-body] only: reads a value a gate has already walked (a from_walked helper)",
    ),
    (
        "HAND",
        "[containers] only: the field is read by hand instead of leniently",
    ),
];

/// The sections of `bounded_exempt.txt` and the classes each allows; the
/// file's header lists the same (checked).
const SECTIONS: &[(&str, &[&str])] = &[
    (
        "types",
        &[
            "ADMIN",
            "SERVER",
            "APP",
            "SELF",
            "LOCAL",
            "TRANSPORT",
            "BUILT",
            "RULE",
            "GAP",
        ],
    ),
    ("containers", &["HAND"]),
    (
        "rest",
        &["ADMIN", "SERVER", "APP", "SELF", "TRANSPORT", "GAP"],
    ),
    (
        "rest-value",
        &["ADMIN", "SERVER", "APP", "SELF", "TRANSPORT", "GAP"],
    ),
    (
        "rest-drop",
        &["ADMIN", "SERVER", "APP", "SELF", "TRANSPORT", "GAP"],
    ),
    (
        "whole-body",
        &[
            "ADMIN",
            "SERVER",
            "APP",
            "SELF",
            "TRANSPORT",
            "WALKED",
            "GAP",
        ],
    ),
];

/// The number of `GAP` lines in `bounded_exempt.txt`, all sections. Each
/// belongs to one known gap of [`GAP_GROUPS`], which says who can fill it,
/// how large and where it reaches.
const KNOWN_GAPS: usize = 31;

/// One known gap: what members (or apps) can fill and the client reads
/// whole, in words for a reader outside the project.
struct GapGroup {
    name: &'static str,
    /// Who can fill it.
    who: &'static str,
    /// How large: each size is written `N MiB (CONSTANT)`, the constant
    /// that caps the read, and checked against the code.
    size: &'static str,
    /// Where it reaches: which screen or which sync, "no caller yet" where
    /// true.
    reach: &'static str,
    /// The `GAP` lines of `bounded_exempt.txt` it covers, by name.
    lines: &'static [&'static str],
}

/// The known gaps, each once. Every `GAP` line of `bounded_exempt.txt` is in
/// exactly one group ([`every_gap_is_in_one_group`]).
const GAP_GROUPS: &[GapGroup] = &[
    GapGroup {
        name: "Answers read whole only to be dropped",
        who: "any member: a room's last message (in the answer to an invite) and a message's \
              sender (in the answer to deleting it); room owners and moderators: a room's name, \
              topic and announcement (in the answer to an invite and to room actions)",
        size: "one answer at a time, up to 64 MiB (JSON_BODY_MAX), parsed and dropped at once: \
               nothing is kept",
        reach: "every action that goes through post_ok: on the desktop deleting, starring, \
                reacting to and reporting messages, following and reading threads, hiding, \
                leaving and favouriting rooms, livechat actions (closing, forwarding a chat); in \
                the mobile facade reacting, deleting a message, following and reading a thread; \
                and inviting users from the desktop's room panel and a team's member list",
        lines: &["RestClient::post_ok", "invite_users"],
    },
    GapGroup {
        name: "Canned responses",
        who: "livechat agents, who save canned responses (text, shortcut, tags)",
        size: "a list over REST up to 64 MiB (JSON_BODY_MAX); one saved response on the \
               canned-responses stream in a DDP frame of up to 16 MiB \
               (SessionOptions::max_message_size) of text, built into at most 512 MiB \
               (ELEMENT_HARD_CAP) of weight",
        reach: "the desktop's omnichannel support loads every canned response \
                (canned_responses_all) when canned responses are on, keeps them, updates them \
                from the stream and offers them in the composer's `!` autocomplete; \
                canned_responses and canned_response: no caller yet",
        lines: &[
            "CannedResponse",
            "RestClient::canned_responses_all",
            "RestClient::canned_responses",
            "RestClient::canned_response",
        ],
    },
    GapGroup {
        name: "Omnichannel lists",
        who: "livechat managers and monitors (departments, custom fields), livechat managers \
              (priorities, SLA policies, tags), whoever forwards a chat (its transfer comment)",
        size: "one list per REST read, up to 64 MiB (JSON_BODY_MAX)",
        reach: "the desktop's omnichannel support, when it is on, loads and keeps the agent's \
                departments, the priorities and the custom fields; its forward dialog lists the \
                departments, its chat info panel and close dialog read a chat's department. SLA \
                policies, tags, the department autocomplete and the transfer history: no caller \
                yet",
        lines: &[
            "Department",
            "AgentDepartment",
            "CustomFieldDef",
            "Priority",
            "Sla",
            "Tag",
            "RestClient::livechat_department_autocomplete",
            "RestClient::livechat_transfer_history",
        ],
    },
    GapGroup {
        name: "Integration history",
        who: "any member whose message triggers an outgoing webhook: the history stores the \
              message, its room and its sender",
        size: "a page of history up to 64 MiB (JSON_BODY_MAX)",
        reach: "the administrators' integrations screen (desktop), an integration's history",
        lines: &["IntegrationHistory"],
    },
    GapGroup {
        name: "App logs",
        who: "an installed app that logs what it handles, which can be members' messages",
        size: "a page of logs up to 64 MiB (JSON_BODY_MAX)",
        reach: "the administrators' apps screen (desktop), an app's logs",
        lines: &["AppLogEntry", "AppLogItem"],
    },
    GapGroup {
        name: "Settings",
        who: "livechat managers and monitors: the public livechat texts (the widget's title, \
              offline message, conversation-finished text) they set through \
              livechat/appearance, with no length limit",
        size: "every public setting (public-settings/get), or a page of them (settings.public, the \
               fallback), up to 64 MiB (JSON_BODY_MAX); every setting for the administrators' \
               editor (private-settings/get) up to 256 MiB (METHOD_BODY_MAX); \
               one changed setting on the public-settings or private-settings stream in a DDP \
               frame of up to 16 MiB (SessionOptions::max_message_size) of text, built into at \
               most 512 MiB (ELEMENT_HARD_CAP) of weight",
        reach: "every client (desktop and the mobile core) reads every public setting at every \
                sync and keeps it, and applies the public-settings stream; the sessions of users \
                who may view privileged settings (administrators) also read every changed setting \
                of the private-settings stream whole as a Setting, which only the desktop's \
                settings editor applies while it is open; the editor reads every setting; \
                setting_value's one caller reads a setting only administrators set; \
                audit_settings and SettingPatch's own parse (from_stream_args): no caller yet",
        lines: &[
            "Setting",
            "SettingDef",
            "SettingPatch",
            "SingleSetting",
            "RestClient::audit_settings",
            "RestClient::setting_value",
            "parse_private_settings",
        ],
    },
    GapGroup {
        name: "Administrators' reports without a caller",
        who: "any member: room names (the engagement dashboard's channel lists); their own name, \
              username and the device names the server parses from their user agent (sessions)",
        size: "one report up to 64 MiB (JSON_BODY_MAX)",
        reach: "no caller yet",
        lines: &[
            "RestClient::engagement_dashboard",
            "RestClient::sessions_list_all",
            "RestClient::sessions_info_admin",
        ],
    },
    GapGroup {
        name: "App answers",
        who: "an installed app answering a member's click or submit (a button of an app's \
              message, an app's action button, a view the member submits): what the app \
              answers can be members' input",
        size: "a view answered over REST (ui_interaction) up to 64 MiB (JSON_BODY_MAX), though \
               the same view on the uiInteraction stream is refused past 4 MiB \
               (UI_INTERACTION_LIMIT) of JSON; uikit::Limits caps only counts, every string is \
               kept whole",
        reach: "the desktop's UIKit controller opens a view as a modal, a contextual bar beside a \
                room or a banner and keeps the whole view (its raw value too) while it is open; \
                the mobile facade has no caller",
        lines: &[
            "TextObject",
            "TextI18n",
            "RestClient::ui_interaction",
            "RestClient::ui_interaction_with_timeout",
        ],
    },
];

/// The types the gate itself makes or reads with no entry of their own:
/// scalars the scan cannot see into.
const SCALAR_NAMES: &[&str] = &[
    "bool", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
    "f32", "f64", "RcDate", "Option",
];

const EXEMPT_FILE: &str = "bounded_exempt.txt";

/// One line of `bounded_exempt.txt`.
#[derive(Debug, Clone)]
struct Line {
    no: usize,
    section: String,
    file: String,
    name: String,
    /// `[whole-body]` only: the number of whole-body reads in the function.
    count: Option<usize>,
    class: String,
    reason: String,
}

fn exempt_lines() -> Vec<Line> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(EXEMPT_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    let mut out = Vec::new();
    let mut section = String::new();
    for (i, raw) in text.lines().enumerate() {
        let l = raw.trim_end_matches('\r').trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if l.starts_with('[') && l.ends_with(']') {
            section = l[1..l.len() - 1].to_owned();
            continue;
        }
        let bad = || {
            panic!(
                "tests/{EXEMPT_FILE}:{}: not `path: Name  CLASS  reason`: {l}",
                i + 1
            )
        };
        let Some((file, rest)) = l.split_once(": ") else {
            bad()
        };
        let mut words = rest.split_whitespace().peekable();
        let Some(name) = words.next() else { bad() };
        let count = if section == "whole-body" || section == "rest-drop" {
            match words.next().map(str::parse::<usize>) {
                Some(Ok(n)) if n > 0 => Some(n),
                _ => panic!(
                    "tests/{EXEMPT_FILE}:{}: a [{section}] line is `path: function  N  CLASS  \
                     reason`, N the number of reads it decides in the function: {l}",
                    i + 1
                ),
            }
        } else if section == "rest" {
            // Optional: a function on the record path that also reads whole.
            match words.peek().map(|w| w.parse::<usize>()) {
                Some(Ok(n)) => {
                    words.next();
                    Some(n)
                }
                _ => None,
            }
        } else {
            None
        };
        let Some(class) = words.next() else { bad() };
        let reason = words.collect::<Vec<_>>().join(" ");
        if reason.is_empty() {
            bad();
        }
        out.push(Line {
            no: i + 1,
            section: section.clone(),
            file: file.to_owned(),
            name: name.to_owned(),
            count,
            class: class.to_owned(),
            reason,
        });
    }
    out
}

/// The first word of a line's reason and whether it is the `TABLE.key` of a
/// rule of a reached table that bounds a value (not a nested table).
fn named_rule(l: &Line) -> (&str, bool) {
    let named = l.reason.split_whitespace().next().unwrap_or_default();
    let named = named.trim_end_matches([';', ',', ':']);
    let ok = named.split_once('.').is_some_and(|(t, k)| {
        reached_tables().iter().any(|tb| {
            tb.name == t
                && tb
                    .rule(k)
                    .is_some_and(|r| bounded_common::table_of(r).is_none())
        })
    });
    (named, ok)
}

/// A `RULE` line's reason starts with the `TABLE.key` of a rule of a reached
/// table that bounds a value (not a nested table), and so does a `GAP` line
/// of a type a rule bounds on one path and nothing but a read's cap on
/// another (its reason starts with something written like `TABLE.key`): the
/// error if it does not name such a rule.
fn rule_reason(l: &Line) -> Option<String> {
    let (named, ok) = named_rule(l);
    let looks_like_rule = named.split_once('.').is_some_and(|(t, k)| {
        !t.is_empty() && !k.is_empty() && t.chars().all(|c| c.is_ascii_uppercase() || c == '_')
    });
    match l.class.as_str() {
        "RULE" if !ok => Some(format!(
            "a RULE line's reason starts with the TABLE.key of the rule that bounds the value it \
             is parsed from (got \"{named}\")"
        )),
        "GAP" if looks_like_rule && !ok => Some(format!(
            "a GAP line whose reason starts with a TABLE.key names the rule that bounds the type \
             on its other path; \"{named}\" is no such rule of a reached table"
        )),
        _ => None,
    }
}

/// What decides a type without an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Auto {
    /// The model of a profile's top table.
    Gated,
    /// The model of a table a profile reaches.
    Part,
    /// Read only under a rule of a gated type or a part (the rule's
    /// `TABLE.key`): the rule bounds what it reads.
    UnderRule(String),
    /// Only booleans, numbers and dates.
    Scalar,
}

struct Classes {
    auto: BTreeMap<String, Auto>,
    /// Scalar types, by `(file, name)`.
    scalar: BTreeSet<(String, String)>,
    /// Types whose values are bounded only by a gate's walk: the profiles'
    /// models, the parts and the types under a rule, and every type of
    /// `rocketchat` that names one of them (guard 3a).
    carrying: BTreeSet<String>,
    /// The models of the profiles' top tables.
    gated: BTreeSet<String>,
}

fn classes() -> &'static Classes {
    static C: OnceLock<Classes> = OnceLock::new();
    C.get_or_init(|| {
        let scan = scan();
        let mut auto: BTreeMap<String, Auto> = BTreeMap::new();
        let gated: BTreeSet<String> = profiles()
            .iter()
            .map(|p| p.table.model.to_owned())
            .collect();
        let mut parts: BTreeSet<String> = BTreeSet::new();
        for t in reached_tables() {
            parts.insert(t.model.to_owned());
        }
        for g in &gated {
            auto.insert(g.clone(), Auto::Gated);
        }
        for p in &parts {
            auto.entry(p.clone()).or_insert(Auto::Part);
        }
        // Under a rule: the types a rule-bounded field of a gated type or a
        // part names, and what they name in turn.
        let mut under: BTreeMap<String, String> = BTreeMap::new();
        let mut queue: Vec<String> = Vec::new();
        for t in reached_tables() {
            for def in scan
                .types_named(t.model)
                .filter(|d| d.file.starts_with(ROCKETCHAT_SRC))
            {
                for f in def.fields.iter().filter(|f| !f.skipped) {
                    let Some(r) = t.rule_for_field(&f.name) else {
                        continue;
                    };
                    if bounded_common::table_of(r).is_some() {
                        continue;
                    }
                    for ty in &f.types {
                        if !auto.contains_key(ty) && !under.contains_key(ty) {
                            under.insert(ty.clone(), format!("{}.{}", t.name, r.key));
                            queue.push(ty.clone());
                        }
                    }
                }
            }
        }
        while let Some(n) = queue.pop() {
            let why = under[&n].clone();
            for def in scan.types_named(&n) {
                for f in def.fields.iter().filter(|f| !f.skipped) {
                    for ty in &f.types {
                        if !auto.contains_key(ty) && !under.contains_key(ty) {
                            under.insert(ty.clone(), why.clone());
                            queue.push(ty.clone());
                        }
                    }
                }
            }
        }
        // Only under a rule: a type that another JSON type names outside it
        // is not (types that are not read from JSON do not count).
        let json = scan.json_types();
        loop {
            let mut removed = false;
            let keys: Vec<String> = under.keys().cloned().collect();
            for u in keys {
                let outside = scan.types.iter().any(|def| {
                    json.contains(&(def.file.clone(), def.name.clone()))
                        && !auto.contains_key(&def.name)
                        && !under.contains_key(&def.name)
                        && def
                            .fields
                            .iter()
                            .any(|f| !f.skipped && f.types.contains(&u))
                });
                if outside {
                    under.remove(&u);
                    removed = true;
                }
            }
            if !removed {
                break;
            }
        }
        for (u, why) in under {
            auto.entry(u).or_insert(Auto::UnderRule(why));
        }
        // Scalars: a name is scalar when every type of that name holds only
        // scalars (or is a unit-only enum) and none implements Deserialize
        // by hand; a type is scalar when its own fields are.
        let scalar_def = |def: &TypeDef, names: &BTreeSet<String>| {
            def.kind != Kind::Alias
                && (def.unit_only
                    || def
                        .fields
                        .iter()
                        .filter(|f| !f.skipped)
                        .all(|f| f.types.iter().all(|t| names.contains(t))))
                && !scan.impls.iter().any(|i| i.name == def.name)
        };
        let mut names: BTreeSet<String> = SCALAR_NAMES.iter().map(|s| (*s).to_owned()).collect();
        loop {
            let mut grew = false;
            for def in &scan.types {
                if !names.contains(&def.name)
                    && scan.types_named(&def.name).all(|d| scalar_def(d, &names))
                {
                    names.insert(def.name.clone());
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        let mut scalar = BTreeSet::new();
        for def in &scan.types {
            if scalar_def(def, &names) || SCALAR_NAMES.contains(&def.name.as_str()) {
                scalar.insert((def.file.clone(), def.name.clone()));
            }
        }
        // Carrying what only a walk bounds: a profile's model, a part, a
        // type under a rule (each bounded only inside its record's walk),
        // and every type of `rocketchat` (read from JSON or built by hand)
        // that names one of them. A unit-only enum is left out: it keeps a
        // variant, nothing of the text it reads (`AgentStatus`).
        let unit_only = |n: &str| {
            let mut defs = scan.types_named(n).peekable();
            defs.peek().is_some() && defs.all(|d| d.unit_only)
        };
        let in_rocketchat = |n: &str| {
            scan.types_named(n)
                .any(|d| d.file.starts_with(ROCKETCHAT_SRC))
        };
        // A part made only of numbers and booleans (`VideoConfCapabilities`)
        // keeps nothing a member writes: left out like unit-only enums.
        let mut carrying: BTreeSet<String> = auto
            .iter()
            .filter(|(n, a)| {
                !matches!(a, Auto::Scalar)
                    && !unit_only(n)
                    && !names.contains(*n)
                    && in_rocketchat(n)
            })
            .map(|(n, _)| n.clone())
            .collect();
        // The types filed RULE: bounded only when parsed from the value of
        // a rule's field, so not when a REST function reads one whole. So
        // are the GAP types whose reason names the rule that bounds them on
        // one path (`TextObject`: MESSAGE.blocks in a message, nothing but
        // the read's cap in an app's view over REST).
        for l in exempt_lines().iter().filter(|l| {
            l.section == "types"
                && l.file.starts_with(ROCKETCHAT_SRC)
                && (l.class == "RULE" || (l.class == "GAP" && named_rule(l).1))
        }) {
            carrying.insert(l.name.clone());
        }
        loop {
            let mut grew = false;
            for def in &scan.types {
                if carrying.contains(&def.name) || !def.file.starts_with(ROCKETCHAT_SRC) {
                    continue;
                }
                if def
                    .fields
                    .iter()
                    .any(|f| !f.skipped && f.types.iter().any(|t| carrying.contains(t)))
                {
                    carrying.insert(def.name.clone());
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        Classes {
            auto,
            scalar,
            carrying,
            gated,
        }
    })
}

/// Whether a scanned type decides itself (no entry needed).
fn auto_of(file: &str, name: &str) -> Option<&'static Auto> {
    static SCALAR: Auto = Auto::Scalar;
    if classes()
        .scalar
        .contains(&(file.to_owned(), name.to_owned()))
        && !classes().auto.contains_key(name)
    {
        return Some(&SCALAR);
    }
    let a = classes().auto.get(name)?;
    match a {
        Auto::Gated | Auto::Part | Auto::UnderRule(_) if !file.starts_with(ROCKETCHAT_SRC) => None,
        _ => Some(a),
    }
}

fn ready_line(file: &str, name: &str) -> String {
    format!("{file}: {name}  <CLASS>  <where its data comes from>")
}

fn class_list() -> String {
    CLASSES
        .iter()
        .map(|(c, d)| format!("  {c}: {d}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every line of `bounded_exempt.txt` is in a known section and has a class
/// that section allows; the file's header lists the same classes.
#[test]
fn every_line_has_a_class_its_section_allows() {
    let mut errors = Vec::new();
    for l in exempt_lines() {
        let at = format!("tests/{EXEMPT_FILE}:{}", l.no);
        let Some((_, allowed)) = SECTIONS.iter().find(|(s, _)| *s == l.section) else {
            errors.push(format!(
                "{at}: unknown section [{}]; sections: {}",
                l.section,
                SECTIONS
                    .iter()
                    .map(|(s, _)| format!("[{s}]"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
            continue;
        };
        if !allowed.contains(&l.class.as_str()) {
            let list: Vec<String> = allowed
                .iter()
                .map(|c| {
                    let d = CLASSES.iter().find(|(n, _)| n == c).map_or("", |(_, d)| *d);
                    format!("  {c}: {d}")
                })
                .collect();
            errors.push(format!(
                "{at}: class {} is not one of [{}]'s; it allows:\n{}",
                l.class,
                l.section,
                list.join("\n")
            ));
        }
        if let Some(e) = rule_reason(&l) {
            errors.push(format!("{at}: {e}"));
        }
    }
    // The header's `# [section]  CLASS …` lines say the same.
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(EXEMPT_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    let mut header: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for raw in text.lines() {
        let l = raw.trim_end_matches('\r');
        let Some(rest) = l.strip_prefix("# [") else {
            continue;
        };
        let Some((name, classes)) = rest.split_once(']') else {
            continue;
        };
        let words: Vec<String> = classes.split_whitespace().map(str::to_owned).collect();
        if !words.is_empty()
            && words
                .iter()
                .all(|w| w.chars().all(|c| c.is_ascii_uppercase()))
        {
            header.insert(name.to_owned(), words);
        }
    }
    for (s, allowed) in SECTIONS {
        let want: Vec<String> = allowed.iter().map(|c| (*c).to_owned()).collect();
        if header.get(*s) != Some(&want) {
            errors.push(format!(
                "the header of tests/{EXEMPT_FILE} lists for [{s}] {:?}, SECTIONS in \
                 tests/bounded_fields.rs {want:?}: make them the same",
                header.get(*s)
            ));
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// The value of an integer `const` of `crates/rocketchat/src` (literals,
/// `<<`, `*`, `+`, `-`, casts), for the sizes [`GAP_GROUPS`] states; a name
/// `Type::field` is the field's value in `impl Default for Type`
/// (`SessionOptions::max_message_size`, the DDP frame's text cap, which is
/// no `const`).
fn const_value(name: &str) -> Option<u64> {
    fn eval(e: &syn::Expr) -> Option<u64> {
        match e {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Int(i),
                ..
            }) => i.base10_parse::<u64>().ok(),
            syn::Expr::Paren(p) => eval(&p.expr),
            syn::Expr::Group(g) => eval(&g.expr),
            syn::Expr::Cast(c) => eval(&c.expr),
            syn::Expr::Binary(b) => {
                let (l, r) = (eval(&b.left)?, eval(&b.right)?);
                match b.op {
                    syn::BinOp::Shl(_) => l.checked_shl(u32::try_from(r).ok()?),
                    syn::BinOp::Mul(_) => l.checked_mul(r),
                    syn::BinOp::Add(_) => l.checked_add(r),
                    syn::BinOp::Sub(_) => l.checked_sub(r),
                    _ => None,
                }
            }
            _ => None,
        }
    }
    struct V<'a>(&'a str, Option<u64>);
    impl<'ast> Visit<'ast> for V<'_> {
        fn visit_item_const(&mut self, c: &'ast syn::ItemConst) {
            if c.ident == self.0 && self.1.is_none() {
                self.1 = eval(&c.expr);
            }
        }
    }
    /// `impl Default for Type { … Self { field: <expr>, … } }`.
    struct D<'a>(&'a str, &'a str, Option<u64>);
    impl<'ast> Visit<'ast> for D<'_> {
        fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
            let default = i
                .trait_
                .as_ref()
                .and_then(|(_, p, _)| p.segments.last())
                .is_some_and(|s| s.ident == "Default");
            if default && type_last(&i.self_ty).as_deref() == Some(self.0) {
                syn::visit::visit_item_impl(self, i);
            }
        }
        fn visit_field_value(&mut self, f: &'ast syn::FieldValue) {
            if matches!(&f.member, syn::Member::Named(n) if n == self.1) && self.2.is_none() {
                self.2 = eval(&f.expr);
            }
            syn::visit::visit_field_value(self, f);
        }
    }
    if let Some((ty, field)) = name.split_once("::") {
        let mut d = D(ty, field, None);
        for t in scan().sources.iter().filter(|t| {
            t.rel.starts_with(ROCKETCHAT_SRC) && t.text.contains(&format!("Default for {ty}"))
        }) {
            d.visit_file(&syn::parse_file(&t.text).unwrap());
        }
        return d.2;
    }
    let mut v = V(name, None);
    for t in scan()
        .sources
        .iter()
        .filter(|t| t.rel.starts_with(ROCKETCHAT_SRC) && t.text.contains(&format!("const {name}")))
    {
        v.visit_file(&syn::parse_file(&t.text).unwrap());
    }
    v.1
}

/// Every `N KiB/MiB/GiB (CONSTANT)` or `N MiB (Type::field)` of a size text,
/// checked against the value in the code ([`const_value`]): the errors, and
/// how many were checked.
fn sizes_checked(text: &str) -> (Vec<String>, usize) {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut errors = Vec::new();
    let mut n = 0;
    for (i, w) in words.iter().enumerate() {
        let w = w.trim_end_matches([',', ';', ':', '.']);
        let Some(name) = w.strip_prefix('(').and_then(|w| w.strip_suffix(')')) else {
            continue;
        };
        let constant = name.len() >= 4 && name.chars().all(|c| c.is_ascii_uppercase() || c == '_');
        let default_field = name.split_once("::").is_some_and(|(t, f)| {
            t.starts_with(|c: char| c.is_ascii_uppercase())
                && t.chars().all(|c| c.is_ascii_alphanumeric())
                && !f.is_empty()
                && f.chars().all(|c| c.is_ascii_lowercase() || c == '_')
        });
        if !constant && !default_field {
            continue;
        }
        n += 1;
        let stated = (i >= 2)
            .then(|| {
                let unit: u64 = match words[i - 1] {
                    "KiB" => 1 << 10,
                    "MiB" => 1 << 20,
                    "GiB" => 1 << 30,
                    _ => return None,
                };
                words[i - 2].parse::<u64>().ok().map(|v| v * unit)
            })
            .flatten();
        match (stated, const_value(name)) {
            (Some(s), Some(v)) if s == v => {}
            (_, None) => errors.push(format!(
                "names {name}, which is no integer const of crates/rocketchat/src (nor, as \
                 Type::field, an integer field of its impl Default)"
            )),
            (None, _) => errors.push(format!(
                "says {name} without a size before it: write `N MiB ({name})`"
            )),
            (Some(s), Some(v)) => errors.push(format!(
                "says {s} bytes for {name}, which is {v} in the code: correct the size"
            )),
        }
    }
    (errors, n)
}

/// The list of known gaps is one a person can act on: every `GAP` line of
/// `bounded_exempt.txt` is in exactly one group of [`GAP_GROUPS`], every
/// line a group names is a `GAP` line, each group says how large with a
/// size the code confirms, and a function line whose reason says "no
/// caller yet" has none.
#[test]
fn every_gap_is_in_one_group() {
    let scan = scan();
    let lines = exempt_lines();
    let mut errors = Vec::new();
    let mut owner: BTreeMap<usize, &str> = BTreeMap::new();
    for g in GAP_GROUPS {
        if g.who.is_empty() || g.reach.is_empty() || g.lines.is_empty() {
            errors.push(format!(
                "group \"{}\": say who, how large, where and its lines",
                g.name
            ));
        }
        let (size_errors, sizes) = sizes_checked(g.size);
        // A DDP frame is capped twice: its text, then the weight of what is
        // built from it; the text cap is the size a string can reach.
        if let Some(w) = g.size.find("(ELEMENT_HARD_CAP)")
            && !g.size[..w].contains("(SessionOptions::max_message_size)")
        {
            errors.push(format!(
                "group \"{}\": ELEMENT_HARD_CAP is the weight built from a DDP frame; say first \
                 the frame's text cap, `16 MiB (SessionOptions::max_message_size) of text`, which \
                 is what a string in it can reach",
                g.name
            ));
        }
        for e in size_errors {
            errors.push(format!("group \"{}\": its size {e}", g.name));
        }
        if sizes == 0 {
            errors.push(format!(
                "group \"{}\": say how large as `N MiB (CONSTANT)`, the constant that caps the \
                 read (JSON_BODY_MAX for a REST answer; for a DDP frame its text, `16 MiB \
                 (SessionOptions::max_message_size)`, then the weight built, ELEMENT_HARD_CAP)",
                g.name
            ));
        }
        for name in g.lines {
            let found: Vec<&Line> = lines.iter().filter(|l| l.name == *name).collect();
            match found.as_slice() {
                [l] if l.class == "GAP" => {
                    if let Some(other) = owner.insert(l.no, g.name) {
                        errors.push(format!(
                            "tests/{EXEMPT_FILE}:{}: {name} is in the groups \"{other}\" and \
                             \"{}\": a gap is in one group",
                            l.no, g.name
                        ));
                    }
                }
                [l] => errors.push(format!(
                    "group \"{}\" names {name}, whose line (tests/{EXEMPT_FILE}:{}) is {}, not \
                     GAP: remove it from the group",
                    g.name, l.no, l.class
                )),
                [] => errors.push(format!(
                    "group \"{}\" names {name}, which has no line in tests/{EXEMPT_FILE}: remove \
                     it from the group",
                    g.name
                )),
                _ => errors.push(format!(
                    "group \"{}\" names {name}, which names {} lines of tests/{EXEMPT_FILE}",
                    g.name,
                    found.len()
                )),
            }
        }
    }
    for l in lines.iter().filter(|l| l.class == "GAP") {
        if !owner.contains_key(&l.no) {
            errors.push(format!(
                "tests/{EXEMPT_FILE}:{}: the GAP line {} ({}) is in no group of GAP_GROUPS in \
                 crates/rocketchat/tests/bounded_fields.rs. Add its name to the group of the gap \
                 it belongs to, or make a new group: its name, who can fill it, how large (`N MiB \
                 (CONSTANT)`), where it reaches (which screen or sync, or \"no caller yet\")",
                l.no, l.name, l.file
            ));
        }
    }
    // "no caller yet" on a function line: nothing outside the function
    // calls a function of that name.
    for l in lines.iter().filter(|l| {
        matches!(l.section.as_str(), "rest" | "rest-value" | "rest-drop")
            && l.reason.contains("no caller yet")
    }) {
        let name = l.name.rsplit("::").next().unwrap_or_default();
        let callers: Vec<String> = scan
            .fns
            .iter()
            .filter(|f| f.calls.contains(name) && !(f.file == l.file && f.id() == l.name))
            .map(|f| format!("{} {}", f.file, f.id()))
            .collect();
        if !callers.is_empty() {
            errors.push(format!(
                "tests/{EXEMPT_FILE}:{}: {} says \"no caller yet\", but it is called by {}: \
                 correct the reason (and the group's reach)",
                l.no,
                l.name,
                callers.join(", ")
            ));
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// Guard 2: every type that derives or implements `Deserialize` decides
/// itself (gated, a part, under a rule, scalar) or has a line in
/// `[types]`; lines are not stale; the `GAP` count is pinned.
#[test]
fn every_json_type_is_known() {
    let scan = scan();
    let lines = exempt_lines();
    let types: Vec<&Line> = lines.iter().filter(|l| l.section == "types").collect();
    let json = scan.json_types();
    let mut errors = Vec::new();
    let mut missing = Vec::new();
    for (file, name) in &json {
        if auto_of(file, name).is_some() {
            continue;
        }
        if !types.iter().any(|l| l.file == *file && l.name == *name) {
            missing.push(ready_line(file, name));
        }
    }
    if !missing.is_empty() {
        errors.push(format!(
            "{} type(s) read from JSON have no decision. Each needs a table and rules (a gated \
             record or a part of one, crates/rocketchat/src/bound/rules.rs, design §3.4) or a \
             line in crates/rocketchat/tests/{EXEMPT_FILE} under [types] that says where its \
             data comes from. Lines to fill in and paste:\n{}\nClasses:\n{}\nA member-set type \
             is in scope: give it rules, or file it as GAP (a known gap: raise KNOWN_GAPS in \
             tests/bounded_fields.rs and say why in the commit).",
            missing.len(),
            missing.join("\n"),
            class_list()
        ));
    }
    let mut seen = BTreeSet::new();
    for l in &types {
        let at = format!("tests/{EXEMPT_FILE}:{}", l.no);
        if !seen.insert((l.file.clone(), l.name.clone())) {
            errors.push(format!("{at}: {} is listed twice", l.name));
        }
        if let Some(e) = rule_reason(l) {
            errors.push(format!("{at}: {e}"));
        }
        if !json.contains(&(l.file.clone(), l.name.clone())) {
            let gone = if scan
                .types
                .iter()
                .any(|t| t.file == l.file && t.name == l.name)
            {
                "no longer derives or implements Deserialize"
            } else {
                "does not exist in that file"
            };
            errors.push(format!(
                "{at}: stale line: {} {gone}; remove the line (or fix its path)",
                l.name
            ));
        } else if let Some(a) = auto_of(&l.file, &l.name) {
            errors.push(format!(
                "{at}: stale line: {} is now decided by the guard ({a:?}); remove the line",
                l.name
            ));
        }
    }
    let gaps = lines.iter().filter(|l| l.class == "GAP").count();
    if gaps != KNOWN_GAPS {
        let list: Vec<String> = lines
            .iter()
            .filter(|l| l.class == "GAP")
            .map(|l| format!("  {}: {}", l.file, l.name))
            .collect();
        let what = if gaps > KNOWN_GAPS {
            "A new gap: a member-set type or read needs a table or a bound (design.md §3.4). If \
             it is a deliberate known gap, add its line to a group of GAP_GROUPS (or make a new \
             group), raise KNOWN_GAPS in crates/rocketchat/tests/bounded_fields.rs and say why \
             in the commit"
        } else {
            "A gap was closed or re-classed: lower KNOWN_GAPS in \
             crates/rocketchat/tests/bounded_fields.rs and take the line out of its group of \
             GAP_GROUPS. A line re-classed from GAP to ADMIN, SERVER, APP, SELF or another class \
             out of scope needs a reason that says who alone can fill it (only administrators, \
             only the server, …); a gap closed by a bound says which bound in the commit"
        };
        errors.push(format!(
            "tests/{EXEMPT_FILE} has {gaps} GAP lines, KNOWN_GAPS is {KNOWN_GAPS}. {what}. The \
             GAP lines:\n{}",
            list.join("\n")
        ));
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n\n"));
}

/// Guard 2, no macro hides a `Deserialize` from the scan.
#[test]
fn no_macro_hides_a_deserialize() {
    let hidden: Vec<String> = scan()
        .hidden
        .iter()
        .map(|h| format!("{}: the macro {}", h.file, h.name))
        .collect();
    assert!(
        hidden.is_empty(),
        "\nthese macros name Deserialize in their tokens, so the guard cannot see the types \
         they make: write the type outside the macro (gated models use gated_serde! or \
         gated_model!, which the guard reads):\n{}",
        hidden.join("\n")
    );
}

/// The container check: a field of any scanned type that names a profile's
/// model is read leniently or listed as `HAND`.
#[test]
fn containers_read_gated_records_leniently() {
    let scan = scan();
    let c = classes();
    let lines = exempt_lines();
    let hand: Vec<&Line> = lines.iter().filter(|l| l.section == "containers").collect();
    let mut errors = Vec::new();
    let mut used = BTreeSet::new();
    let json = scan.json_types();
    for def in &scan.types {
        if def.kind == Kind::Alias || !json.contains(&(def.file.clone(), def.name.clone())) {
            continue;
        }
        // `#[serde(from/try_from)]`: the fields are filled by the source
        // type, which is checked itself.
        let via = def.fields.iter().any(|f| f.name.starts_with("#[serde("));
        for f in def
            .fields
            .iter()
            .filter(|f| !f.skipped && (!via || f.name.starts_with("#[serde(")))
        {
            let Some(model) = f.types.iter().find(|t| c.gated.contains(*t)) else {
                continue;
            };
            let lenient = f
                .with
                .as_deref()
                .is_some_and(|w| w.contains("lenient::") || w.contains("bound::"));
            let key = format!("{}.{}", def.name, f.name);
            let listed = hand.iter().find(|l| l.file == def.file && l.name == key);
            if let Some(l) = listed {
                used.insert(l.no);
                if lenient {
                    errors.push(format!(
                        "tests/{EXEMPT_FILE}:{}: stale line: {key} is now read leniently",
                        l.no
                    ));
                }
                continue;
            }
            if !lenient {
                let src = scan.source(&def.file);
                errors.push(format!(
                    "{}:{} {key}{} holds a {model} without a lenient read: one refused or \
                     unreadable {model} would fail the whole {}. Read it with \
                     #[serde(deserialize_with = \"…lenient::…\")] (models/lenient.rs) or a \
                     bound:: reader, or list it in tests/{EXEMPT_FILE} under [containers] as \
                     `{}: {key}  HAND  <how it is read instead>`",
                    def.file,
                    src.line_of(&format!(" {} ", def.name)),
                    if f.flatten { " (flatten)" } else { "" },
                    def.name,
                    def.file
                ));
            }
        }
    }
    for l in &hand {
        if l.class != "HAND" {
            errors.push(format!(
                "tests/{EXEMPT_FILE}:{}: [containers] lines are HAND",
                l.no
            ));
        }
        if !used.contains(&l.no) {
            errors.push(format!(
                "tests/{EXEMPT_FILE}:{}: stale line: {} names no field of a scanned type that \
                 holds a profile's model; remove it",
                l.no, l.name
            ));
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

// ===== guard 3: REST =====

const REST_DIR: &str = "crates/rocketchat/src/rest/";

/// The record helpers of `rest/record.rs` that read only records: calling
/// one puts a function on the record path. `root` is not one: it gives the
/// whole body as a raw `Value` (read by a `RootSlot`), which only
/// `root_record` walks, so a function that calls `root` passes by calling
/// `root_record`.
const RECORD_HELPERS: &[&str] = &[
    "list",
    "one",
    "get_list",
    "get_one",
    "post_one",
    "items",
    "updated_since",
    "root_record",
];

/// Helpers of `rest/record.rs` that give a raw `Value` (never passing names).
const RAW_HELPERS: &[&str] = &["root"];

/// The helpers of `rest/record.rs` that read what their slots say: a call
/// is on the record path only when a record slot ([`RECORD_SLOTS`]) is
/// among its arguments, built there or bound to a local first; a
/// `ValueSlot`, a `TextSlot` or a `RootSlot` alone reads its value whole.
const SLOT_HELPERS: &[&str] = &["records", "in_place", "method_call_into"];

/// The record slots of `rest/record.rs` (types and constructors): each reads
/// its records through their `Record` (the gate where they have one, see
/// [`RECORDS_NOT_A_GATE`]). `RootSlot` is not one: it keeps the whole body
/// as a `Value` (see [`RAW_HELPERS`]).
const RECORD_SLOTS: &[&str] = &[
    "ListSlot",
    "OneSlot",
    "HistoryResult",
    "history_slots",
    "sync_slots",
];

/// Whether a function of `rest/` reads on the record path: it calls a
/// passing name, or a slot helper with a record slot among the call's
/// arguments. A whole-body reader ([`READERS`]: `get`, `post`, …,
/// `method_call`, `method_call_anon`, `method_call_raw`) and `root` never
/// pass, whatever they call.
fn on_record_path(f: &FnDef, passing: &BTreeSet<String>) -> bool {
    if READERS.iter().any(|(r, _)| *r == f.name) || RAW_HELPERS.contains(&f.name.as_str()) {
        return false;
    }
    if f.calls.iter().any(|x| passing.contains(x)) {
        return true;
    }
    f.slot_calls
        .iter()
        .any(|s| s.iter().any(|n| RECORD_SLOTS.contains(&n.as_str())))
}

/// The `Record` implementations of `crates/rocketchat/src` that are not a
/// gate (their `from_element` does not call `gated(`), each with why a record
/// slot of it needs none: a slot of any `Record` type counts as the record
/// path for guard 3a, so a `Record` that parses with plain serde would make
/// a whole read look walked.
const RECORDS_NOT_A_GATE: &[(&str, &str)] = &[
    (
        "Removed",
        "an entry of a `remove` list: refused when `_id` or `rid` is over MAX_ID, then two ids",
    ),
    (
        "UserReportsRow",
        "its own gate: refused without reportedUser._id, then walked under USER_REPORTS_ROW \
         (UserReportsRow::gate)",
    ),
    (
        "TeamListItem",
        "team_entry: refused when `_id` or `roomId` is over MAX_ID, then the derive, whose `team` \
         goes through Team's gate (the rest are counts)",
    ),
    ("UserTeam", "team_entry, as TeamListItem"),
    (
        "TeamMember",
        "its own gate: refused without user._id, then walked under TEAM_MEMBER (TeamMember::gate)",
    ),
    (
        "Option",
        "`null` is None, anything else goes through the Record of its type",
    ),
    ("bool", "a flag"),
    (
        "TeamRoomOfUser",
        "the derive: its `room` (flatten) goes through Room's gate, the rest is a flag",
    ),
    (
        "Setting",
        "the derive: settings_public_all reads public-settings/get one setting at a time, each \
         within the element cap and all within the answer's kept bytes; Setting is a GAP type",
    ),
    (
        "ServiceRecovery",
        "built by hand from the element (ServiceRecovery::from_value): ids refused over MAX_ID, \
         customFields past RECOVERY_FIELDS_MAX marked over",
    ),
];

/// Every `Record` implementation of `crates/rocketchat/src` (by hand, or by
/// a `macro_rules!` whose body implements `Record`), with whether it is a
/// gate (calls `gated(`): `(file, type, how, gate)`.
fn record_impls() -> Vec<(String, String, String, bool)> {
    let scan = scan();
    let mut out = Vec::new();
    for (file, ty) in &scan.record_impls {
        if !file.starts_with(ROCKETCHAT_SRC) {
            continue;
        }
        let gate = scan.fns.iter().any(|f| {
            f.file == *file
                && f.owner.as_deref() == Some(ty.as_str())
                && f.name == "from_element"
                && f.calls.contains("gated")
        });
        out.push((file.clone(), ty.clone(), "impl".to_owned(), gate));
    }
    for (file, mac, t) in &scan.item_macros {
        let Some(gate) = scan.record_macros.get(mac) else {
            continue;
        };
        if !file.starts_with(ROCKETCHAT_SRC) {
            continue;
        }
        for arg in tok_args(t) {
            // `Type` or `Type => PROFILE`: the type's last ident.
            let end = arg
                .windows(2)
                .position(|w| w[0] == Tok::Punct('=') && w[1] == Tok::Punct('>'))
                .unwrap_or(arg.len());
            let ty = arg[..end].iter().rev().find_map(|x| match x {
                Tok::Ident(i) => Some(i.clone()),
                _ => None,
            });
            if let Some(ty) = ty {
                out.push((file.clone(), ty, format!("{mac}!"), *gate));
            }
        }
    }
    out
}

/// A record slot proves only that its type implements `Record`: every
/// implementation that is not a gate is listed with a reason.
#[test]
fn every_record_is_a_gate_or_listed() {
    let impls = record_impls();
    let mut errors = Vec::new();
    for (file, ty, how, gate) in &impls {
        if *gate {
            continue;
        }
        if !RECORDS_NOT_A_GATE.iter().any(|(t, _)| t == ty) {
            errors.push(format!(
                "{file}: {ty} implements Record ({how}) without a gate: a ListSlot/OneSlot of it \
                 counts as the record path for guard 3a, yet its elements are parsed as they \
                 come. Give it a profile and call gated(v, &bound::PROFILE) in from_element \
                 (gated_records!), or add `(\"{ty}\", \"<why reading it needs no gate>\")` to \
                 RECORDS_NOT_A_GATE in crates/rocketchat/tests/bounded_fields.rs"
            ));
        }
    }
    for (ty, _) in RECORDS_NOT_A_GATE {
        if !impls.iter().any(|(_, t, _, gate)| t == ty && !gate) {
            errors.push(format!(
                "RECORDS_NOT_A_GATE lists {ty}, which implements no Record or is a gate now: \
                 remove it"
            ));
        }
    }
    assert!(
        impls.iter().filter(|i| i.3).count() > 20,
        "the scan finds too few gated Record implementations: {impls:?}"
    );
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// The names that put a caller on the record path: the record helpers and
/// every function of `src/rest/` that reads on it (a fixpoint over bare
/// names). `rest/record.rs` is the record path itself (its functions build
/// the slots and models).
fn passing_names() -> BTreeSet<String> {
    let rest: Vec<&FnDef> = scan()
        .fns
        .iter()
        .filter(|f| f.file.starts_with(REST_DIR))
        .collect();
    let mut passing: BTreeSet<String> = RECORD_HELPERS.iter().map(|s| (*s).to_owned()).collect();
    loop {
        let mut grew = false;
        for f in &rest {
            if !passing.contains(&f.name)
                && !SLOT_HELPERS.contains(&f.name.as_str())
                && on_record_path(f, &passing)
            {
                passing.insert(f.name.clone());
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    passing
}

/// Guard 3a: a REST function that returns what only a gate's walk bounds (a
/// profile's model, a part, a type under a rule, or a type that holds one)
/// reads it through the record path.
#[test]
fn rest_reads_records_on_the_record_path() {
    let scan = scan();
    let c = classes();
    let rest: Vec<&FnDef> = scan
        .fns
        .iter()
        .filter(|f| f.file.starts_with(REST_DIR))
        .collect();
    let passing = passing_names();
    for r in READERS
        .iter()
        .map(|(r, _)| *r)
        .chain(SLOT_HELPERS.iter().copied())
        .chain(RAW_HELPERS.iter().copied())
    {
        assert!(!passing.contains(r), "{r} must never pass guard 3a");
    }
    let lines = exempt_lines();
    let listed: Vec<&Line> = lines.iter().filter(|l| l.section == "rest").collect();
    let mut used = BTreeSet::new();
    let mut errors = Vec::new();
    // A `Record` implementation's `from_element` is the record path itself
    // (every_record_is_a_gate_or_listed checks it).
    let records: BTreeSet<String> = record_impls().into_iter().map(|r| r.1).collect();
    for f in rest.iter().filter(|f| {
        f.file != RECORD_RS
            && !(f.name == "from_element" && f.owner.as_ref().is_some_and(|o| records.contains(o)))
    }) {
        let line = listed.iter().find(|l| l.file == f.file && l.name == f.id());
        let src = scan.source(&f.file);
        if on_record_path(f, &passing) {
            // On the record path (or lending its name to callers that are),
            // and also reading an answer whole: each such read is decided.
            if f.rest_reads.is_empty() {
                continue;
            }
            let n = f.rest_reads.len();
            match line {
                Some(l) if l.count == Some(n) => {
                    used.insert(l.no);
                }
                _ => errors.push(format!(
                    "{}:{} {} reads on the record path but also reads {n} answer(s) whole: {}. \
                    A record helper elsewhere in a function does not bound these reads (and its \
                    name lends the function to guard 3a's callers). Read each through a record \
                    helper or a slot helper with a record slot among the call's arguments, or \
                    list the function in tests/{EXEMPT_FILE} under [rest] as `{}: {}  {n} \
                    <CLASS>  <what each read holds and who sets it>`{}",
                    f.file,
                    src.line_of_fn(f),
                    f.id(),
                    f.rest_reads.join(", "),
                    f.file,
                    f.id(),
                    line.map_or(String::new(), |l| format!(
                        " (tests/{EXEMPT_FILE}:{} decided {})",
                        l.no,
                        l.count
                            .map_or("the whole function".to_owned(), |c| format!("{c}"))
                    ))
                )),
            }
            continue;
        }
        let Some(carried) = f.ret.iter().find(|t| c.carrying.contains(*t)) else {
            continue;
        };
        if let Some(l) = line {
            used.insert(l.no);
            if l.count.is_some() {
                errors.push(format!(
                    "tests/{EXEMPT_FILE}:{}: {} is not on the record path: the line decides the \
                    whole function and carries no count",
                    l.no, l.name
                ));
            }
            continue;
        }
        let mut whole: Vec<String> = f
            .calls
            .iter()
            .filter(|x| READERS.iter().any(|(r, _)| r == x) || SLOT_HELPERS.contains(&x.as_str()))
            .map(|w| {
                if SLOT_HELPERS.contains(&w.as_str()) {
                    format!("{w} without a record slot")
                } else {
                    format!("self.{w}")
                }
            })
            .collect();
        if f.calls.contains("root") {
            whole.push("root without root_record".to_owned());
        }
        errors.push(format!(
            "{}:{} {} returns {} (bounded only by a gate's walk: a gated record, a part of one \
             or a type under a rule, or a type that holds one) but reads the body whole ({}): \
             use get_list/get_one/post_one/items/list/one, root + root_record, or \
             method_call_into/records with a record slot (ListSlot, OneSlot, HistoryResult; \
             rest/record.rs); method_call, method_call_anon and method_call_raw read the answer \
             whole into a Value. Or list it in tests/{EXEMPT_FILE} under [rest] as `{}: {}  \
             <CLASS>  <what it reads and who sets it>`",
            f.file,
            src.line_of_fn(f),
            f.id(),
            carried,
            if whole.is_empty() {
                "no record helper".to_owned()
            } else {
                whole.join(", ")
            },
            f.file,
            f.id()
        ));
    }
    for l in &listed {
        if !used.contains(&l.no) {
            errors.push(format!(
                "tests/{EXEMPT_FILE}:{}: stale line: {} reads on the record path now, returns \
                 nothing that only a walk bounds (a type a gate, a rule or a [types] line \
                 starting with a TABLE.key bounds), or is gone",
                l.no, l.name
            ));
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// What a function of `src/rest/` that is generic over what it returns does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Generic {
    /// Reads a body whole into any type: in [`READERS`] with its argument
    /// count, so guard 3b and 3a's mixed check count its calls.
    Reader,
    /// Reads records through their `Record`: in [`RECORD_HELPERS`] or
    /// [`SLOT_HELPERS`], or on the record path by guard 3a.
    RecordHelper,
    /// `rest/record.rs`'s own parse of a body through the slots it is given
    /// (private: what it reads is what its callers' slots say).
    SlotParser,
    /// Parses a value it is given (no read of its own): a `Value` read
    /// whole by its caller, or an element of a record slot.
    Given,
}

/// Every function of `src/rest/**` generic over what it returns, with what
/// it does.
const GENERIC_REST_FNS: &[(&str, Generic)] = &[
    ("RestClient::send", Generic::Reader),
    ("RestClient::get", Generic::Reader),
    ("RestClient::post", Generic::Reader),
    ("RestClient::post_with", Generic::Reader),
    ("RestClient::delete", Generic::Reader),
    ("RestClient::get_with", Generic::Reader),
    ("RestClient::get_by_status", Generic::Reader),
    ("RestClient::put_with", Generic::Reader),
    ("RestClient::delete_with", Generic::Reader),
    ("RestClient::method_call", Generic::Reader),
    ("RestClient::method_call_anon", Generic::Reader),
    ("RestClient::apps_get", Generic::Reader),
    ("RestClient::apps_send", Generic::Reader),
    ("RestClient::records", Generic::RecordHelper),
    ("RestClient::in_place", Generic::RecordHelper),
    ("RestClient::method_call_into", Generic::RecordHelper),
    ("RestClient::list", Generic::RecordHelper),
    ("RestClient::one", Generic::RecordHelper),
    ("RestClient::get_list", Generic::RecordHelper),
    ("RestClient::get_one", Generic::RecordHelper),
    ("RestClient::post_one", Generic::RecordHelper),
    ("RestClient::items", Generic::RecordHelper),
    ("RestClient::updated_since", Generic::RecordHelper),
    ("root_record", Generic::RecordHelper),
    ("paged_records", Generic::RecordHelper),
    ("parse_with", Generic::SlotParser),
    ("parse_slice", Generic::SlotParser),
    ("parse_reader", Generic::SlotParser),
    ("finish_in_place", Generic::SlotParser),
    ("streamed", Generic::SlotParser),
    ("parse_method", Generic::SlotParser),
    ("field", Generic::Given),
    ("paginated", Generic::Given),
    ("paged", Generic::Given),
    ("typed", Generic::Given),
    ("gated", Generic::Given),
    ("team_entry", Generic::Given),
];

/// A function of `src/rest/` that is generic over what it returns (a type
/// parameter in its return type, or a `Deserialize` bound) can read any
/// type whole; each is listed with its kind, and a reader is in [`READERS`]
/// so that its calls are counted.
#[test]
fn rest_generic_functions_are_listed() {
    let scan = scan();
    let passing = passing_names();
    let mut errors = Vec::new();
    let mut found = BTreeSet::new();
    for f in scan
        .fns
        .iter()
        .filter(|f| f.file.starts_with(REST_DIR) && f.generic_ret)
    {
        found.insert(f.id());
        let Some((_, kind)) = GENERIC_REST_FNS.iter().find(|(id, _)| *id == f.id()) else {
            errors.push(format!(
                "{}:{} {} is generic over what it returns: it can read any type, a gated record \
                 too, outside guards 3a and 3b. Add `(\"{}\", Generic::…)` to GENERIC_REST_FNS in \
                 crates/rocketchat/tests/bounded_fields.rs: Reader (then also to READERS with \
                 its argument count), RecordHelper (then to RECORD_HELPERS or SLOT_HELPERS) or \
                 Given (it parses a value it is given)",
                f.file,
                scan.source(&f.file).line_of_fn(f),
                f.id(),
                f.id()
            ));
            continue;
        };
        let listed = match kind {
            Generic::Reader => READERS.iter().any(|(r, _)| *r == f.name),
            Generic::RecordHelper => {
                SLOT_HELPERS.contains(&f.name.as_str()) || passing.contains(&f.name)
            }
            Generic::SlotParser => f.file == RECORD_RS && !f.public,
            Generic::Given => true,
        };
        if !listed {
            errors.push(format!(
                "{} is a {kind:?} in GENERIC_REST_FNS but not in {}",
                f.id(),
                match kind {
                    Generic::Reader => "READERS",
                    Generic::SlotParser => "rest/record.rs as a private function",
                    _ => "RECORD_HELPERS or SLOT_HELPERS, nor on the record path",
                }
            ));
        }
    }
    for (id, _) in GENERIC_REST_FNS {
        if !found.contains(*id) {
            errors.push(format!(
                "GENERIC_REST_FNS lists {id}, which is not a generic function of src/rest/ now: \
                 remove it"
            ));
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// Guard 3a, raw values: a public function of `src/rest/` that returns a
/// `serde_json::Value` (alone or inside `Result`, `Option`, `Vec`, a tuple)
/// is listed under `[rest-value]` with who bounds the value before it is
/// kept: what its callers parse from it is outside guards 3a and 3b.
#[test]
fn rest_values_are_decided() {
    let scan = scan();
    let lines = exempt_lines();
    let listed: Vec<&Line> = lines.iter().filter(|l| l.section == "rest-value").collect();
    let mut used = BTreeSet::new();
    let mut errors = Vec::new();
    let mut found = 0;
    for f in scan
        .fns
        .iter()
        .filter(|f| f.file.starts_with(REST_DIR) && f.public && f.ret.contains("Value"))
    {
        found += 1;
        if let Some(l) = listed.iter().find(|l| l.file == f.file && l.name == f.id()) {
            used.insert(l.no);
            continue;
        }
        errors.push(format!(
            "{}:{} {} returns a raw serde_json::Value: what its callers parse from it is not seen \
             by guards 3a and 3b. Return a typed record (rest/record.rs), or list it in \
             tests/{EXEMPT_FILE} under [rest-value] as `{}: {}  <CLASS>  <who bounds the value \
             before it is kept: ADMIN, SERVER, APP, SELF, TRANSPORT or GAP>`",
            f.file,
            scan.source(&f.file).line_of_fn(f),
            f.id(),
            f.file,
            f.id()
        ));
    }
    for l in &listed {
        if !used.contains(&l.no) {
            errors.push(format!(
                "tests/{EXEMPT_FILE}:{}: stale line: {} returns no raw Value now, is not pub, or \
                 is gone",
                l.no, l.name
            ));
        }
    }
    assert!(
        found > 0,
        "the scan finds no rest function that returns a Value"
    );
    assert!(
        errors.is_empty(),
        "\n{}\nClasses:\n{}",
        errors.join("\n"),
        class_list()
    );
}

/// Answers of `src/rest/` read whole only to be dropped (`let _: Value =
/// self.post(…)`, `….map(|_| …)` on a read, and an untyped read
/// ([`untyped_reads`]) as a statement of its own or bound by `let _ =` or
/// `let _x =`): the whole answer is parsed
/// into a `Value` (to `JSON_BODY_MAX`) before it is dropped, so each
/// function that does it is listed under `[rest-drop]` with the number of
/// such reads and who can fill the answer. The callers of a listed helper
/// (`post_ok`) need no line of their own.
#[test]
fn rest_dropped_answers_are_decided() {
    let scan = scan();
    let lines = exempt_lines();
    let listed: Vec<&Line> = lines.iter().filter(|l| l.section == "rest-drop").collect();
    let mut used = BTreeSet::new();
    let mut errors = Vec::new();
    for f in scan
        .fns
        .iter()
        .filter(|f| f.file.starts_with(REST_DIR) && f.file != RECORD_RS && !f.drops.is_empty())
    {
        let n = f.drops.len();
        let src = scan.source(&f.file);
        match listed.iter().find(|l| l.file == f.file && l.name == f.id()) {
            Some(l) if l.count == Some(n) => {
                used.insert(l.no);
            }
            found => {
                if let Some(l) = found {
                    used.insert(l.no);
                }
                errors.push(format!(
                    "{}:{} {} reads {n} answer(s) whole and drops them: {}{}. The whole answer is \
                     parsed into a Value (to the REST body cap) only to be dropped, and an answer \
                     can hold what members set (a room record, a message's sender). Check \
                     `success` without building the value, or list the function in \
                     tests/{EXEMPT_FILE} under [rest-drop] as `{}: {}  {n}  <CLASS>  <what the \
                     answer holds and who sets it>`",
                    f.file,
                    src.line_of_fn(f),
                    f.id(),
                    f.drops.join(", "),
                    found.map_or(String::new(), |l| format!(
                        " (tests/{EXEMPT_FILE}:{} decided {})",
                        l.no,
                        l.count.unwrap_or(0)
                    )),
                    f.file,
                    f.id()
                ));
            }
        }
    }
    for l in &listed {
        if !used.contains(&l.no) {
            errors.push(format!(
                "tests/{EXEMPT_FILE}:{}: stale line: {} drops no answer it reads whole now, or is \
                 gone",
                l.no, l.name
            ));
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// The session's own folder: its DDP calls are the session's methods.
const SESSION_DIR: &str = "crates/rocketchat/src/session/";

/// Guard 3b: outside `src/rest/`, every function that reads a body whole is
/// listed under `[whole-body]` with its class; so is every DDP method call
/// (`Session::call`) outside `session/` and `meteor-ddp`, whose answer is a
/// raw `Value` within the frame's cap.
#[test]
fn whole_body_reads_are_listed() {
    let scan = scan();
    let lines = exempt_lines();
    let listed: Vec<&Line> = lines.iter().filter(|l| l.section == "whole-body").collect();
    let mut used = BTreeSet::new();
    let mut errors = Vec::new();
    for f in scan.fns.iter().filter(|f| !f.file.starts_with(REST_DIR)) {
        // REST reads, and DDP method answers outside the session and the
        // DDP client (`Session::call`: a raw Value within the frame's cap).
        let mut readers = f.readers.clone();
        if !f.file.starts_with(SESSION_DIR) && !f.file.starts_with(METEOR_DDP_SRC) {
            readers.extend(f.ddp_readers.iter().cloned());
        }
        if readers.is_empty() {
            continue;
        }
        let src = scan.source(&f.file);
        if let Some(l) = listed.iter().find(|l| l.file == f.file && l.name == f.id()) {
            used.insert(l.no);
            let n = readers.len();
            if l.count != Some(n) {
                errors.push(format!(
                    "{}:{} {} has {n} whole-body read(s): {}; tests/{EXEMPT_FILE}:{} decided {}. \
                     A line covers the reads it counts: decide the new one (what it reads and \
                     who sets it) and set the count, or move the read to a function of its own \
                     with its own line",
                    f.file,
                    src.line_of_fn(f),
                    f.id(),
                    readers.join(", "),
                    l.no,
                    l.count.unwrap_or(0)
                ));
            }
            continue;
        }
        errors.push(format!(
            "{}:{} {} reads a server answer whole ({}): a whole-body read keeps no record \
             bound. Read records with the rest:: record helpers (they return gated models), \
             or list the function in tests/{EXEMPT_FILE} under [whole-body] as `{}: {}  {}  \
             <CLASS>  <what the answer holds and who sets it>`",
            f.file,
            src.line_of_fn(f),
            f.id(),
            readers.join(", "),
            f.file,
            f.id(),
            readers.len(),
        ));
    }
    for l in &listed {
        if !used.contains(&l.no) {
            errors.push(format!(
                "tests/{EXEMPT_FILE}:{}: stale line: {} reads no body whole now, or is gone",
                l.no, l.name
            ));
        }
    }
    assert!(
        errors.is_empty(),
        "\n{}\nClasses:\n{}",
        errors.join("\n"),
        class_list()
    );
}

// ===== the weighed DDP frame =====

const METEOR_DDP_SRC: &str = "crates/meteor-ddp/src/";
const RECORD_RS: &str = "crates/rocketchat/src/rest/record.rs";

/// The functions outside `meteor-ddp` that build a `DdpConfig` or start a
/// `DdpClient`; each sets the frame reader.
const DDP_CONFIG_SITES: &[(&str, &str, &str)] = &[(
    "crates/rocketchat/src/session/mod.rs",
    "Session::start_with_rest",
    "the session's connection: frames read by rest::value_within within max_frame_weight",
)];

/// Mentions outside functions and `use` trees that reach into or rename a
/// watched name.
fn watched_mentions(ident: &str, outside: &str) -> Vec<String> {
    scan()
        .mentions
        .iter()
        .filter(|m| m.ident == ident && !m.file.starts_with(outside))
        .map(|m| format!("{}: {} ({})", m.file, m.ident, m.at))
        .collect()
}

/// A `DdpConfig` is built (or a `DdpClient` started) outside `meteor-ddp` only
/// where a listed function also sets `frame_reader`.
#[test]
fn ddp_config_sets_the_frame_reader() {
    let scan = scan();
    let mut errors = watched_mentions("DdpConfig", METEOR_DDP_SRC);
    // A field may hold a client; a `use` must not rename it (`X::connect`).
    errors.extend(
        watched_mentions("DdpClient", METEOR_DDP_SRC)
            .into_iter()
            .filter(|m| m.contains("(use")),
    );
    let mut found = BTreeSet::new();
    for f in scan
        .fns
        .iter()
        .filter(|f| !f.file.starts_with(METEOR_DDP_SRC))
    {
        let builds = f.idents.contains("DdpConfig")
            || f.paths
                .iter()
                .any(|p| p.ends_with("DdpClient::connect") || p.ends_with("DdpClient::spawn"));
        if !builds {
            continue;
        }
        let listed = DDP_CONFIG_SITES
            .iter()
            .any(|(file, id, _)| *file == f.file && *id == f.id());
        let sets = f.assigns.contains("frame_reader") || f.calls.contains("frame_reader");
        if !listed || !sets {
            errors.push(format!(
                "{}:{} {} builds a DdpConfig or starts a DdpClient{}: every DDP connection of \
                 the client reads its frames through the weighed reader. Set \
                 `config.frame_reader` as Session::start_with_rest does \
                 (crates/rocketchat/src/session/mod.rs), then list the function in \
                 DDP_CONFIG_SITES in crates/rocketchat/tests/bounded_fields.rs with the reason",
                f.file,
                scan.source(&f.file).line_of_fn(f),
                f.id(),
                if sets {
                    ""
                } else {
                    " without setting frame_reader"
                }
            ));
        }
        found.insert((f.file.clone(), f.id()));
    }
    for (file, id, _) in DDP_CONFIG_SITES {
        if !found.contains(&((*file).to_owned(), (*id).to_owned())) {
            errors.push(format!(
                "DDP_CONFIG_SITES lists {file} {id}, which builds no DdpConfig: remove it"
            ));
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// The functions of `rest/record.rs` that make an element's weigher
/// (`Weigh::new`), with what they weigh.
const WEIGH_NEW_SITES: &[(&str, &str)] = &[
    ("value_within", "one whole JSON text: a DDP frame"),
    ("ListSeed::visit_seq", "each element of a record list"),
    ("OneSlot::read", "a single record under an envelope key"),
    ("RootSlot::read_root", "the body as one record"),
    ("Scalars::read", "an envelope scalar"),
];

/// `Weigh::new` only for the root of an element, a frame or an envelope
/// scalar; a `Weigh` literal only in `Weigh::new` and `Weigh::nested`; so
/// every other weigher is made by `Weigh::nested` and carries the element's
/// reserve.
#[test]
fn weighers_are_made_where_listed() {
    let scan = scan();
    let mut errors = Vec::new();
    for m in scan
        .mentions
        .iter()
        .filter(|m| m.ident == "Weigh" && m.file != RECORD_RS)
    {
        errors.push(format!(
            "{}: Weigh outside rest/record.rs ({})",
            m.file, m.at
        ));
    }
    for f in scan.fns.iter().filter(|f| {
        f.file.starts_with(ROCKETCHAT_SRC) && f.file != RECORD_RS && f.idents.contains("Weigh")
    }) {
        errors.push(format!(
            "{} {}: Weigh outside rest/record.rs",
            f.file,
            f.id()
        ));
    }
    let mut found = BTreeSet::new();
    for f in scan.fns.iter().filter(|f| f.file == RECORD_RS) {
        let in_weigh = f.owner.as_deref() == Some("Weigh");
        let new = f.paths.contains("Weigh::new") || (in_weigh && f.paths.contains("Self::new"));
        let literal = f.literals.contains("Weigh") || (in_weigh && f.literals.contains("Self"));
        let line = scan.source(RECORD_RS).line_of_fn(f);
        if literal && !(in_weigh && matches!(f.name.as_str(), "new" | "nested")) {
            errors.push(format!(
                "{RECORD_RS}:{line} {} builds a Weigh literal: a weigher is made only by \
                 Weigh::new (an element's root) or Weigh::nested (a part of one, which carries \
                 the element's reserve)",
                f.id()
            ));
        }
        if new {
            found.insert(f.id());
            if !WEIGH_NEW_SITES.iter().any(|(id, _)| *id == f.id()) {
                errors.push(format!(
                    "{RECORD_RS}:{line} {} calls Weigh::new: a weigher inside an element must \
                     be made by Weigh::nested (it carries the element's reserve). If this is \
                     the root of an element, a frame or an envelope scalar, add it to \
                     WEIGH_NEW_SITES in crates/rocketchat/tests/bounded_fields.rs with what it \
                     weighs",
                    f.id()
                ));
            }
        }
    }
    for (id, _) in WEIGH_NEW_SITES {
        if !found.contains(*id) {
            errors.push(format!(
                "WEIGH_NEW_SITES lists {id}, which no longer calls Weigh::new: remove it"
            ));
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// How a `visit_map` of `rest/record.rs` reads an object's keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MapRead {
    /// Every value through `value_of` (what is weighed apart is decided there).
    ValueOf,
    /// The object is skipped (`skip_map`).
    Skips,
    /// An envelope's own keys (`read_map`: slots and scalars).
    Envelope,
    /// Hands the map to another visitor's `visit_map`.
    Delegates,
}

/// Every `visit_map` of `rest/record.rs`, by the type it is implemented for.
const VISIT_MAPS: &[(&str, MapRead)] = &[
    ("Build", MapRead::ValueOf),
    ("Apart", MapRead::Delegates),
    ("ElementSeed", MapRead::ValueOf),
    ("ListSeed", MapRead::Skips),
    ("Envelope", MapRead::Envelope),
    ("TextVisitor", MapRead::Skips),
    ("NestedVisitor", MapRead::Envelope),
    ("RootSeed", MapRead::ValueOf),
    ("HistoryVisitor", MapRead::Envelope),
];

/// Every `visit_map` of `rest/record.rs` is listed with how it reads the
/// object's keys, and makes the call its class names (checked by the
/// presence of that call, not by what each key's value goes through).
#[test]
fn every_visit_map_is_classified() {
    let scan = scan();
    let mut errors = Vec::new();
    let mut found = BTreeSet::new();
    for f in scan
        .fns
        .iter()
        .filter(|f| f.file == RECORD_RS && f.name == "visit_map")
    {
        let owner = f.owner.clone().unwrap_or_default();
        found.insert(owner.clone());
        let line = scan
            .source(RECORD_RS)
            .line_of(&format!("for {owner}<"))
            .max(scan.source(RECORD_RS).line_of(&format!("for {owner} ")));
        let Some((_, class)) = VISIT_MAPS.iter().find(|(o, _)| *o == owner) else {
            errors.push(format!(
                "{RECORD_RS}:{line} {owner}::visit_map reads an object's keys and is not \
                 classified: an object read within an element's cap must read every value \
                 through value_of (which weighs lastMessage, md and parts inside attachments \
                 apart), or skip it. Add `(\"{owner}\", MapRead::…)` to VISIT_MAPS in \
                 crates/rocketchat/tests/bounded_fields.rs (ValueOf, Skips, Envelope, \
                 Delegates)"
            ));
            continue;
        };
        let does = match class {
            MapRead::ValueOf => f.calls.contains("value_of"),
            MapRead::Skips => f.calls.contains("skip_map"),
            MapRead::Envelope => f.calls.contains("read_map"),
            MapRead::Delegates => f.calls.contains("visit_map"),
        };
        if !does {
            errors.push(format!(
                "{RECORD_RS}:{line} {owner}::visit_map is listed as {class:?} in VISIT_MAPS but \
                 does not do so: fix it or its class"
            ));
        }
    }
    for (o, _) in VISIT_MAPS {
        if !found.contains(*o) {
            errors.push(format!(
                "VISIT_MAPS lists {o}, which has no visit_map in {RECORD_RS}: remove it"
            ));
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// The one function outside `meteor-ddp` that matches a `CallError`.
const CALL_ERROR_SITE: (&str, &str) = ("crates/rocketchat/src/session/mod.rs", "map_call_error");

/// `CallError` is named outside `meteor-ddp` only in `map_call_error` (and a
/// plain `use`): a new variant (`TooLarge` came with the frame) is then mapped
/// in one place.
#[test]
fn call_errors_are_matched_in_one_place() {
    let scan = scan();
    let mut errors = watched_mentions("CallError", METEOR_DDP_SRC);
    for f in scan.fns.iter().filter(|f| {
        !f.file.starts_with(METEOR_DDP_SRC)
            && f.idents.contains("CallError")
            && (f.file.as_str(), f.id().as_str()) != CALL_ERROR_SITE
    }) {
        errors.push(format!(
            "{}:{} {} names CallError: map a DDP call's error only in map_call_error \
             (crates/rocketchat/src/session/mod.rs) and match the crate's Error",
            f.file,
            scan.source(&f.file).line_of_fn(f),
            f.id()
        ));
    }
    assert!(
        scan.fns
            .iter()
            .any(|f| (f.file.as_str(), f.id().as_str()) == CALL_ERROR_SITE
                && f.idents.contains("CallError")),
        "map_call_error is gone from {}: update CALL_ERROR_SITE",
        CALL_ERROR_SITE.0
    );
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// The scan reads what it should: the known gated types, the hand impls and
/// the test files it skips.
#[test]
fn the_scan_sees_the_tree() {
    let scan = scan();
    assert!(scan.sources.len() > 200, "{}", scan.sources.len());
    assert!(
        scan.skipped
            .contains("crates/rocketchat/src/bound/tests_records.rs")
    );
    for (name, how) in [
        ("Room", "gated_serde!"),
        ("Team", "gated_model!"),
        ("Message", "impl"),
    ] {
        assert!(
            scan.impls
                .iter()
                .any(|i| i.name == name && i.how == how && i.file.starts_with(ROCKETCHAT_SRC)),
            "{name} {how}"
        );
    }
    let mut out = String::new();
    let c = classes();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (file, name) in scan.json_types() {
        let k = match auto_of(&file, &name) {
            Some(Auto::Gated) => "gated".to_owned(),
            Some(Auto::Part) => "part".to_owned(),
            Some(Auto::UnderRule(_)) => "under a rule".to_owned(),
            Some(Auto::Scalar) => "scalar".to_owned(),
            None => "listed".to_owned(),
        };
        *counts.entry(k).or_default() += 1;
    }
    writeln!(out, "{counts:?} carrying {}", c.carrying.len()).unwrap();
    let under: Vec<&str> = c
        .auto
        .iter()
        .filter(|(_, a)| matches!(a, Auto::UnderRule(_)))
        .map(|(n, _)| n.as_str())
        .collect();
    writeln!(out, "under a rule: {}", under.join(" ")).unwrap();
    println!("{out}");
    assert!(counts.get("gated").is_some_and(|n| *n > 20), "{out}");
}
