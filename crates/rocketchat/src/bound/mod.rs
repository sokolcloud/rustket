//! Bounds on records where they enter the client.
//!
//! A record (a message, a room, …) is held as a `serde_json::Value` and walked
//! once under a [`Profile`]: its own and placing identifiers are checked
//! (over [`MAX_ID`] bytes or not a string: [`Refused`]), keys without a rule
//! are removed (`_rustketBounded` among them, at every level), structures and
//! strings are bounded by the rule of their field, and the parts of the record
//! are weighed against the profile's budget in the table's order. The walk
//! records what it cut as notes, folded into the record's marks ([`Marks`]),
//! and the record's weight.
//!
//! Two front ends share the tables and give equal results: [`walk`] in place
//! (REST, the cache) and [`walk_ref`] copying from a borrowed value (the DDP
//! pump), which copies only what it keeps. [`from_value`], [`from_ref`] and
//! [`from_cache`] go on to the typed model through [`Bounded`]. Marks come only
//! from the walk; only [`from_cache`] reads stored marks back, and merges them
//! into the derived ones, so a forged mark can only add notes.
//!
//! Errors and log lines carry field names and lengths, never content.

mod rules;
pub mod text;
mod walk;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_gates;
#[cfg(test)]
mod tests_members;
#[cfg(test)]
mod tests_records;
#[cfg(test)]
mod tests_stored;
#[cfg(test)]
mod tests_variants;

use std::collections::BTreeMap;
use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use rules::{
    ADMIN_ROOM, ADMIN_ROOM_TABLE, ADMIN_USER, ADMIN_USER_ROOM, ADMIN_USER_TABLE, ATTACHMENT,
    ATTACHMENT_FIELD, AUTHOR, CHANNEL_REF, CONTACT, CONTACT_CHANNEL, CONTACT_CHANNEL_TABLE,
    CONTACT_TABLE, CONTACT_VISITOR, DEPARTMENT_REF, DIMENSIONS, DIRECTORY_ENTRY,
    DIRECTORY_ENTRY_TABLE, E2E_MENTIONS, EMAIL, ENABLED, FILE_INFO, ID_REF, INQUIRY, INQUIRY_TABLE,
    JOINABLE_CALL, JOINABLE_CALL_TABLE, LAST_CHAT, LAST_MESSAGE, LAST_MESSAGE_TABLE,
    LIGHT_ATTACHMENT, LIGHT_FILE, LIGHT_MD_CHARS, LIGHT_MENTION, LIVECHAT_AGENT,
    LIVECHAT_AGENT_TABLE, MAX_ADMIN_USER_ROOMS, MAX_CALL_MEMBERS, MAX_CONTACT_ADDRESSES,
    MAX_CONTACT_CHANNELS, MAX_JOINABLE_PARTICIPANTS, MEMBER_SUBSCRIPTION, MENTION, MESSAGE,
    MESSAGE_TABLE, MESSAGE_URL, OLD_ROOM_KEY, OMNICHANNEL_SOURCE, OUTBOX, OUTBOX_TABLE, PLAINTEXT,
    PLAINTEXT_TABLE, REACTION, READ_RECEIPT, READ_RECEIPT_TABLE, RESPONSE_BY, ROOM, ROOM_PARENT,
    ROOM_PARENT_TABLE, ROOM_ROLE, ROOM_ROLE_TABLE, ROOM_SUMMARY, ROOM_SUMMARY_TABLE, ROOM_TABLE,
    SELECTED_AGENT, SUBSCRIPTION, SUBSCRIPTION_TABLE, TEAM_AUTOCOMPLETE, TEAM_AUTOCOMPLETE_TABLE,
    TEAM_MEMBER, TEAM_MEMBER_TABLE, TEAM_MEMBER_USER, TRANSFER_ACTOR, TRANSFER_DATA, URL_HEADERS,
    USER, USER_IN_ROLE, USER_IN_ROLE_TABLE, USER_REF, USER_SERVICES, USER_SETTINGS, USER_SUMMARY,
    USER_SUMMARY_TABLE, USER_TABLE, VIDEO_CONF_CAPABILITIES, VIDEO_CONF_MESSAGES, VIDEO_CONF_USER,
    VIDEO_CONF_USER_ENTRY, VIDEO_CONF_USER_TABLE, VIDEO_CONFERENCE, VIDEO_CONFERENCE_TABLE,
    VISITOR, VISITOR_EMAIL, VISITOR_PHONE, VISITOR_REF, VISITOR_TABLE, WAITING_USER,
};
pub use rules::{
    FILE_ITEM, FILE_ITEM_TABLE, MAX_REPORT_ROOMS, MAX_REPORT_ROW_TEXT, MODERATION_REPORT,
    MODERATION_REPORT_TABLE, RAW_E2E, RAW_USER_WITHOUT_KEY, RAW_USER_WITHOUT_KEY_TABLE,
    REPORT_ROOM, REPORT_USER, REPORT_USER_ENTRY, REPORT_USER_TABLE, REPORTED_MESSAGE,
    REPORTED_MESSAGE_TABLE, REPORTED_MESSAGES_ROW, REPORTED_MESSAGES_ROW_TABLE, TEAM, TEAM_TABLE,
    USER_REPORTS_ROW, USER_REPORTS_ROW_TABLE,
};

/// Bytes; exact, otherwise the record is refused or the field absent (per table).
pub const MAX_ID: usize = 255;
/// Bytes; exact, otherwise `None` or the list entry dropped.
pub const MAX_USERNAME: usize = 255;
/// Bytes; E2E key ids, exact, otherwise marked.
pub const MAX_KEY_ID: usize = 16 * 1024;
/// Bytes; types, roles, MIME, colours; exact or `None`.
pub const MAX_TOKEN: usize = 255;
/// Characters; cut at a grapheme boundary plus '…'.
pub const MAX_LABEL: usize = 300;
/// Bytes; exact or `None`.
pub const MAX_URL: usize = 8 * 1024;
/// Bytes; room and subscription `name`; exact or `None`.
pub const MAX_NAME_LIST: usize = 16 * 1024;
/// Bytes; room texts, comments; cut, marked.
pub const MAX_PROSE: usize = 64 * 1024;
/// Bytes; `msg`, attachment text; cut, marked.
pub const MAX_TEXT: usize = 1 << 20;
/// Weight of one JSON value.
pub const VALUE_COST: usize = 256;
/// Weight the transport adds for an object with an entry, beside its
/// [`VALUE_COST`]: a map keeps its first entry in a node of 11 places, about
/// 640 bytes. Its further entries are paid by their values' cost. What is
/// read ([`crate::rest`]) and the raw values that are kept ([`held_weight`])
/// are charged so; the gates' weights ([`value_weight`]) count an object as
/// any other value.
pub const MAP_NODE_COST: u64 = 384;
/// Weight, as the transport counts it, past which an `md` is not read: no
/// tree the models keep (`md::within_limits`) weighs more.
pub const MAX_MD_WEIGHT: u64 = crate::models::md::MAX_MD_NODES as u64
    * (VALUE_COST as u64 + MAP_NODE_COST)
    + crate::models::md::MAX_MD_TEXT_BYTES as u64;
/// Weight overhead of one entry of an identifier list: the entry weighs its
/// string bytes plus this. It tracks the typed model of ids and usernames to
/// about 15 %; an object entry (a mention, a channel) holds more typed bytes
/// than it weighs: measured for 4,096 mentions (`probe_p2_mention_bytes`),
/// 2.4× requested and 5.3× with the allocator's chunks for forged ones of
/// one-byte strings, 1.8× and 2.6× for the server's shape.
/// What a kept record is charged adds this once more for every field such an
/// entry can have; the gates' weights do not.
pub const ID_ENTRY_COST: usize = 48;
/// Weight; a streamed element past it is refused (the transport's cap).
pub const ELEMENT_HARD_CAP: usize = 512 << 20;
/// Raw weight, as the transport counts it, of a stored cache row while it is
/// read ([`read_stored`]); past it the row is skipped without being held.
/// The smallest power of two at least twice the heaviest row a gated
/// record is stored as: 55,052,131 for a message of identifier lists of
/// empty strings and defaulted `md` nodes
/// (`the_heaviest_stored_rows_fit_the_read_cap`).
pub const MAX_STORED_WEIGHT: u64 = 128 << 20;
/// Bytes the lists of one record response may keep (each element charged
/// twice its size and its weight); past it the answer is too large. A page
/// of 50 maximal messages keeps about 450 MiB.
pub const ANSWER_KEPT_CAP: usize = 1 << 30;

/// [`ELEMENT_HARD_CAP`] of the phone apps, for a frame and a record. An app
/// there may have 256 MB for everything, and more than one such weight can be
/// held at once: the unread frames of the feed, and the one being read or
/// decoded. A message of 5,000 emoji weighs 7 MB, and of a message quoting 56
/// of them the gate keeps no more at the larger cap.
pub const PHONE_ELEMENT_CAP: usize = 64 << 20;
/// [`ANSWER_KEPT_CAP`] of the phone apps. A list of rooms or subscriptions
/// past it loses parts of its records, not records (`rest::record`).
pub const PHONE_ANSWER_KEPT_CAP: usize = 128 << 20;

/// Deepest raw `Value` field kept (VALUE and EXEMPT classes).
pub const MAX_VALUE_DEPTH: usize = 16;
/// Weight cap of a room's and a subscription's `customFields`: Rustket's own
/// service data at the 256 KiB JSON bound weighs at most about 3.6 MB.
pub const MAX_CUSTOM_FIELDS_WEIGHT: u64 = 4 << 20;
/// Weight cap of `Message.content`: a v2 ciphertext at the 1 MiB JSON bound
/// weighs 1,049,830.
pub const MAX_CONTENT_WEIGHT: u64 = (MAX_TEXT + 4 * 1024) as u64;
/// Weight cap of an omnichannel room's `v` and `servedBy`: a visitor with ten
/// years of monthly `activity` weighs about 34 KB (the cap is reached at
/// about 238 months), a `servedBy` at most about 1.6 KB.
pub const MAX_OMNICHANNEL_REF_WEIGHT: u64 = 64 << 10;
/// Bytes; wrapped E2E keys, exact.
pub const MAX_KEY: usize = 16 * 1024;
/// Approximate JSON size of a date, number or boolean field past which a
/// lenient field is dropped (its model reads none that long).
pub const MAX_FIXED: usize = 256;

/// The `urls[].meta` keys a link preview reads (the desktop's
/// `preview_data`); kept before the others, and only their loss is marked.
/// In groups: titles `[0..4]`, descriptions `[4..8]`, images
/// `[8..PREVIEW_CARD_KEYS]`, the site name `[PREVIEW_CARD_KEYS..]`.
pub const PREVIEW_META_KEYS: [&str; 15] = [
    "ogTitle",
    "twitterTitle",
    "oembedTitle",
    "pageTitle",
    "ogDescription",
    "twitterDescription",
    "oembedDescription",
    "description",
    "ogImage",
    "twitterImage",
    "oembedThumbnailUrl",
    "ogImageUrl",
    "twitterImageSrc",
    "ogSiteName",
    "oembedProviderName",
];

/// The first this many of [`PREVIEW_META_KEYS`] make a card (a title, a
/// description or an image); the site name alone does not.
pub const PREVIEW_CARD_KEYS: usize = 13;

/// The field marks of a record, kept under this key in cached JSON.
pub const MARKS_KEY: &str = "_rustketBounded";

/// What a value of a field is bounded as (design §3.4).
#[derive(Debug, Clone, Copy)]
pub enum Class {
    /// Identifier, exact up to `bound` bytes.
    Id,
    /// Username, exact up to `bound` bytes.
    Username,
    /// E2E key id, exact up to `bound` bytes.
    KeyId,
    /// Type, role, MIME, colour, enum; exact up to `bound` bytes.
    Token,
    /// Address, exact up to `bound` bytes.
    Url,
    /// Room or subscription `name`, exact up to `bound` bytes.
    NameList,
    /// Wrapped E2E key, exact up to `bound` bytes.
    Key,
    /// Opaque string (a base64 preview), exact up to `bound` bytes.
    Blob,
    /// Name, cut at a grapheme boundary to `bound` characters with '…'.
    Label,
    /// Name, cut at a grapheme boundary to `bound` bytes with '…'.
    LabelBytes,
    /// Longer text, cut at a char boundary to `bound` bytes with '…'.
    Prose,
    /// Message text, cut at a char boundary to `bound` bytes.
    Text,
    /// An `md` tree, bounded by `md::normalize`.
    Md,
    /// An `md` tree replaced by one paragraph of one plain text: the first
    /// `bound` characters of its whitespace-collapsed plain text (the light
    /// last message, design §3.3.5).
    MdPreview,
    /// Raw value kept whole up to `bound` bytes of JSON and depth 16.
    Value,
    /// Raw value kept as it is (admin-, app-, server- or self-set).
    Exempt,
    /// Date, number or boolean.
    Fixed(Fixed),
    /// A nested object with its own table.
    Object(&'static Table),
    /// A list.
    List(&'static ListRule),
    /// `Message.reactions`: up to 256 keys of up to 255 bytes, each value
    /// under this table (tails of usernames with `names` cut at the same
    /// indexes).
    Reactions(&'static Table),
    /// A tree of attachments with this table: depth 4, 128 per level, 512 in all.
    Attachments(&'static Table),
    /// `urls[].meta`: up to 32 string entries of up to 8 KiB, those of
    /// [`PREVIEW_META_KEYS`] first.
    UrlMeta,
    /// `AttachmentField.value`: a string cut to 16 KiB, a number or a boolean.
    FieldValue,
    /// A nested record walked under its own profile (`Room.lastMessage`):
    /// refused, it is absent; its notes go to the outer record's marks as
    /// [`Note::LastMessage`].
    Record(&'static Profile),
}

/// The JSON a [`Class::Fixed`] field's model reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fixed {
    Bool,
    /// `u64`.
    UInt,
    /// `u32`.
    U32,
    /// `i64`.
    Int,
    /// `f64` (any number).
    Float,
    /// `RcDate` (strings, numbers and `{"$date": n}`).
    Date,
}

/// How the field's model takes a value of the wrong JSON type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// `lenient::*` or `opt_root`: the field becomes `None` / its default
    /// (in a list or map: the element is skipped). The walk removes it.
    Lenient,
    /// `Option<T>` or `null_default`: `null` is absent, any other wrong type
    /// fails the containing object.
    Opt,
    /// `T` under the struct's `default`: absent is the default, `null` or
    /// any other wrong type fails the containing object.
    Req,
    /// `Value` or `Option<Value>`: anything.
    Any,
}

/// What happens to a value past its bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    /// The record is refused (own or placing identifier).
    Refuse,
    /// The key is removed (`None`, the default).
    Remove,
    /// The string becomes empty.
    Empty,
    /// The object holding the field is dropped (a list entry, or the field
    /// it is the value of).
    DropEntry,
    /// The string is cut by its class.
    Cut,
    /// The string is cut to this many characters plus '…'.
    CutChars(usize),
}

/// What a rule notes when its value is over its bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// `text_cut` with the original byte length.
    TextCut,
    /// The top-level attachment index in `cut_attachments`.
    AttachmentCut,
    Flag(Flag),
}

/// Boolean marks of the four records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    PartHidden,
    PayloadPruned,
    EncryptedTooLarge,
    FnameCut,
    TopicCut,
    AnnouncementCut,
    DescriptionCut,
    NameOver,
    E2eKeyIdOver,
    CustomFieldsDropped,
    LivechatDataDropped,
    TagsCut,
    TunreadCut,
    OldKeysCut,
    NameCut,
    NicknameCut,
    UsernameOver,
    StatusTextCut,
    BioCut,
    /// `AdminUser.reason` was cut.
    ReasonCut,
    /// `AdminUser.roles` lost an entry (by the count or an entry's bound).
    RolesCut,
    /// `AdminUser.emails` lost an entry (an address over its bound, or the
    /// count).
    EmailDropped,
    /// A message's `md` was dropped by the budget or failed to normalize
    /// (its `msg` was not cut).
    MdDropped,
    /// A message's `mentions` lost an entry: an over-long one, or past the
    /// count or the share.
    MentionsCut,
}

/// Original counts of membership lists whose tail is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Total {
    Replies,
    Starred,
    Muted,
    Unmuted,
    /// `AdminUser.rooms`.
    Rooms,
}

/// What the walk records about a cut; folded into the marks by [`Marks::note`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// The original byte length of a cut `msg`.
    TextCut(u64),
    /// A text inside this top-level attachment was cut.
    AttachmentCut(u32),
    /// Top-level attachments dropped.
    MoreAttachments(u32),
    /// Reaction keys dropped.
    MoreReactions(u32),
    /// The original username count of a reaction whose usernames were cut.
    ReactionTotal(String, u32),
    /// The original count of a membership list whose tail was kept.
    Total(Total, u32),
    Flag(Flag),
    /// The notes of the nested last message.
    LastMessage(Vec<Note>),
}

/// Which end of a list is kept past its count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    Head,
    /// Append-only membership lists.
    Tail,
    /// The entries whose date under this key is newest (an absent or
    /// unreadable date is the oldest), newest first (equal dates in their
    /// order).
    Newest(&'static str),
}

/// An entry of a list.
#[derive(Debug, Clone, Copy)]
pub enum Elem {
    /// A string of a class up to the bound; a longer entry is dropped, also
    /// for a cut class (only reaction `names` are cut, by the reaction walk).
    Str(Class, usize),
    /// An object with its own table.
    Object(&'static Table),
}

/// The rule of a list field.
#[derive(Debug, Clone, Copy)]
pub struct ListRule {
    pub elem: Elem,
    /// Entries kept at most.
    pub max: usize,
    pub keep: Keep,
    /// The original count goes into this mark when entries are dropped.
    pub total: Option<Total>,
    /// Set when entries are dropped by the count or the budget.
    pub mark: Option<Flag>,
    /// Entries weigh their string bytes plus [`ID_ENTRY_COST`] (identifier
    /// lists; an object entry's table holds only string fields).
    pub id_cost: bool,
    /// With `mark`: only a dropped entry for which this holds sets it (one
    /// the client would show).
    pub shown: Option<fn(&Value) -> bool>,
}

/// What the budget pass does with a part when the remaining weight is short
/// (design §3.3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Short {
    /// Always kept (each under its own field bound).
    Keep,
    /// The tail kept within the order's share (with the reactions).
    Tail,
    /// The head kept within the order's share.
    Head,
    /// Kept if it fits, else removed, with the mark.
    Drop(Option<Flag>),
    /// Kept whole up to this weight, apart from the budget (it leaves the
    /// remaining weight to the later parts); past it removed with the rule's
    /// mark. For a value whose JSON bound does not bound its weight and whose
    /// fate the budget must not decide. The budget governs only the parts
    /// the walk may shorten: a record can pass it by the bases of its Head,
    /// Tail and attachment lists (each kept, maybe empty, when less than its
    /// base is left), by every `Keep` part at whatever order (kept whatever
    /// budget is left: a nested record, the light `md`, the fields of orders
    /// 1 and 2) and by its capped parts at their caps. The most a record of
    /// each profile keeps is pinned in `CEILINGS` (`tests/bounded_inflate.rs`).
    Capped(u64),
    /// A list keeps the head that fits, anything else is removed; with the mark.
    Fit(Option<Flag>),
    /// Attachments in order: each with its `md`, else without it, else it and
    /// every one after it dropped (`more_attachments`).
    Attachments,
}

/// The rule of one JSON key.
#[derive(Debug, Clone, Copy)]
pub struct Rule {
    /// The JSON key.
    pub key: &'static str,
    /// The model's Rust field name.
    pub field: &'static str,
    pub class: Class,
    /// Bytes or characters by class; for lists see [`ListRule::max`].
    pub bound: usize,
    pub slot: Slot,
    pub over: Over,
    pub mark: Option<Mark>,
    /// A sibling key removed when this value is cut (`msg` drops `md`).
    pub drops: Option<&'static str>,
    /// Weight order (design §3.3.4); only a profile's top table uses it.
    pub order: u8,
    pub short: Short,
    /// Checked like its class (a wrong type the model rejects still rejects
    /// the record), then removed: the profile does not keep the field.
    pub omit: bool,
}

impl Rule {
    pub const fn new(
        key: &'static str,
        field: &'static str,
        class: Class,
        bound: usize,
        slot: Slot,
    ) -> Self {
        let over = match class {
            Class::Label | Class::LabelBytes | Class::Prose | Class::Text => Over::Cut,
            _ => Over::Remove,
        };
        Self {
            key,
            field,
            class,
            bound,
            slot,
            over,
            mark: None,
            drops: None,
            order: 1,
            short: Short::Keep,
            omit: false,
        }
    }

    pub const fn omitted(mut self) -> Self {
        self.omit = true;
        self
    }

    pub const fn over(mut self, over: Over) -> Self {
        self.over = over;
        self
    }

    pub const fn mark(mut self, mark: Mark) -> Self {
        self.mark = Some(mark);
        self
    }

    pub const fn drops(mut self, key: &'static str) -> Self {
        self.drops = Some(key);
        self
    }

    pub const fn order(mut self, order: u8, short: Short) -> Self {
        self.order = order;
        self.short = short;
        self
    }

    /// The rule for a model that takes a wrong-typed value in another way
    /// (a display variant's lenient field).
    pub const fn slot(mut self, slot: Slot) -> Self {
        self.slot = slot;
        self
    }
}

/// The rules of one model type, keyed by JSON key.
pub struct Table {
    pub name: &'static str,
    /// The model type the table bounds.
    pub model: &'static str,
    pub rules: &'static [Rule],
}

impl fmt::Debug for Table {
    /// The name only: tables nest themselves (attachments).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Table({})", self.name)
    }
}

impl Table {
    /// The rule of a JSON key.
    pub fn rule(&self, key: &str) -> Option<&'static Rule> {
        self.rules.iter().find(|r| r.key == key)
    }

    /// The rule of a model field (Rust name).
    pub fn rule_for_field(&self, field: &str) -> Option<&'static Rule> {
        self.rules.iter().find(|r| r.field == field)
    }

    /// The JSON keys of the table.
    pub fn keys(&self) -> impl Iterator<Item = &'static str> {
        self.rules.iter().map(|r| r.key)
    }

    /// The tables of the nested objects of this table, each once.
    pub fn nested(&self) -> Vec<&'static Table> {
        let mut out: Vec<&'static Table> = Vec::new();
        for r in self.rules {
            let t = match r.class {
                Class::Object(t) | Class::Attachments(t) | Class::Reactions(t) => Some(t),
                Class::Record(p) => Some(p.table),
                Class::List(ListRule {
                    elem: Elem::Object(t),
                    ..
                }) => Some(*t),
                _ => None,
            };
            if let Some(t) = t
                && !out.iter().any(|o| std::ptr::eq(*o, t))
            {
                out.push(t);
            }
        }
        out
    }
}

/// A record type's bounds: its table, its weight budget and the shares of
/// the orders that split one.
#[derive(Debug)]
pub struct Profile {
    pub name: &'static str,
    pub table: &'static Table,
    pub budget: usize,
    /// `(order, weight)`: the parts of that order share this weight.
    pub shares: &'static [(u8, usize)],
    /// Noted when the walk cut or dropped anything of a known field, silent
    /// drops included (`payload_pruned` of the E2E plaintext).
    pub pruned: Option<Flag>,
}

impl Profile {
    /// The JSON keys of the profile's top table.
    pub fn keys(&self) -> impl Iterator<Item = &'static str> {
        self.table.keys()
    }

    /// Every table the profile reaches, its top table first, each once.
    pub fn tables(&self) -> Vec<&'static Table> {
        let mut out = vec![self.table];
        let mut i = 0;
        while i < out.len() {
            for t in out[i].nested() {
                if !out.iter().any(|o| std::ptr::eq(*o, t)) {
                    out.push(t);
                }
            }
            i += 1;
        }
        out
    }

    fn share(&self, order: u8) -> Option<usize> {
        self.shares
            .iter()
            .find(|(o, _)| *o == order)
            .map(|(_, s)| *s)
    }
}

/// A record refused for an own or placing identifier: the JSON key and the
/// length, nothing of the value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("record refused: `{field}` {}", self.reason())]
pub struct Refused {
    /// The JSON key.
    pub field: &'static str,
    /// The length in bytes; `None` when the value is not a string.
    pub len: Option<usize>,
}

impl Refused {
    fn reason(&self) -> String {
        match self.len {
            Some(len) => format!("is {len} bytes, over {MAX_ID}"),
            None => "is not a string".to_owned(),
        }
    }
}

/// A record that did not pass the gate.
#[derive(thiserror::Error)]
pub enum GateError {
    #[error(transparent)]
    Refused(#[from] Refused),
    /// The walked value did not deserialize (the text carries no payload).
    #[error("invalid record: {}", crate::SafeJsonError(.0))]
    Invalid(serde_json::Error),
}

/// The text of a [`GateError::Refused`] carried by a serde error (nested
/// and generic contexts, `Message`'s `Deserialize`).
pub const REFUSED_TEXT: &str = "record refused";
/// The text of a [`GateError::Invalid`] carried by a serde error.
pub const INVALID_TEXT: &str = "invalid record";

impl GateError {
    /// A fixed text for a serde error made from this one ([`REFUSED_TEXT`]
    /// or [`INVALID_TEXT`]): a custom error text is not shown otherwise
    /// ([`crate::SafeJsonError`]), and it holds nothing of the record.
    pub fn fixed_text(&self) -> &'static str {
        match self {
            Self::Refused(_) => REFUSED_TEXT,
            Self::Invalid(_) => INVALID_TEXT,
        }
    }
}

/// Whether a serde error is a refusal of the gate in a nested or generic
/// context ([`GateError::fixed_text`]): a list counts it as refused, not
/// dropped. serde_json appends the position to the text when it has one.
pub fn is_refusal(e: &serde_json::Error) -> bool {
    e.classify() == serde_json::error::Category::Data && e.to_string().starts_with(REFUSED_TEXT)
}

impl fmt::Debug for GateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(r) => f.debug_tuple("Refused").field(r).finish(),
            Self::Invalid(e) => write!(f, "Invalid({})", crate::SafeJsonError(e)),
        }
    }
}

/// The marks of one record type: what the walk cut, serialized under
/// [`MARKS_KEY`] in the cache and merged field-wise (max / or).
pub trait Marks:
    Default + Clone + PartialEq + fmt::Debug + Serialize + DeserializeOwned + Send + Sync + 'static
{
    /// Folds one note of the walk in; notes that are not this record's are ignored.
    fn note(&mut self, note: &Note);
    /// Field-wise merge: max of numbers, or of flags, union of sets. Idempotent.
    fn merge(&mut self, other: &Self);
    fn is_empty(&self) -> bool;

    /// Takes the stored marks out of a cached record (an unreadable mark
    /// object reads as none).
    fn take_stored(v: &mut Value) -> Self {
        v.as_object_mut()
            .and_then(|o| o.remove(MARKS_KEY))
            .and_then(|m| serde_json::from_value(m).ok())
            .unwrap_or_default()
    }

    /// Drops what refers to parts the walked record does not have (a stored
    /// mark naming a reaction or an attachment index it lacks), a total not
    /// above the length of the list it counts, or whose list is absent, and a
    /// mark of a dropped key whose key is there.
    fn fit_to(&mut self, _walked: &Value) {}

    /// Writes the marks into a record for the cache (see [`store_marks`]).
    fn store(&self, v: &mut Value) {
        write_marks(v, self);
    }

    /// The marks of `notes`.
    fn from_notes(notes: &[Note]) -> Self {
        let mut m = Self::default();
        for n in notes {
            m.note(n);
        }
        m
    }
}

/// A model built from a walked record (implemented by the models in the
/// commits that gate them).
pub trait Bounded: Sized {
    type Marks: Marks;
    /// The model of `value`, already walked, with its marks and weight.
    fn from_walked(value: Value, marks: Self::Marks, weight: u32) -> serde_json::Result<Self>;
}

/// What a walk derived besides the bounded value.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Walked<M> {
    pub marks: M,
    /// Weight of the bounded record (design §3.3.3).
    pub weight: u32,
}

fn log_refused(p: &Profile, r: &Refused) {
    tracing::debug!(
        profile = p.name,
        field = r.field,
        len = r.len,
        "record refused"
    );
}

/// The marks of `notes`, fitted to the walked record (a note on a part the
/// budget removed afterwards is dropped, as [`from_cache`] drops it).
fn marks_of<M: Marks>(notes: &[Note], walked: &Value) -> M {
    let mut marks = M::from_notes(notes);
    marks.fit_to(walked);
    marks
}

/// Walks `v` in place under `p`. On `Err`, `v` is unchanged.
pub fn walk<M: Marks>(v: &mut Value, p: &Profile) -> Result<Walked<M>, Refused> {
    walk::check_ids(v, p.table)?;
    let src = std::mem::take(v);
    let (out, notes, weight) = walk::run(walk::Src::Own(src), p);
    *v = out;
    Ok(Walked {
        marks: marks_of(&notes, v),
        weight,
    })
}

/// Walks a copy of `v` under `p`, copying only what is kept.
///
/// What it keeps is copied before the budget pass, and each `md` tree is
/// copied whole to be normalized, so an `md`-dense record can hold up to
/// one more input `Value` while it is walked. A caller that owns the value
/// should use [`walk`] (or [`from_value`]), which works in place.
pub fn walk_ref<M: Marks>(v: &Value, p: &Profile) -> Result<(Value, Walked<M>), Refused> {
    walk::check_ids(v, p.table)?;
    let (out, notes, weight) = walk::run(walk::Src::Ref(v), p);
    let marks = marks_of(&notes, &out);
    Ok((out, Walked { marks, weight }))
}

/// The weight `v` has once walked under `p`, without keeping the walked copy.
pub fn weigh(v: &Value, p: &Profile) -> Result<u32, Refused> {
    walk::check_ids(v, p.table)?;
    Ok(walk::run(walk::Src::Ref(v), p).2)
}

/// The weight of a record already walked under `p` (as [`walk`] reports it).
pub fn weight_of(v: &Value, p: &Profile) -> u32 {
    walk::weigh_record(v, p.table)
}

/// The weight of a raw value (§3.3.3 without identifier lists): string and
/// key bytes plus [`VALUE_COST`] per value: the measure of a raw value a
/// collection keeps. The transport counts it against [`ELEMENT_HARD_CAP`]
/// while it reads (through [`raw_node_weight`] and [`raw_key_weight`]), with
/// [`MAP_NODE_COST`] for every object that has an entry.
/// It reads the whole value once.
pub fn value_weight(v: &Value) -> u64 {
    walk::weight(v)
}

/// What a kept raw value costs: [`value_weight`], and [`MAP_NODE_COST`] for
/// every object with an entry.
pub fn held_weight(v: &Value) -> u64 {
    walk::weight(v).saturating_add(walk::map_nodes(v))
}

/// What the transport counts for the whole of `v`.
#[cfg(test)]
pub(crate) fn read_weight(v: &Value) -> u64 {
    let nodes = match v {
        Value::Array(a) => a.iter().map(read_weight).sum(),
        Value::Object(o) if !o.is_empty() => {
            MAP_NODE_COST
                + o.iter()
                    .map(|(k, v)| raw_key_weight(k.len()) + read_weight(v))
                    .sum::<u64>()
        }
        _ => 0,
    };
    nodes + raw_node_weight(v.as_str().map_or(0, str::len))
}

/// [`value_weight`] counted while a value is read: a value adds
/// `raw_node_weight(string bytes or 0)`, an object key `raw_key_weight(bytes)`.
pub(crate) use walk::{key_weight as raw_key_weight, node_weight as raw_node_weight};

/// Approximate JSON size of `v` when it is at most `limit` bytes and at most
/// `max_depth` deep (the size the tables bound a raw value by): strings and
/// keys by the bytes held, not their escaped JSON text. Public for
/// the guard's inflation test (`tests/bounded_inflate.rs`), which measures a
/// value as the gate does.
#[doc(hidden)]
pub fn json_size(v: &Value, limit: usize, max_depth: usize) -> Option<usize> {
    walk::json_size(v, limit, max_depth)
}

/// The model of a network record (REST): walked in place, marks derived only.
pub fn from_value<T: Bounded>(v: Value, p: &Profile) -> Result<T, GateError> {
    from_value_weighed(v, p).map(|(t, _)| t)
}

/// [`from_value`], and the walked record's weight.
pub fn from_value_weighed<T: Bounded>(mut v: Value, p: &Profile) -> Result<(T, u32), GateError> {
    let w = walk::<T::Marks>(&mut v, p).inspect_err(|r| log_refused(p, r))?;
    let t = T::from_walked(v, w.marks, w.weight).map_err(GateError::Invalid)?;
    Ok((t, w.weight))
}

/// [`from_value`], and what the model costs to keep: the walked record's
/// weight, [`MAP_NODE_COST`] for every object with an entry in the values it
/// keeps raw, and [`ID_ENTRY_COST`] for every field an object entry of an
/// identifier list (a mention, a channel) can have. The cost of the fields
/// `apart` stands beside the cost of the rest: a record sent without such a
/// field costs exactly that much less.
pub(crate) fn from_value_apart<T: Bounded, const N: usize>(
    mut v: Value,
    p: &Profile,
    apart: [&str; N],
) -> Result<(T, u64, [u64; N]), GateError> {
    let w = walk::<T::Marks>(&mut v, p).inspect_err(|r| log_refused(p, r))?;
    let parts = apart.map(|key| walk::field_cost(&v, key, p.table));
    let (t, cost) = held(v, w, p)?;
    Ok((
        t,
        parts.iter().fold(cost, |c, x| c.saturating_sub(*x)),
        parts,
    ))
}

fn held<T: Bounded>(v: Value, w: Walked<T::Marks>, p: &Profile) -> Result<(T, u64), GateError> {
    let cost = u64::from(w.weight).saturating_add(walk::raw_map_nodes(&v, p.table));
    let t = T::from_walked(v, w.marks, w.weight).map_err(GateError::Invalid)?;
    Ok((t, cost))
}

/// The model of a borrowed network record (the DDP pump). It copies as
/// [`walk_ref`] does: a caller that owns the value should use [`from_value`].
pub fn from_ref<T: Bounded>(v: &Value, p: &Profile) -> Result<T, GateError> {
    from_ref_held(v, p).map(|(t, _)| t)
}

/// [`from_ref`], and what the model costs to keep (as `from_value_apart`
/// counts it).
pub fn from_ref_held<T: Bounded>(v: &Value, p: &Profile) -> Result<(T, u64), GateError> {
    let (v, w) = walk_ref::<T::Marks>(v, p).inspect_err(|r| log_refused(p, r))?;
    held(v, w, p)
}

/// The model of a cached record: the stored marks are taken out, the record
/// is walked like a network one, and the stored marks, fitted to the walked
/// record first (a forged row costs no more than the record's own, and a
/// stored total never lowers a listed count), are merged into the derived ones.
pub fn from_cache<T: Bounded>(mut v: Value, p: &Profile) -> Result<T, GateError> {
    let mut stored = T::Marks::take_stored(&mut v);
    let mut w = walk::<T::Marks>(&mut v, p).inspect_err(|r| log_refused(p, r))?;
    stored.fit_to(&v);
    w.marks.merge(&stored);
    T::from_walked(v, w.marks, w.weight).map_err(GateError::Invalid)
}

/// A stored row read by [`read_stored`].
#[derive(Debug, PartialEq)]
pub enum Stored {
    /// The row's value and its raw weight.
    Kept(Value, u64),
    /// Its raw weight passed [`MAX_STORED_WEIGHT`] (the weight counted when
    /// the read stopped building): nothing of it is held.
    Over(u64),
}

/// The cache's read of a stored row: the text is built into a `Value` by
/// the record transport's builder, which counts its raw weight and stops
/// building past [`MAX_STORED_WEIGHT`] (the network's cap is
/// [`ELEMENT_HARD_CAP`]). Up to the cap it errors as
/// `serde_json::from_str::<Value>` does; past it the rest of the row is
/// checked for syntax only, so the row is [`Stored::Over`].
pub fn read_stored(text: &str) -> serde_json::Result<Stored> {
    Ok(match crate::rest::value_within(text, MAX_STORED_WEIGHT)? {
        (Some(v), w) => Stored::Kept(v, w),
        (None, w) => Stored::Over(w),
    })
}

/// The last message of a room or an inquiry (`deserialize_with`): read
/// through [`last_message_of`]. Commit 6's `Room::from_walked` goes through
/// it as well (the walked `lastMessage` is walked again, which changes
/// nothing) and then merges `RoomMarks::last_message` into the result's
/// `bounded`: the walk of a room derives the last message's marks there.
pub fn last_message<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Box<crate::models::Message>>, D::Error> {
    Ok(Option::<Value>::deserialize(d)?.and_then(last_message_of))
}

/// The light last message (`LAST_MESSAGE`, design §3.3.5) of `v`, walked in
/// place; `null`, a refused or an invalid one is `None` (logged at debug,
/// without content).
pub fn last_message_of(v: Value) -> Option<Box<crate::models::Message>> {
    if v.is_null() {
        return None;
    }
    match from_value::<crate::models::Message>(v, &LAST_MESSAGE) {
        Ok(m) => Some(Box::new(m)),
        Err(GateError::Refused(_)) => None,
        Err(GateError::Invalid(e)) => {
            tracing::debug!(error = %crate::SafeJsonError(&e), "dropping an invalid last message");
            None
        }
    }
}

/// Writes `marks` under [`MARKS_KEY`] of a record for the cache (removes the
/// key when there are none).
pub fn store_marks<M: Marks>(v: &mut Value, marks: &M) {
    marks.store(v);
}

/// `marks` under [`MARKS_KEY`] of `v` itself (the key removed when empty).
fn write_marks<M: Marks>(v: &mut Value, marks: &M) {
    let Some(o) = v.as_object_mut() else {
        return;
    };
    if marks.is_empty() {
        o.remove(MARKS_KEY);
    } else if let Ok(m) = serde_json::to_value(marks) {
        o.insert(MARKS_KEY.to_owned(), m);
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn max_opt<T: Ord + Copy>(a: &mut Option<T>, b: Option<T>) {
    *a = match (*a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (x, y) => x.or(y),
    };
}

/// Marks of a [`crate::models::Message`] (also of `LAST_MESSAGE`, `PLAINTEXT`, `OUTBOX`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MessageMarks {
    /// Original byte length of a cut `msg`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_cut: Option<u64>,
    /// Top-level attachment indexes whose text, description or a nested text was cut.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cut_attachments: Vec<u32>,
    #[serde(skip_serializing_if = "is_zero")]
    pub more_attachments: u32,
    /// Reaction keys dropped.
    #[serde(skip_serializing_if = "is_zero")]
    pub more_reactions: u32,
    /// Original username counts of cut reactions.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub reaction_totals: BTreeMap<String, u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replies_total: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub starred_total: Option<u32>,
    /// A displayed part (files, link previews, blocks) was dropped.
    #[serde(skip_serializing_if = "is_false")]
    pub part_hidden: bool,
    /// E2E plaintext pruned.
    #[serde(skip_serializing_if = "is_false")]
    pub payload_pruned: bool,
    /// `content` was too large to keep (wording only).
    #[serde(skip_serializing_if = "is_false")]
    pub encrypted_too_large: bool,
    /// The server's `md` was dropped (too large or too deeply nested: over
    /// the record's budget, or too many nodes, too deep or too much text)
    /// while `msg` is whole: a reader may parse `msg` for its formatting. A
    /// wrong-typed `md` is removed without this mark.
    #[serde(skip_serializing_if = "is_false")]
    pub md_dropped: bool,
    /// `mentions` lost entries (an over-long one, past the count, or past
    /// their share of the weight): a user missing from the list may still be
    /// mentioned in `msg`. Kept only beside a `mentions` list.
    #[serde(skip_serializing_if = "is_false")]
    pub mentions_cut: bool,
}

impl Marks for MessageMarks {
    fn note(&mut self, note: &Note) {
        match note {
            Note::TextCut(n) => max_opt(&mut self.text_cut, Some(*n)),
            Note::AttachmentCut(i) => {
                if let Err(at) = self.cut_attachments.binary_search(i) {
                    self.cut_attachments.insert(at, *i);
                }
            }
            Note::MoreAttachments(n) => {
                self.more_attachments = self.more_attachments.saturating_add(*n);
            }
            Note::MoreReactions(n) => self.more_reactions = self.more_reactions.saturating_add(*n),
            Note::ReactionTotal(k, n) => {
                let e = self.reaction_totals.entry(k.clone()).or_default();
                *e = (*e).max(*n);
            }
            Note::Total(Total::Replies, n) => max_opt(&mut self.replies_total, Some(*n)),
            Note::Total(Total::Starred, n) => max_opt(&mut self.starred_total, Some(*n)),
            Note::Flag(Flag::PartHidden) => self.part_hidden = true,
            Note::Flag(Flag::PayloadPruned) => self.payload_pruned = true,
            Note::Flag(Flag::EncryptedTooLarge) => self.encrypted_too_large = true,
            Note::Flag(Flag::MdDropped) => self.md_dropped = true,
            Note::Flag(Flag::MentionsCut) => self.mentions_cut = true,
            Note::Total(..) | Note::Flag(_) | Note::LastMessage(_) => {}
        }
    }

    fn merge(&mut self, o: &Self) {
        max_opt(&mut self.text_cut, o.text_cut);
        for i in &o.cut_attachments {
            self.note(&Note::AttachmentCut(*i));
        }
        self.more_attachments = self.more_attachments.max(o.more_attachments);
        self.more_reactions = self.more_reactions.max(o.more_reactions);
        for (k, n) in &o.reaction_totals {
            self.note(&Note::ReactionTotal(k.clone(), *n));
        }
        max_opt(&mut self.replies_total, o.replies_total);
        max_opt(&mut self.starred_total, o.starred_total);
        self.part_hidden |= o.part_hidden;
        self.payload_pruned |= o.payload_pruned;
        self.encrypted_too_large |= o.encrypted_too_large;
        self.md_dropped |= o.md_dropped;
        self.mentions_cut |= o.mentions_cut;
    }

    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn fit_to(&mut self, walked: &Value) {
        let atts = walked
            .get("attachments")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        self.cut_attachments.retain(|i| (*i as usize) < atts);
        // A total is the length of a list the gate cut, which keeps the
        // list (maybe empty) and always shorter: one without its list or not
        // above its length (a forged or stale row) would lower a shown count
        // or make the own state unknown.
        let reactions = walked.get("reactions").and_then(Value::as_object);
        self.reaction_totals.retain(|k, n| {
            reactions
                .and_then(|r| r.get(k))
                .is_some_and(|r| fit_total(Some(*n), r, "usernames").is_some())
        });
        self.replies_total = fit_total(self.replies_total, walked, "replies");
        self.starred_total = fit_total(self.starred_total, walked, "starred");
        // A cut `msg` drops `md` and is shown plain with its note.
        self.md_dropped &= walked.get("md").is_none() && self.text_cut.is_none();
        // A cut list is kept (maybe empty); without one nothing was cut.
        self.mentions_cut &= walked.get("mentions").is_some_and(Value::is_array);
    }
}

/// Marks of a [`crate::models::Room`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RoomMarks {
    #[serde(skip_serializing_if = "is_false")]
    pub fname_cut: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub topic_cut: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub announcement_cut: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub description_cut: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub name_over: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub e2e_key_id_over: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub custom_fields_dropped: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub livechat_data_dropped: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub tags_cut: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted_total: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unmuted_total: Option<u32>,
    /// The marks of `lastMessage` (stored under its own key in the cache, not here).
    #[serde(skip)]
    pub last_message: MessageMarks,
}

impl Marks for RoomMarks {
    fn note(&mut self, note: &Note) {
        match note {
            Note::Flag(Flag::FnameCut) => self.fname_cut = true,
            Note::Flag(Flag::TopicCut) => self.topic_cut = true,
            Note::Flag(Flag::AnnouncementCut) => self.announcement_cut = true,
            Note::Flag(Flag::DescriptionCut) => self.description_cut = true,
            Note::Flag(Flag::NameOver) => self.name_over = true,
            Note::Flag(Flag::E2eKeyIdOver) => self.e2e_key_id_over = true,
            Note::Flag(Flag::CustomFieldsDropped) => self.custom_fields_dropped = true,
            Note::Flag(Flag::LivechatDataDropped) => self.livechat_data_dropped = true,
            Note::Flag(Flag::TagsCut) => self.tags_cut = true,
            Note::Total(Total::Muted, n) => max_opt(&mut self.muted_total, Some(*n)),
            Note::Total(Total::Unmuted, n) => max_opt(&mut self.unmuted_total, Some(*n)),
            Note::LastMessage(notes) => {
                for n in notes {
                    self.last_message.note(n);
                }
            }
            _ => {}
        }
    }

    fn merge(&mut self, o: &Self) {
        self.fname_cut |= o.fname_cut;
        self.topic_cut |= o.topic_cut;
        self.announcement_cut |= o.announcement_cut;
        self.description_cut |= o.description_cut;
        self.name_over |= o.name_over;
        self.e2e_key_id_over |= o.e2e_key_id_over;
        self.custom_fields_dropped |= o.custom_fields_dropped;
        self.livechat_data_dropped |= o.livechat_data_dropped;
        self.tags_cut |= o.tags_cut;
        max_opt(&mut self.muted_total, o.muted_total);
        max_opt(&mut self.unmuted_total, o.unmuted_total);
        self.last_message.merge(&o.last_message);
    }

    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The room's own marks and those of `lastMessage`.
    fn take_stored(v: &mut Value) -> Self {
        let last_message = take_last_message_marks(v);
        let mut m: Self = v
            .as_object_mut()
            .and_then(|o| o.remove(MARKS_KEY))
            .and_then(|m| serde_json::from_value(m).ok())
            .unwrap_or_default();
        m.last_message = last_message;
        m
    }

    /// Also drops what the walked room contradicts: a key the mark says was
    /// dropped is there, a total has no list or is not above its length.
    fn fit_to(&mut self, walked: &Value) {
        fit_last_message_marks(&mut self.last_message, walked);
        self.muted_total = fit_total(self.muted_total, walked, "muted");
        self.unmuted_total = fit_total(self.unmuted_total, walked, "unmuted");
        let has = |k: &str| walked.get(k).is_some();
        self.name_over &= !has("name");
        self.e2e_key_id_over &= !has("e2eKeyId");
        self.custom_fields_dropped &= !has("customFields");
        self.livechat_data_dropped &= !has("livechatData");
    }

    /// The room's own marks at its root, those of `lastMessage` in it.
    fn store(&self, v: &mut Value) {
        let own = Self {
            last_message: MessageMarks::default(),
            ..self.clone()
        };
        write_marks(v, &own);
        store_last_message_marks(v, &self.last_message);
    }
}

/// The stored marks of a record's `lastMessage`, taken out of it.
fn take_last_message_marks(v: &mut Value) -> MessageMarks {
    v.get_mut("lastMessage")
        .map(MessageMarks::take_stored)
        .unwrap_or_default()
}

/// A stored total of the list `key`: kept only above the length of the
/// walked list (a cut keeps the list, maybe empty).
fn fit_total(total: Option<u32>, walked: &Value, key: &str) -> Option<u32> {
    let len = walked.get(key).and_then(Value::as_array).map(Vec::len)?;
    total.filter(|n| *n as usize > len)
}

/// `m` fitted to the walked record's `lastMessage` (none without one).
/// `LAST_MESSAGE` keeps a light `md` and never drops it.
fn fit_last_message_marks(m: &mut MessageMarks, walked: &Value) {
    fit_message_marks(m, walked, "lastMessage");
    m.md_dropped = false;
}

/// `m` fitted to the walked record's message under `key` (none without one).
fn fit_message_marks(m: &mut MessageMarks, walked: &Value, key: &str) {
    match walked.get(key) {
        Some(lm) if lm.is_object() => m.fit_to(lm),
        _ => *m = MessageMarks::default(),
    }
}

fn store_last_message_marks(v: &mut Value, m: &MessageMarks) {
    if let Some(lm) = v.get_mut("lastMessage") {
        write_marks(lm, m);
    }
}

/// Marks of a [`crate::models::Subscription`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SubscriptionMarks {
    #[serde(skip_serializing_if = "is_false")]
    pub name_over: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub fname_cut: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub tunread_cut: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub custom_fields_dropped: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub old_keys_cut: bool,
}

impl Marks for SubscriptionMarks {
    fn note(&mut self, note: &Note) {
        match note {
            Note::Flag(Flag::NameOver) => self.name_over = true,
            Note::Flag(Flag::FnameCut) => self.fname_cut = true,
            Note::Flag(Flag::TunreadCut) => self.tunread_cut = true,
            Note::Flag(Flag::CustomFieldsDropped) => self.custom_fields_dropped = true,
            Note::Flag(Flag::OldKeysCut) => self.old_keys_cut = true,
            _ => {}
        }
    }

    fn merge(&mut self, o: &Self) {
        self.name_over |= o.name_over;
        self.fname_cut |= o.fname_cut;
        self.tunread_cut |= o.tunread_cut;
        self.custom_fields_dropped |= o.custom_fields_dropped;
        self.old_keys_cut |= o.old_keys_cut;
    }

    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// A name over its bound reads as `""`; dropped custom fields are gone.
    fn fit_to(&mut self, walked: &Value) {
        self.name_over &= walked.get("name").and_then(Value::as_str) == Some("");
        self.custom_fields_dropped &= walked.get("customFields").is_none();
    }
}

/// Marks of a [`crate::models::User`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UserMarks {
    #[serde(skip_serializing_if = "is_false")]
    pub name_cut: bool,
    /// The nickname was cut: only the nickname is read-only (it is not the
    /// name the typing identity or the name lock read).
    #[serde(skip_serializing_if = "is_false")]
    pub nickname_cut: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub username_over: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub status_text_cut: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub bio_cut: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub custom_fields_dropped: bool,
}

impl Marks for UserMarks {
    fn note(&mut self, note: &Note) {
        match note {
            Note::Flag(Flag::NameCut) => self.name_cut = true,
            Note::Flag(Flag::NicknameCut) => self.nickname_cut = true,
            Note::Flag(Flag::UsernameOver) => self.username_over = true,
            Note::Flag(Flag::StatusTextCut) => self.status_text_cut = true,
            Note::Flag(Flag::BioCut) => self.bio_cut = true,
            Note::Flag(Flag::CustomFieldsDropped) => self.custom_fields_dropped = true,
            _ => {}
        }
    }

    fn merge(&mut self, o: &Self) {
        self.name_cut |= o.name_cut;
        self.nickname_cut |= o.nickname_cut;
        self.username_over |= o.username_over;
        self.status_text_cut |= o.status_text_cut;
        self.bio_cut |= o.bio_cut;
        self.custom_fields_dropped |= o.custom_fields_dropped;
    }

    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// A username over its bound and dropped custom fields are gone.
    fn fit_to(&mut self, walked: &Value) {
        self.username_over &= walked.get("username").is_none();
        self.custom_fields_dropped &= walked.get("customFields").is_none();
    }
}

/// Marks of a [`crate::models::admin::AdminUser`]: a user's, the cut
/// registration reason, a cut roles or e-mail list, and the count of rooms
/// past those kept.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AdminUserMarks {
    #[serde(flatten)]
    pub user: UserMarks,
    #[serde(skip_serializing_if = "is_false")]
    pub reason_cut: bool,
    /// Not every role the server listed is kept: the roles must not be sent
    /// back (the server replaces the list).
    #[serde(skip_serializing_if = "is_false")]
    pub roles_cut: bool,
    /// An e-mail entry was dropped: the shown address may not be the first.
    #[serde(skip_serializing_if = "is_false")]
    pub email_dropped: bool,
    /// The user's rooms as the server listed them, when not all are kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rooms_total: Option<u32>,
}

impl Marks for AdminUserMarks {
    fn note(&mut self, note: &Note) {
        match note {
            Note::Flag(Flag::ReasonCut) => self.reason_cut = true,
            Note::Flag(Flag::RolesCut) => self.roles_cut = true,
            Note::Flag(Flag::EmailDropped) => self.email_dropped = true,
            Note::Total(Total::Rooms, n) => max_opt(&mut self.rooms_total, Some(*n)),
            n => self.user.note(n),
        }
    }

    fn merge(&mut self, o: &Self) {
        self.user.merge(&o.user);
        self.reason_cut |= o.reason_cut;
        self.roles_cut |= o.roles_cut;
        self.email_dropped |= o.email_dropped;
        max_opt(&mut self.rooms_total, o.rooms_total);
    }

    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn fit_to(&mut self, walked: &Value) {
        self.user.fit_to(walked);
        self.rooms_total = fit_total(self.rooms_total, walked, "rooms");
    }
}

/// No marks: a record none of whose cuts a consumer reads (the
/// member-written records of commit 6d, `gated_model!`).
impl Marks for () {
    fn note(&mut self, _: &Note) {}

    fn merge(&mut self, _: &Self) {}

    fn is_empty(&self) -> bool {
        true
    }
}

/// Marks of a moderation report or a reported message: only those of its
/// `message` (a `Class::Record` of `MESSAGE`), which the model's
/// [`Bounded::from_walked`] moves into `message.bounded` (the moderation
/// card reads them). These records are never cached.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReportMarks {
    #[serde(skip)]
    pub message: MessageMarks,
}

impl Marks for ReportMarks {
    fn note(&mut self, note: &Note) {
        if let Note::LastMessage(notes) = note {
            for n in notes {
                self.message.note(n);
            }
        }
    }

    fn merge(&mut self, o: &Self) {
        self.message.merge(&o.message);
    }

    fn is_empty(&self) -> bool {
        self.message.is_empty()
    }

    fn fit_to(&mut self, walked: &Value) {
        fit_message_marks(&mut self.message, walked, "message");
    }
}

/// Marks of an uploaded file of a files list ([`crate::models::FileItem`]):
/// whether its encrypted metadata (`content`) was over its bound and
/// dropped. Never cached.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FileMarks {
    #[serde(skip)]
    pub content_dropped: bool,
}

impl Marks for FileMarks {
    fn note(&mut self, note: &Note) {
        if let Note::Flag(Flag::EncryptedTooLarge) = note {
            self.content_dropped = true;
        }
    }

    fn merge(&mut self, o: &Self) {
        self.content_dropped |= o.content_dropped;
    }

    fn is_empty(&self) -> bool {
        !self.content_dropped
    }
}

/// Marks of a [`crate::models::Inquiry`]: only those of its light last
/// message, which `Inquiry`'s [`Bounded::from_walked`] moves into
/// `last_message.bounded` (an inquiry has no marks of its own).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct InquiryMarks {
    /// The marks of `lastMessage` (stored under its own key, not here).
    #[serde(skip)]
    pub last_message: MessageMarks,
}

impl Marks for InquiryMarks {
    fn note(&mut self, note: &Note) {
        if let Note::LastMessage(notes) = note {
            for n in notes {
                self.last_message.note(n);
            }
        }
    }

    fn merge(&mut self, o: &Self) {
        self.last_message.merge(&o.last_message);
    }

    fn is_empty(&self) -> bool {
        self.last_message.is_empty()
    }

    fn take_stored(v: &mut Value) -> Self {
        if let Some(o) = v.as_object_mut() {
            o.remove(MARKS_KEY);
        }
        Self {
            last_message: take_last_message_marks(v),
        }
    }

    fn fit_to(&mut self, walked: &Value) {
        fit_last_message_marks(&mut self.last_message, walked);
    }

    fn store(&self, v: &mut Value) {
        store_last_message_marks(v, &self.last_message);
    }
}
