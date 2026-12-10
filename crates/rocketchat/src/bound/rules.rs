//! The rule tables (design §3.4), one per model type, keyed by JSON key.
//! Every serde field of a gated model has a rule here; a key without one is
//! removed by the walk.

use serde_json::Value;

use super::walk::MAX_REACTION_USERS;
use super::{
    Class, Elem, Fixed, Flag, Keep, ListRule, MAX_CONTENT_WEIGHT, MAX_CUSTOM_FIELDS_WEIGHT, MAX_ID,
    MAX_KEY, MAX_KEY_ID, MAX_LABEL, MAX_NAME_LIST, MAX_OMNICHANNEL_REF_WEIGHT, MAX_PROSE, MAX_TEXT,
    MAX_TOKEN, MAX_URL, MAX_USERNAME, Mark, Over, PREVIEW_CARD_KEYS, PREVIEW_META_KEYS, Profile,
    Rule, Short, Slot, Table, Total,
};

const fn r(key: &'static str, field: &'static str, class: Class, bound: usize, slot: Slot) -> Rule {
    Rule::new(key, field, class, bound, slot)
}

const ID: Class = Class::Id;
const TOKEN: Class = Class::Token;
const URL: Class = Class::Url;
const LABEL: Class = Class::Label;
const BOOL: Class = Class::Fixed(Fixed::Bool);
const UINT: Class = Class::Fixed(Fixed::UInt);
const DATE: Class = Class::Fixed(Fixed::Date);
const KIB: usize = 1024;

/// `u`: an author id over 255 bytes becomes empty (an unknown author, shown by name).
pub static AUTHOR: Table = Table {
    name: "AUTHOR",
    model: "UserRef",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Empty),
        r(
            "username",
            "username",
            Class::Username,
            MAX_USERNAME,
            Slot::Opt,
        ),
        r("name", "name", LABEL, MAX_LABEL, Slot::Opt),
    ],
};

/// `editedBy`, `pinnedBy`: a reference with an over-long id is absent.
pub static USER_REF: Table = Table {
    name: "USER_REF",
    model: "UserRef",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r(
            "username",
            "username",
            Class::Username,
            MAX_USERNAME,
            Slot::Opt,
        ),
        r("name", "name", LABEL, MAX_LABEL, Slot::Opt),
    ],
};

pub static ID_REF: Table = Table {
    name: "ID_REF",
    model: "IdRef",
    rules: &[r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry)],
};

pub static MENTION: Table = Table {
    name: "MENTION",
    model: "Mention",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r("type", "kind", TOKEN, MAX_TOKEN, Slot::Opt),
        r(
            "username",
            "username",
            Class::Username,
            MAX_USERNAME,
            Slot::Opt,
        ),
        r("name", "name", LABEL, MAX_LABEL, Slot::Opt),
        r("fname", "fname", LABEL, MAX_LABEL, Slot::Opt),
    ],
};

pub static CHANNEL_REF: Table = Table {
    name: "CHANNEL_REF",
    model: "ChannelRef",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r("name", "name", ID, MAX_ID, Slot::Opt),
        r("fname", "fname", LABEL, MAX_LABEL, Slot::Opt),
    ],
};

/// `file`, `files[]`.
pub static FILE_INFO: Table = Table {
    name: "FILE_INFO",
    model: "FileInfo",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r("name", "name", Class::LabelBytes, KIB, Slot::Req),
        r("type", "mime", TOKEN, MAX_TOKEN, Slot::Opt),
        r("size", "size", UINT, 0, Slot::Opt),
        r("format", "format", TOKEN, MAX_TOKEN, Slot::Opt),
        r("typeGroup", "type_group", TOKEN, MAX_TOKEN, Slot::Opt),
    ],
};

pub static URL_HEADERS: Table = Table {
    name: "URL_HEADERS",
    model: "UrlHeaders",
    rules: &[
        r("contentType", "content_type", TOKEN, MAX_TOKEN, Slot::Opt),
        r(
            "contentLength",
            "content_length",
            TOKEN,
            MAX_TOKEN,
            Slot::Opt,
        ),
    ],
};

/// `urls[]`: an entry whose `url` is over 8 KiB is dropped.
pub static MESSAGE_URL: Table = Table {
    name: "MESSAGE_URL",
    model: "MessageUrl",
    rules: &[
        r("url", "url", URL, MAX_URL, Slot::Req).over(Over::DropEntry),
        r("source", "source", URL, MAX_URL, Slot::Opt),
        r("meta", "meta", Class::UrlMeta, 0, Slot::Opt),
        r(
            "headers",
            "headers",
            Class::Object(&URL_HEADERS),
            0,
            Slot::Opt,
        ),
        r("parsedUrl", "parsed_url", Class::Value, 16 * KIB, Slot::Any),
        r("ignoreParse", "ignore_parse", BOOL, 0, Slot::Opt),
    ],
};

pub static DIMENSIONS: Table = Table {
    name: "DIMENSIONS",
    model: "Dimensions",
    rules: &[
        r("width", "width", Class::Fixed(Fixed::U32), 0, Slot::Req),
        r("height", "height", Class::Fixed(Fixed::U32), 0, Slot::Req),
    ],
};

pub static ATTACHMENT_FIELD: Table = Table {
    name: "ATTACHMENT_FIELD",
    model: "AttachmentField",
    rules: &[
        r("title", "title", LABEL, 1000, Slot::Req),
        r("value", "value", Class::FieldValue, 16 * KIB, Slot::Any),
        r("short", "short", BOOL, 0, Slot::Opt),
    ],
};

static FIELDS: ListRule = ListRule {
    elem: Elem::Object(&ATTACHMENT_FIELD),
    max: 64,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: false,
    shown: None,
};

/// `attachments[]`, nested to depth 4 (128 per level, 512 in a record).
pub static ATTACHMENT: Table = Table {
    name: "ATTACHMENT",
    model: "MessageAttachment",
    rules: &ATTACHMENT_RULES,
};

/// A static, not a const: the table nests itself.
static ATTACHMENT_RULES: [Rule; 39] = [
    r("id", "id", ID, MAX_ID, Slot::Opt),
    r("type", "kind", TOKEN, MAX_TOKEN, Slot::Opt),
    r("title", "title", LABEL, 1000, Slot::Opt),
    r("title_link", "title_link", URL, MAX_URL, Slot::Opt),
    r(
        "title_link_download",
        "title_link_download",
        BOOL,
        0,
        Slot::Lenient,
    ),
    r("text", "text", Class::Text, MAX_TEXT, Slot::Opt)
        .mark(Mark::AttachmentCut)
        .drops("md"),
    r("pretext", "pretext", Class::Prose, MAX_PROSE, Slot::Opt),
    r(
        "description",
        "description",
        Class::Text,
        MAX_TEXT,
        Slot::Opt,
    )
    .mark(Mark::AttachmentCut)
    .drops("descriptionMd"),
    r(
        "descriptionMd",
        "description_md",
        Class::Md,
        0,
        Slot::Lenient,
    ),
    r("md", "md", Class::Md, 0, Slot::Lenient),
    r("image_url", "image_url", URL, MAX_URL, Slot::Opt),
    r(
        "image_dimensions",
        "image_dimensions",
        Class::Object(&DIMENSIONS),
        0,
        Slot::Lenient,
    ),
    r(
        "image_preview",
        "image_preview",
        Class::Blob,
        64 * KIB,
        Slot::Opt,
    ),
    r("image_type", "image_type", TOKEN, MAX_TOKEN, Slot::Opt),
    r("image_size", "image_size", UINT, 0, Slot::Lenient),
    r("image_alt", "image_alt", LABEL, 1000, Slot::Opt),
    r("thumb_url", "thumb_url", URL, MAX_URL, Slot::Opt),
    r("audio_url", "audio_url", URL, MAX_URL, Slot::Opt),
    r("audio_type", "audio_type", TOKEN, MAX_TOKEN, Slot::Opt),
    r("audio_size", "audio_size", UINT, 0, Slot::Lenient),
    r("video_url", "video_url", URL, MAX_URL, Slot::Opt),
    r("video_type", "video_type", TOKEN, MAX_TOKEN, Slot::Opt),
    r("video_size", "video_size", UINT, 0, Slot::Lenient),
    r("color", "color", TOKEN, MAX_TOKEN, Slot::Opt),
    r("author_name", "author_name", LABEL, MAX_LABEL, Slot::Opt),
    r("author_icon", "author_icon", URL, MAX_URL, Slot::Opt),
    r("author_link", "author_link", URL, MAX_URL, Slot::Opt),
    r("message_link", "message_link", URL, MAX_URL, Slot::Opt),
    r("ts", "ts", DATE, 0, Slot::Lenient),
    r("fields", "fields", Class::List(&FIELDS), 0, Slot::Lenient),
    r("collapsed", "collapsed", BOOL, 0, Slot::Lenient),
    r(
        "attachments",
        "attachments",
        Class::Attachments(&ATTACHMENT),
        0,
        Slot::Lenient,
    ),
    r("format", "format", TOKEN, MAX_TOKEN, Slot::Opt),
    r("size", "size", UINT, 0, Slot::Lenient),
    r("fileId", "file_id", ID, MAX_ID, Slot::Opt),
    r("actions", "actions", Class::Value, 16 * KIB, Slot::Any),
    r("encryption", "encryption", Class::Value, 4 * KIB, Slot::Any),
    r("hashes", "hashes", Class::Value, KIB, Slot::Any),
    r("content", "content", Class::Value, MAX_TEXT, Slot::Any),
];

/// `transferredBy`, `transferredTo` of `transferData`.
pub static TRANSFER_ACTOR: Table = Table {
    name: "TRANSFER_ACTOR",
    model: "TransferActor",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r(
            "username",
            "username",
            Class::Username,
            MAX_USERNAME,
            Slot::Opt,
        ),
        r("name", "name", LABEL, MAX_LABEL, Slot::Opt),
        r("userType", "user_type", TOKEN, MAX_TOKEN, Slot::Opt),
    ],
};

pub static DEPARTMENT_REF: Table = Table {
    name: "DEPARTMENT_REF",
    model: "DepartmentRef",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r("name", "name", LABEL, MAX_LABEL, Slot::Opt),
    ],
};

pub static TRANSFER_DATA: Table = Table {
    name: "TRANSFER_DATA",
    model: "TransferData",
    rules: &[
        r(
            "transferredBy",
            "transferred_by",
            Class::Object(&TRANSFER_ACTOR),
            0,
            Slot::Lenient,
        ),
        r(
            "transferredTo",
            "transferred_to",
            Class::Object(&TRANSFER_ACTOR),
            0,
            Slot::Lenient,
        ),
        r("scope", "scope", TOKEN, MAX_TOKEN, Slot::Lenient),
        r("comment", "comment", Class::Prose, MAX_PROSE, Slot::Lenient),
        r(
            "nextDepartment",
            "next_department",
            Class::Object(&DEPARTMENT_REF),
            0,
            Slot::Lenient,
        ),
        r(
            "previousDepartment",
            "previous_department",
            Class::Value,
            16 * KIB,
            Slot::Any,
        ),
        r(
            "prevDepartment",
            "prev_department",
            LABEL,
            MAX_LABEL,
            Slot::Lenient,
        ),
        r(
            "department",
            "department",
            Class::Object(&DEPARTMENT_REF),
            0,
            Slot::Lenient,
        ),
        r("ts", "ts", DATE, 0, Slot::Lenient),
    ],
};

static E2E_USERS: ListRule = ListRule {
    elem: Elem::Str(Class::Username, MAX_USERNAME),
    max: 64,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: false,
    shown: None,
};

static E2E_CHANNELS: ListRule = ListRule {
    elem: Elem::Str(Class::Id, MAX_ID),
    max: 64,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: false,
    shown: None,
};

pub static E2E_MENTIONS: Table = Table {
    name: "E2E_MENTIONS",
    model: "E2eMentions",
    rules: &[
        r(
            "e2eUserMentions",
            "e2e_user_mentions",
            Class::List(&E2E_USERS),
            0,
            Slot::Req,
        ),
        r(
            "e2eChannelMentions",
            "e2e_channel_mentions",
            Class::List(&E2E_CHANNELS),
            0,
            Slot::Req,
        ),
    ],
};

static REACTION_USERS: ListRule = ListRule {
    elem: Elem::Str(Class::Username, MAX_USERNAME),
    max: MAX_REACTION_USERS,
    keep: Keep::Tail,
    total: None,
    mark: None,
    id_cost: true,
    shown: None,
};

/// A reaction's `names`: the reaction walk takes them at the indexes it
/// kept of `usernames` and cuts each to a LABEL (a list walk would drop an
/// over-long entry of a cut class instead).
static REACTION_NAMES: ListRule = ListRule {
    elem: Elem::Str(Class::Label, MAX_LABEL),
    max: MAX_REACTION_USERS,
    keep: Keep::Tail,
    total: None,
    mark: None,
    id_cost: true,
    shown: None,
};

/// A value of `reactions`, walked by [`Class::Reactions`]: the tail of the
/// usernames that are not over-long, `names` at the same indexes.
pub static REACTION: Table = Table {
    name: "REACTION",
    model: "Reaction",
    rules: &[
        r(
            "usernames",
            "usernames",
            Class::List(&REACTION_USERS),
            0,
            Slot::Req,
        ),
        r("names", "names", Class::List(&REACTION_NAMES), 0, Slot::Opt),
    ],
};

static REPLIES: ListRule = ListRule {
    elem: Elem::Str(Class::Id, MAX_ID),
    max: 20_000,
    keep: Keep::Tail,
    total: Some(Total::Replies),
    mark: None,
    id_cost: true,
    shown: None,
};

static STARRED: ListRule = ListRule {
    elem: Elem::Object(&ID_REF),
    max: 20_000,
    keep: Keep::Tail,
    total: Some(Total::Starred),
    mark: None,
    id_cost: true,
    shown: None,
};

static MENTIONS: ListRule = ListRule {
    elem: Elem::Object(&MENTION),
    max: 4096,
    keep: Keep::Head,
    total: None,
    mark: Some(Flag::MentionsCut),
    id_cost: true,
    shown: None,
};

static CHANNELS: ListRule = ListRule {
    elem: Elem::Object(&CHANNEL_REF),
    max: 4096,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: true,
    shown: None,
};

static FILES: ListRule = ListRule {
    elem: Elem::Object(&FILE_INFO),
    max: 64,
    keep: Keep::Head,
    total: None,
    mark: Some(Flag::PartHidden),
    id_cost: false,
    shown: None,
};

static URLS: ListRule = ListRule {
    elem: Elem::Object(&MESSAGE_URL),
    max: 100,
    keep: Keep::Head,
    total: None,
    mark: Some(Flag::PartHidden),
    id_cost: false,
    shown: Some(url_shown),
};

/// A `urls[]` entry the client shows as a card: not `ignoreParse`, with a
/// non-blank title, description or image under the preview's keys
/// ([`PREVIEW_CARD_KEYS`]; the site keys alone make no card) or an image
/// `headers.contentType`.
fn url_shown(v: &Value) -> bool {
    let meta = v.get("meta").and_then(Value::as_object).is_some_and(|m| {
        PREVIEW_META_KEYS[..PREVIEW_CARD_KEYS].iter().any(|k| {
            m.get(*k)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
        })
    });
    let image = v
        .get("headers")
        .and_then(|h| h.get("contentType"))
        .and_then(Value::as_str)
        .is_some_and(|c| c.starts_with("image/"));
    v.get("ignoreParse").and_then(Value::as_bool) != Some(true) && (meta || image)
}

const HIDDEN: Option<Flag> = Some(Flag::PartHidden);

/// `Message` (design §3.4), with the weight order of §3.3.4.
pub static MESSAGE_TABLE: Table = Table {
    name: "MESSAGE",
    model: "Message",
    rules: MESSAGE_RULES,
};

const MESSAGE_RULES: &[Rule] = &[
    // 1: identity and small fields.
    r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
    r("rid", "rid", ID, MAX_ID, Slot::Req).over(Over::Refuse),
    r("tmid", "tmid", ID, MAX_ID, Slot::Opt).over(Over::Refuse),
    r("ts", "ts", DATE, 0, Slot::Lenient),
    r("u", "u", Class::Object(&AUTHOR), 0, Slot::Lenient),
    r("t", "t", TOKEN, MAX_TOKEN, Slot::Opt).over(Over::CutChars(64)),
    r("tshow", "tshow", BOOL, 0, Slot::Lenient),
    r("tcount", "tcount", UINT, 0, Slot::Lenient),
    r("tlm", "tlm", DATE, 0, Slot::Lenient),
    r("drid", "drid", ID, MAX_ID, Slot::Opt),
    r("dcount", "dcount", UINT, 0, Slot::Lenient),
    r("dlm", "dlm", DATE, 0, Slot::Lenient),
    r("pinned", "pinned", BOOL, 0, Slot::Lenient),
    r("pinnedAt", "pinned_at", DATE, 0, Slot::Lenient),
    r(
        "pinnedBy",
        "pinned_by",
        Class::Object(&USER_REF),
        0,
        Slot::Lenient,
    ),
    r("editedAt", "edited_at", DATE, 0, Slot::Lenient),
    r(
        "editedBy",
        "edited_by",
        Class::Object(&USER_REF),
        0,
        Slot::Lenient,
    ),
    r("groupable", "groupable", BOOL, 0, Slot::Lenient),
    r("alias", "alias", LABEL, MAX_LABEL, Slot::Opt),
    r("avatar", "avatar", URL, MAX_URL, Slot::Opt),
    r("emoji", "emoji", TOKEN, MAX_TOKEN, Slot::Opt),
    r("e2e", "e2e", TOKEN, 64, Slot::Opt),
    r("_hidden", "hidden", BOOL, 0, Slot::Opt),
    r("_updatedAt", "updated_at", DATE, 0, Slot::Lenient),
    r("role", "role", TOKEN, MAX_TOKEN, Slot::Opt),
    r("unread", "unread", BOOL, 0, Slot::Opt),
    r("temp", "temp", BOOL, 0, Slot::Opt),
    r("token", "token", TOKEN, MAX_TOKEN, Slot::Lenient),
    r(
        "transcriptRequested",
        "transcript_requested",
        BOOL,
        0,
        Slot::Lenient,
    ),
    // 2: the texts.
    r("msg", "msg", Class::Text, MAX_TEXT, Slot::Opt)
        .mark(Mark::TextCut)
        .drops("md")
        .order(2, Short::Keep),
    // Whole up to its weight cap (its JSON bound does not bound its weight).
    r("content", "content", Class::Value, MAX_TEXT, Slot::Any)
        .mark(Mark::Flag(Flag::EncryptedTooLarge))
        .order(2, Short::Capped(MAX_CONTENT_WEIGHT)),
    // 3: membership lists, tails within a shared 2 MiB.
    r(
        "reactions",
        "reactions",
        Class::Reactions(&REACTION),
        0,
        Slot::Lenient,
    )
    .order(3, Short::Tail),
    r(
        "replies",
        "replies",
        Class::List(&REPLIES),
        0,
        Slot::Lenient,
    )
    .order(3, Short::Tail),
    r(
        "starred",
        "starred",
        Class::List(&STARRED),
        0,
        Slot::Lenient,
    )
    .order(3, Short::Tail),
    // 4: references, heads within a shared 512 KiB.
    r(
        "mentions",
        "mentions",
        Class::List(&MENTIONS),
        0,
        Slot::Lenient,
    )
    .order(4, Short::Head),
    r(
        "channels",
        "channels",
        Class::List(&CHANNELS),
        0,
        Slot::Lenient,
    )
    .order(4, Short::Head),
    // 5: the body tree.
    r("md", "md", Class::Md, 0, Slot::Lenient)
        .mark(Mark::Flag(Flag::MdDropped))
        .order(5, Short::Drop(Some(Flag::MdDropped))),
    // 6: attachments in order.
    r(
        "attachments",
        "attachments",
        Class::Attachments(&ATTACHMENT),
        0,
        Slot::Lenient,
    )
    .order(6, Short::Attachments),
    // 7-9: displayed parts dropped past the budget.
    r("files", "files", Class::List(&FILES), 0, Slot::Lenient).order(7, Short::Fit(HIDDEN)),
    r("file", "file", Class::Object(&FILE_INFO), 0, Slot::Lenient)
        .mark(Mark::Flag(Flag::PartHidden))
        .order(7, Short::Drop(HIDDEN)),
    r("urls", "urls", Class::List(&URLS), 0, Slot::Lenient).order(8, Short::Fit(HIDDEN)),
    r("blocks", "blocks", Class::Value, 256 * KIB, Slot::Any)
        .mark(Mark::Flag(Flag::PartHidden))
        .order(9, Short::Drop(HIDDEN)),
    // 10: values that are not displayed.
    r("bot", "bot", Class::Value, 4 * KIB, Slot::Any).order(10, Short::Drop(None)),
    r(
        "customFields",
        "custom_fields",
        Class::Value,
        64 * KIB,
        Slot::Any,
    )
    .order(10, Short::Drop(None)),
    r(
        "e2eMentions",
        "e2e_mentions",
        Class::Object(&E2E_MENTIONS),
        0,
        Slot::Lenient,
    )
    .order(10, Short::Drop(None)),
    r(
        "transferData",
        "transfer_data",
        Class::Object(&TRANSFER_DATA),
        0,
        Slot::Lenient,
    )
    .order(10, Short::Drop(None)),
    r(
        "priorityData",
        "priority_data",
        Class::Value,
        16 * KIB,
        Slot::Any,
    )
    .order(10, Short::Drop(None)),
    r("slaData", "sla_data", Class::Value, 16 * KIB, Slot::Any).order(10, Short::Drop(None)),
    r(
        "navigation",
        "navigation",
        Class::Value,
        16 * KIB,
        Slot::Any,
    )
    .order(10, Short::Drop(None)),
    r(
        "requestData",
        "request_data",
        Class::Value,
        16 * KIB,
        Slot::Any,
    )
    .order(10, Short::Drop(None)),
    r("comment", "comment", Class::Prose, MAX_PROSE, Slot::Lenient).order(10, Short::Drop(None)),
];

/// A message as the timeline holds it: 8 MiB of weight, its capped
/// `content` apart (so at most about 9 MiB).
pub static MESSAGE: Profile = Profile {
    name: "MESSAGE",
    table: &MESSAGE_TABLE,
    budget: 8 << 20,
    shares: &[(3, 2 << 20), (4, 512 << 10)],
    pruned: None,
};

// ===== Derived tables =====

const fn str_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

const fn find(rules: &[Rule], key: &str) -> Option<Rule> {
    let mut i = 0;
    while i < rules.len() {
        if str_eq(rules[i].key, key) {
            return Some(rules[i]);
        }
        i += 1;
    }
    None
}

const fn listed(keys: &[&str], key: &str) -> bool {
    let mut i = 0;
    while i < keys.len() {
        if str_eq(keys[i], key) {
            return true;
        }
        i += 1;
    }
    false
}

/// `base` (of `N` rules) with each rule of `with` in place of the rule of
/// its key; with `keep`, every other rule whose key is not in `keep` is
/// [`Rule::omitted`]. Checked when compiled: `with` and `keep` name keys of `base`.
const fn derive<const N: usize>(base: &[Rule], with: &[Rule], keep: Option<&[&str]>) -> [Rule; N] {
    assert!(base.len() == N);
    let mut j = 0;
    while j < with.len() {
        assert!(find(base, with[j].key).is_some());
        j += 1;
    }
    if let Some(k) = keep {
        let mut j = 0;
        while j < k.len() {
            assert!(find(base, k[j]).is_some());
            j += 1;
        }
    }
    let mut out = [Rule::new("", "", Class::Exempt, 0, Slot::Any); N];
    let mut i = 0;
    while i < N {
        let b = base[i];
        out[i] = match find(with, b.key) {
            Some(w) => w,
            None => match keep {
                Some(k) if !listed(k, b.key) => b.omitted(),
                _ => b,
            },
        };
        i += 1;
    }
    out
}

/// The rule of `key` in `base`; checked when compiled.
const fn rule_of(base: &[Rule], key: &str) -> Rule {
    match find(base, key) {
        Some(r) => r,
        None => panic!("no rule of this key"),
    }
}

/// A display variant's table (`N` rules): the rules of `base` whose key is
/// in `keep`, in `base`'s order, each rule of `with` in place of the rule of
/// its key, then `extra`, the keys `base` lacks. The keys `keep` leaves out
/// are not in the table at all (the walk removes them as unknown keys), so
/// each rule names a field of the variant. Checked when compiled: `keep` and
/// `with` name keys of `base`, `with` only kept ones, no key twice, no key of
/// `extra` in `base`, and `N` is `keep` plus `extra`.
const fn extend<const N: usize>(
    base: &[Rule],
    keep: &[&str],
    with: &[Rule],
    extra: &[Rule],
) -> [Rule; N] {
    assert!(N == keep.len() + extra.len());
    let mut j = 0;
    while j < keep.len() {
        assert!(find(base, keep[j]).is_some());
        let mut k = j + 1;
        while k < keep.len() {
            assert!(!str_eq(keep[j], keep[k]));
            k += 1;
        }
        j += 1;
    }
    let mut j = 0;
    while j < with.len() {
        assert!(listed(keep, with[j].key));
        let mut k = j + 1;
        while k < with.len() {
            assert!(!str_eq(with[j].key, with[k].key));
            k += 1;
        }
        j += 1;
    }
    let mut j = 0;
    while j < extra.len() {
        assert!(find(base, extra[j].key).is_none());
        let mut k = j + 1;
        while k < extra.len() {
            assert!(!str_eq(extra[j].key, extra[k].key));
            k += 1;
        }
        j += 1;
    }
    let mut out = [Rule::new("", "", Class::Exempt, 0, Slot::Any); N];
    let mut n = 0;
    let mut i = 0;
    while i < base.len() {
        let b = base[i];
        if listed(keep, b.key) {
            out[n] = match find(with, b.key) {
                Some(w) => w,
                None => b,
            };
            n += 1;
        }
        i += 1;
    }
    let mut j = 0;
    while j < extra.len() {
        out[n] = extra[j];
        n += 1;
        j += 1;
    }
    out
}

/// Whether each share of `p` is the order of a list `p`'s table trims to
/// it (a head or a tail): a share whose order names no such rule limits nothing.
pub(super) const fn shares_named(p: &Profile) -> bool {
    let mut s = 0;
    while s < p.shares.len() {
        let order = p.shares[s].0;
        let mut found = false;
        let mut i = 0;
        while i < p.table.rules.len() {
            let r = &p.table.rules[i];
            if r.order == order
                && !r.omit
                && matches!(r.short, Short::Head | Short::Tail)
                && matches!(r.class, Class::List(_) | Class::Reactions(_))
            {
                found = true;
            }
            i += 1;
        }
        if !found {
            return false;
        }
        s += 1;
    }
    true
}

#[cfg(test)]
pub(super) fn extend_for_tests<const N: usize>(
    base: &[Rule],
    keep: &[&str],
    with: &[Rule],
    extra: &[Rule],
) -> [Rule; N] {
    extend(base, keep, with, extra)
}

// ===== OUTBOX =====

/// Local outbox and scheduled rows: a `Message` whose `msg` is not cut up to
/// 16 MiB (the user's own unsent text).
pub static OUTBOX_TABLE: Table = Table {
    name: "OUTBOX",
    model: "Message",
    rules: &OUTBOX_RULES,
};

static OUTBOX_RULES: [Rule; MESSAGE_RULES.len()] = derive(
    MESSAGE_RULES,
    &[r("msg", "msg", Class::Text, 16 << 20, Slot::Opt)
        .mark(Mark::TextCut)
        .drops("md")
        .order(2, Short::Keep)],
    None,
);

/// 16 MiB of `msg` (never cut: local data, U7) plus the message budget.
pub static OUTBOX: Profile = Profile {
    name: "OUTBOX",
    table: &OUTBOX_TABLE,
    budget: 24 << 20,
    shares: &[(3, 2 << 20), (4, 512 << 10)],
    pruned: None,
};

// ===== PLAINTEXT =====

/// The decrypted plaintext of an E2E message (`e2e::DecryptedMessage`, read
/// by hand: `msg`, else the legacy `text`, `attachments`, `files`, `file`;
/// everything else of it is ignored). No identifiers; any cut or drop sets
/// `payload_pruned`.
pub static PLAINTEXT_TABLE: Table = Table {
    name: "PLAINTEXT",
    model: "DecryptedMessage",
    rules: &[
        r("msg", "msg", Class::Text, MAX_TEXT, Slot::Lenient)
            .mark(Mark::TextCut)
            .order(2, Short::Keep),
        r("text", "msg", Class::Text, MAX_TEXT, Slot::Lenient)
            .mark(Mark::TextCut)
            .order(2, Short::Keep),
        r(
            "attachments",
            "attachments",
            Class::Attachments(&ATTACHMENT),
            0,
            Slot::Lenient,
        )
        .order(6, Short::Attachments),
        r("files", "files", Class::List(&FILES), 0, Slot::Lenient).order(7, Short::Fit(HIDDEN)),
        r("file", "file", Class::Object(&FILE_INFO), 0, Slot::Lenient)
            .mark(Mark::Flag(Flag::PartHidden))
            .order(7, Short::Drop(HIDDEN)),
    ],
};

pub static PLAINTEXT: Profile = Profile {
    name: "PLAINTEXT",
    table: &PLAINTEXT_TABLE,
    budget: 8 << 20,
    shares: &[],
    pruned: Some(Flag::PayloadPruned),
};

// ===== LAST_MESSAGE (design §3.3.5) =====

/// `lastMessage.mentions[]`: the id and the username.
pub static LIGHT_MENTION: Table = Table {
    name: "LIGHT_MENTION",
    model: "Mention",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r(
            "username",
            "username",
            Class::Username,
            MAX_USERNAME,
            Slot::Opt,
        ),
        r("type", "kind", TOKEN, MAX_TOKEN, Slot::Opt).omitted(),
        r("name", "name", LABEL, MAX_LABEL, Slot::Opt).omitted(),
        r("fname", "fname", LABEL, MAX_LABEL, Slot::Opt).omitted(),
    ],
};

/// `lastMessage.file`, `lastMessage.files[0]`: id, name and type.
pub static LIGHT_FILE: Table = Table {
    name: "LIGHT_FILE",
    model: "FileInfo",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r("name", "name", Class::LabelBytes, KIB, Slot::Req),
        r("type", "mime", TOKEN, MAX_TOKEN, Slot::Opt),
        r("size", "size", UINT, 0, Slot::Opt).omitted(),
        r("format", "format", TOKEN, MAX_TOKEN, Slot::Opt).omitted(),
        r("typeGroup", "type_group", TOKEN, MAX_TOKEN, Slot::Opt).omitted(),
    ],
};

/// `lastMessage.attachments[0]`, without nesting: title, text and
/// description (their first 4 KiB), the media URLs and the type.
pub static LIGHT_ATTACHMENT: Table = Table {
    name: "LIGHT_ATTACHMENT",
    model: "MessageAttachment",
    rules: &LIGHT_ATTACHMENT_RULES,
};

static LIGHT_ATTACHMENT_RULES: [Rule; 39] = derive(
    &ATTACHMENT_RULES,
    &[
        r("title", "title", Class::Text, 4 * KIB, Slot::Opt),
        r("text", "text", Class::Text, 4 * KIB, Slot::Opt),
        r(
            "description",
            "description",
            Class::Text,
            4 * KIB,
            Slot::Opt,
        ),
    ],
    Some(&[
        "type",
        "title",
        "text",
        "description",
        "image_url",
        "video_url",
        "audio_url",
    ]),
);

static LIGHT_MENTIONS: ListRule = ListRule {
    elem: Elem::Object(&LIGHT_MENTION),
    max: 1024,
    keep: Keep::Head,
    total: None,
    mark: Some(Flag::MentionsCut),
    id_cost: true,
    shown: None,
};

static LIGHT_FILES: ListRule = ListRule {
    elem: Elem::Object(&LIGHT_FILE),
    max: 1,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: false,
    shown: None,
};

static LIGHT_ATTACHMENTS: ListRule = ListRule {
    elem: Elem::Object(&LIGHT_ATTACHMENT),
    max: 1,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: false,
    shown: None,
};

/// Characters of plain text the light `md` keeps.
pub const LIGHT_MD_CHARS: usize = 512;

/// `Room.lastMessage`: what its readers use (the room list preview, the
/// notification paths, the unread logic, the omnichannel rows); every other
/// field of `Message` is omitted without a mark. `msg` keeps its first
/// 4 KiB without dropping `md`: the light `md` is computed from the whole tree.
pub static LAST_MESSAGE_TABLE: Table = Table {
    name: "LAST_MESSAGE",
    model: "Message",
    rules: &LAST_MESSAGE_RULES,
};

static LAST_MESSAGE_RULES: [Rule; MESSAGE_RULES.len()] = derive(
    MESSAGE_RULES,
    &[
        r("msg", "msg", Class::Text, 4 * KIB, Slot::Opt)
            .mark(Mark::TextCut)
            .order(2, Short::Keep),
        r("content", "content", Class::Value, 64 * KIB, Slot::Any)
            .mark(Mark::Flag(Flag::EncryptedTooLarge))
            .order(2, Short::Drop(Some(Flag::EncryptedTooLarge))),
        r(
            "mentions",
            "mentions",
            Class::List(&LIGHT_MENTIONS),
            0,
            Slot::Lenient,
        )
        .order(4, Short::Head),
        r("md", "md", Class::MdPreview, LIGHT_MD_CHARS, Slot::Lenient).order(5, Short::Keep),
        r(
            "attachments",
            "attachments",
            Class::List(&LIGHT_ATTACHMENTS),
            0,
            Slot::Lenient,
        )
        .order(6, Short::Fit(None)),
        r(
            "files",
            "files",
            Class::List(&LIGHT_FILES),
            0,
            Slot::Lenient,
        )
        .order(7, Short::Fit(None)),
        r("file", "file", Class::Object(&LIGHT_FILE), 0, Slot::Lenient).order(7, Short::Drop(None)),
    ],
    Some(&[
        "_id",
        "rid",
        "ts",
        "_updatedAt",
        "u",
        "alias",
        "t",
        "tmid",
        "tshow",
        "e2e",
        "token",
        "unread",
    ]),
);

pub static LAST_MESSAGE: Profile = Profile {
    name: "LAST_MESSAGE",
    table: &LAST_MESSAGE_TABLE,
    budget: 512 << 10,
    shares: &[(4, 128 << 10)],
    pruned: None,
};

// ===== ROOM =====

const INT: Class = Class::Fixed(Fixed::Int);
const FLOAT: Class = Class::Fixed(Fixed::Float);

/// `usersWaitingForE2EKeys[]`.
pub static WAITING_USER: Table = Table {
    name: "WAITING_USER",
    model: "WaitingUser",
    rules: &[
        r("userId", "user_id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r("ts", "ts", DATE, 0, Slot::Lenient),
    ],
};

/// `responseBy` of an omnichannel room.
pub static RESPONSE_BY: Table = Table {
    name: "RESPONSE_BY",
    model: "ResponseBy",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r(
            "username",
            "username",
            Class::Username,
            MAX_USERNAME,
            Slot::Opt,
        ),
        r(
            "firstResponseTs",
            "first_response_ts",
            DATE,
            0,
            Slot::Lenient,
        ),
        r("lastMessageTs", "last_message_ts", DATE, 0, Slot::Lenient),
    ],
};

static MEMBERS: ListRule = ListRule {
    elem: Elem::Str(Class::Username, MAX_USERNAME),
    max: 1000,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: true,
    shown: None,
};

static MEMBER_IDS: ListRule = ListRule {
    elem: Elem::Str(Class::Id, MAX_ID),
    max: 1000,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: true,
    shown: None,
};

/// `muted`, `unmuted`: their tails within 256 KiB each (the count only
/// stops the walk past what that share can hold: 256 KiB of 1-byte names).
static MUTED: ListRule = ListRule {
    elem: Elem::Str(Class::Username, MAX_USERNAME),
    max: (256 << 10) / (1 + super::ID_ENTRY_COST),
    keep: Keep::Tail,
    total: Some(Total::Muted),
    mark: None,
    id_cost: true,
    shown: None,
};

static UNMUTED: ListRule = ListRule {
    elem: Elem::Str(Class::Username, MAX_USERNAME),
    max: (256 << 10) / (1 + super::ID_ENTRY_COST),
    keep: Keep::Tail,
    total: Some(Total::Unmuted),
    mark: None,
    id_cost: true,
    shown: None,
};

static WAITING: ListRule = ListRule {
    elem: Elem::Object(&WAITING_USER),
    max: 1000,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: false,
    shown: None,
};

/// `tags`: exact up to 1 KiB, at most 256; any dropped makes them read-only.
static TAGS: ListRule = ListRule {
    elem: Elem::Str(Class::Token, KIB),
    max: 256,
    keep: Keep::Head,
    total: None,
    mark: Some(Flag::TagsCut),
    id_cost: false,
    shown: None,
};

/// `Room` (design §3.4). Identity, names and flags are always kept, the
/// texts next; then the values whose absence the client acts on (each with
/// its mark), the member lists, the omnichannel values; `customFields` and
/// the light last message are apart from the room's budget.
pub static ROOM_TABLE: Table = Table {
    name: "ROOM",
    model: "Room",
    rules: ROOM_RULES,
};

const ROOM_RULES: &[Rule] = &[
    // 1: identity, names, flags, small fields.
    r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
    r("prid", "prid", ID, MAX_ID, Slot::Opt).over(Over::Refuse),
    r("teamId", "team_id", ID, MAX_ID, Slot::Opt).over(Over::Refuse),
    // Over its bound: "", an unknown type as today (`#[serde(other)]`).
    r("t", "t", TOKEN, MAX_TOKEN, Slot::Req).over(Over::Empty),
    r("name", "name", Class::NameList, MAX_NAME_LIST, Slot::Opt).mark(Mark::Flag(Flag::NameOver)),
    r("fname", "fname", LABEL, MAX_LABEL, Slot::Opt).mark(Mark::Flag(Flag::FnameCut)),
    r("ro", "ro", BOOL, 0, Slot::Opt),
    r("archived", "archived", BOOL, 0, Slot::Opt),
    r("encrypted", "encrypted", BOOL, 0, Slot::Opt),
    r(
        "e2eKeyId",
        "e2e_key_id",
        Class::KeyId,
        MAX_KEY_ID,
        Slot::Opt,
    )
    .mark(Mark::Flag(Flag::E2eKeyIdOver)),
    r("teamMain", "team_main", BOOL, 0, Slot::Opt),
    r("teamDefault", "team_default", BOOL, 0, Slot::Lenient),
    r("lm", "lm", DATE, 0, Slot::Lenient),
    r("msgs", "msgs", UINT, 0, Slot::Lenient),
    r("usersCount", "users_count", UINT, 0, Slot::Lenient),
    r("default", "default", BOOL, 0, Slot::Opt),
    r("featured", "featured", BOOL, 0, Slot::Opt),
    r("broadcast", "broadcast", BOOL, 0, Slot::Opt),
    r(
        "reactWhenReadOnly",
        "react_when_read_only",
        BOOL,
        0,
        Slot::Opt,
    ),
    r("joinCodeRequired", "join_code_required", BOOL, 0, Slot::Opt),
    r("avatarETag", "avatar_etag", TOKEN, MAX_TOKEN, Slot::Opt),
    r("u", "u", Class::Object(&USER_REF), 0, Slot::Lenient),
    r("ts", "ts", DATE, 0, Slot::Lenient),
    r("_updatedAt", "updated_at", DATE, 0, Slot::Lenient),
    r("federated", "federated", BOOL, 0, Slot::Opt),
    r("open", "open", BOOL, 0, Slot::Opt),
    r("departmentId", "department_id", ID, MAX_ID, Slot::Opt),
    r("onHold", "on_hold", BOOL, 0, Slot::Opt),
    r("queuedAt", "queued_at", DATE, 0, Slot::Lenient),
    r("closedAt", "closed_at", DATE, 0, Slot::Lenient),
    r("closer", "closer", TOKEN, MAX_TOKEN, Slot::Lenient),
    r(
        "closedBy",
        "closed_by",
        Class::Object(&USER_REF),
        0,
        Slot::Lenient,
    ),
    r(
        "waitingResponse",
        "waiting_response",
        BOOL,
        0,
        Slot::Lenient,
    ),
    r(
        "responseBy",
        "response_by",
        Class::Object(&RESPONSE_BY),
        0,
        Slot::Lenient,
    ),
    r("contactId", "contact_id", ID, MAX_ID, Slot::Lenient),
    r("priorityId", "priority_id", ID, MAX_ID, Slot::Lenient),
    r("priorityWeight", "priority_weight", INT, 0, Slot::Lenient),
    r("slaId", "sla_id", ID, MAX_ID, Slot::Lenient),
    r(
        "estimatedWaitingTimeQueue",
        "estimated_waiting_time_queue",
        INT,
        0,
        Slot::Lenient,
    ),
    r("verified", "verified", BOOL, 0, Slot::Lenient),
    r(
        "pdfTranscriptFileId",
        "pdf_transcript_file_id",
        ID,
        MAX_ID,
        Slot::Lenient,
    ),
    // 2: the room texts.
    r("topic", "topic", Class::Prose, MAX_PROSE, Slot::Opt)
        .mark(Mark::Flag(Flag::TopicCut))
        .order(2, Short::Keep),
    r(
        "announcement",
        "announcement",
        Class::Prose,
        MAX_PROSE,
        Slot::Opt,
    )
    .mark(Mark::Flag(Flag::AnnouncementCut))
    .order(2, Short::Keep),
    r(
        "description",
        "description",
        Class::Prose,
        MAX_PROSE,
        Slot::Opt,
    )
    .mark(Mark::Flag(Flag::DescriptionCut))
    .order(2, Short::Keep),
    // 4-5: values whose absence the client acts on, marked.
    r(
        "livechatData",
        "livechat_data",
        Class::Value,
        64 * KIB,
        Slot::Any,
    )
    .mark(Mark::Flag(Flag::LivechatDataDropped))
    .order(4, Short::Drop(Some(Flag::LivechatDataDropped))),
    r("tags", "tags", Class::List(&TAGS), 0, Slot::Lenient)
        .order(5, Short::Fit(Some(Flag::TagsCut))),
    // 6-9: member lists.
    r(
        "usernames",
        "usernames",
        Class::List(&MEMBERS),
        0,
        Slot::Opt,
    )
    .order(6, Short::Head),
    r("uids", "uids", Class::List(&MEMBER_IDS), 0, Slot::Opt).order(6, Short::Head),
    r(
        "usersWaitingForE2EKeys",
        "users_waiting_for_e2e_keys",
        Class::List(&WAITING),
        0,
        Slot::Lenient,
    )
    .order(7, Short::Head),
    r("muted", "muted", Class::List(&MUTED), 0, Slot::Opt).order(8, Short::Tail),
    r("unmuted", "unmuted", Class::List(&UNMUTED), 0, Slot::Opt).order(9, Short::Tail),
    // 10: values that are not displayed as they are.
    r("sysMes", "sys_mes", Class::Value, 4 * KIB, Slot::Any).order(10, Short::Drop(None)),
    // The composer and the room editor act on `v` and `servedBy`: whole
    // up to a weight an ordinary value never reaches.
    r("v", "v", Class::Value, 16 * KIB, Slot::Any)
        .order(10, Short::Capped(MAX_OMNICHANNEL_REF_WEIGHT)),
    r("servedBy", "served_by", Class::Value, 16 * KIB, Slot::Any)
        .order(10, Short::Capped(MAX_OMNICHANNEL_REF_WEIGHT)),
    r("source", "source", Class::Value, 16 * KIB, Slot::Any).order(10, Short::Drop(None)),
    r("metrics", "metrics", Class::Value, 16 * KIB, Slot::Any).order(10, Short::Drop(None)),
    r(
        "transcriptRequest",
        "transcript_request",
        Class::Value,
        16 * KIB,
        Slot::Any,
    )
    .order(10, Short::Drop(None)),
    // 11: a value whose absence the client acts on: after everything
    // else, removed with its mark only past its own bounds (256 KiB of
    // JSON, depth 16, 4 MiB of weight).
    r(
        "customFields",
        "custom_fields",
        Class::Value,
        256 * KIB,
        Slot::Any,
    )
    .mark(Mark::Flag(Flag::CustomFieldsDropped))
    .order(11, Short::Capped(MAX_CUSTOM_FIELDS_WEIGHT)),
    // Apart from the room's budget: the light last message has its own.
    r(
        "lastMessage",
        "last_message",
        Class::Record(&LAST_MESSAGE),
        0,
        Slot::Lenient,
    )
    .order(11, Short::Keep),
];

/// A room: 1 MiB of weight without its last message and its capped values;
/// `muted` and `unmuted` 256 KiB each.
pub static ROOM: Profile = Profile {
    name: "ROOM",
    table: &ROOM_TABLE,
    budget: 1 << 20,
    shares: &[(8, 256 << 10), (9, 256 << 10)],
    pruned: None,
};

// ===== SUBSCRIPTION =====

/// `oldRoomKeys[]`, `suggestedOldRoomKeys[]`.
pub static OLD_ROOM_KEY: Table = Table {
    name: "OLD_ROOM_KEY",
    model: "OldRoomKey",
    rules: &[
        r(
            "e2eKeyId",
            "e2e_key_id",
            Class::KeyId,
            MAX_KEY_ID,
            Slot::Req,
        )
        .over(Over::DropEntry),
        r("ts", "ts", DATE, 0, Slot::Lenient),
        r("E2EKey", "e2e_key", Class::Key, MAX_KEY, Slot::Req).over(Over::DropEntry),
    ],
};

/// `v` of an omnichannel subscription (bounded like member values).
pub static VISITOR_REF: Table = Table {
    name: "VISITOR_REF",
    model: "VisitorRef",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r(
            "username",
            "username",
            Class::Username,
            MAX_USERNAME,
            Slot::Opt,
        ),
        r("name", "name", LABEL, MAX_LABEL, Slot::Opt),
        r("token", "token", TOKEN, MAX_TOKEN, Slot::Opt),
        r("status", "status", TOKEN, MAX_TOKEN, Slot::Lenient),
        r("phone", "phone", TOKEN, MAX_TOKEN, Slot::Lenient),
        r("lastMessageTs", "last_message_ts", DATE, 0, Slot::Lenient),
        r(
            "activity",
            "activity",
            Class::List(&ACTIVITY),
            0,
            Slot::Lenient,
        ),
    ],
};

/// `VisitorRef.activity`: months (`YYYY-MM`), the newest 64.
static ACTIVITY: ListRule = ListRule {
    elem: Elem::Str(Class::Token, MAX_TOKEN),
    max: 64,
    keep: Keep::Tail,
    total: None,
    mark: None,
    id_cost: false,
    shown: None,
};

static ROLES: ListRule = ListRule {
    elem: Elem::Str(Class::Token, MAX_TOKEN),
    max: 64,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: false,
    shown: None,
};

static TUNREAD: ListRule = ListRule {
    elem: Elem::Str(Class::Id, MAX_ID),
    max: 1000,
    keep: Keep::Tail,
    total: None,
    mark: Some(Flag::TunreadCut),
    id_cost: true,
    shown: None,
};

static IGNORED: ListRule = ListRule {
    elem: Elem::Str(Class::Id, MAX_ID),
    max: 10_000,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: true,
    shown: None,
};

/// Old room keys: each costs an RSA unwrap; the 16 newest by `ts`.
static OLD_KEYS: ListRule = ListRule {
    elem: Elem::Object(&OLD_ROOM_KEY),
    max: 16,
    keep: Keep::Newest("ts"),
    total: None,
    mark: Some(Flag::OldKeysCut),
    id_cost: false,
    shown: None,
};

/// `Subscription.userHighlights`: the user's highlight words (copied from
/// their preferences; not read by Rustket), exact or dropped.
static HIGHLIGHTS: ListRule = ListRule {
    elem: Elem::Str(Class::Token, MAX_TOKEN),
    max: 256,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: true,
    shown: None,
};

/// `Subscription` (design §3.4). The notification preferences are the
/// user's own (sent back by `rooms.saveNotification`): TOKEN, kept first.
pub static SUBSCRIPTION_TABLE: Table = Table {
    name: "SUBSCRIPTION",
    model: "Subscription",
    rules: &[
        // 1: identity, names, flags, counts, the user's own preferences.
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        r("rid", "rid", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        // Over: empty (the room list falls back to `fname` / the rid).
        r("name", "name", Class::NameList, MAX_NAME_LIST, Slot::Req)
            .over(Over::Empty)
            .mark(Mark::Flag(Flag::NameOver)),
        r("fname", "fname", LABEL, MAX_LABEL, Slot::Opt).mark(Mark::Flag(Flag::FnameCut)),
        r("t", "t", TOKEN, MAX_TOKEN, Slot::Req).over(Over::Empty),
        r("u", "u", Class::Object(&AUTHOR), 0, Slot::Req),
        r("open", "open", BOOL, 0, Slot::Req),
        r("alert", "alert", BOOL, 0, Slot::Req),
        r("unread", "unread", UINT, 0, Slot::Lenient),
        r("userMentions", "user_mentions", UINT, 0, Slot::Lenient),
        r("groupMentions", "group_mentions", UINT, 0, Slot::Lenient),
        r("ls", "ls", DATE, 0, Slot::Lenient),
        r("lr", "lr", DATE, 0, Slot::Lenient),
        r("ts", "ts", DATE, 0, Slot::Lenient),
        r("f", "f", BOOL, 0, Slot::Req),
        r("roles", "roles", Class::List(&ROLES), 0, Slot::Opt),
        r("archived", "archived", BOOL, 0, Slot::Opt),
        r("hideUnreadStatus", "hide_unread_status", BOOL, 0, Slot::Opt),
        r(
            "hideMentionStatus",
            "hide_mention_status",
            BOOL,
            0,
            Slot::Opt,
        ),
        r(
            "disableNotifications",
            "disable_notifications",
            BOOL,
            0,
            Slot::Opt,
        ),
        r(
            "muteGroupMentions",
            "mute_group_mentions",
            BOOL,
            0,
            Slot::Opt,
        ),
        r(
            "unreadAlert",
            "unread_alert",
            TOKEN,
            MAX_TOKEN,
            Slot::Lenient,
        ),
        r(
            "desktopPrefOrigin",
            "desktop_pref_origin",
            TOKEN,
            MAX_TOKEN,
            Slot::Opt,
        ),
        r(
            "desktopNotifications",
            "desktop_notifications",
            TOKEN,
            MAX_TOKEN,
            Slot::Opt,
        ),
        r(
            "mobilePrefOrigin",
            "mobile_pref_origin",
            TOKEN,
            MAX_TOKEN,
            Slot::Opt,
        ),
        r(
            "mobilePushNotifications",
            "mobile_push_notifications",
            TOKEN,
            MAX_TOKEN,
            Slot::Opt,
        ),
        r(
            "emailPrefOrigin",
            "email_pref_origin",
            TOKEN,
            MAX_TOKEN,
            Slot::Opt,
        ),
        r(
            "emailNotifications",
            "email_notifications",
            TOKEN,
            MAX_TOKEN,
            Slot::Opt,
        ),
        r(
            "audioNotificationValue",
            "audio_notification_value",
            TOKEN,
            MAX_TOKEN,
            Slot::Opt,
        ),
        r(
            "userHighlights",
            "user_highlights",
            Class::List(&HIGHLIGHTS),
            0,
            Slot::Opt,
        ),
        r("E2EKey", "e2e_key", Class::Key, MAX_KEY, Slot::Opt),
        r(
            "E2ESuggestedKey",
            "e2e_suggested_key",
            Class::Key,
            MAX_KEY,
            Slot::Opt,
        ),
        r("prid", "prid", ID, MAX_ID, Slot::Opt),
        r("teamId", "team_id", ID, MAX_ID, Slot::Opt),
        r("teamMain", "team_main", BOOL, 0, Slot::Opt),
        r("blocker", "blocker", BOOL, 0, Slot::Opt),
        r("blocked", "blocked", BOOL, 0, Slot::Opt),
        r("onHold", "on_hold", BOOL, 0, Slot::Opt),
        r("status", "status", TOKEN, MAX_TOKEN, Slot::Opt),
        r(
            "inviter",
            "inviter",
            Class::Object(&USER_REF),
            0,
            Slot::Lenient,
        ),
        r("_updatedAt", "updated_at", DATE, 0, Slot::Lenient),
        r("v", "v", Class::Object(&VISITOR_REF), 0, Slot::Lenient),
        r("department", "department", ID, MAX_ID, Slot::Lenient),
        // 3: unread threads, tails within 192 KiB together.
        r("tunread", "tunread", Class::List(&TUNREAD), 0, Slot::Opt).order(3, Short::Tail),
        r(
            "tunreadUser",
            "tunread_user",
            Class::List(&TUNREAD),
            0,
            Slot::Opt,
        )
        .order(3, Short::Tail),
        r(
            "tunreadGroup",
            "tunread_group",
            Class::List(&TUNREAD),
            0,
            Slot::Opt,
        )
        .order(3, Short::Tail),
        // 4: old room keys.
        r(
            "oldRoomKeys",
            "old_room_keys",
            Class::List(&OLD_KEYS),
            0,
            Slot::Lenient,
        )
        .order(4, Short::Fit(Some(Flag::OldKeysCut))),
        r(
            "suggestedOldRoomKeys",
            "suggested_old_room_keys",
            Class::List(&OLD_KEYS),
            0,
            Slot::Lenient,
        )
        .order(4, Short::Fit(Some(Flag::OldKeysCut))),
        // 5: ignored users.
        r("ignored", "ignored", Class::List(&IGNORED), 0, Slot::Opt).order(5, Short::Head),
        // 6: a value whose absence the client acts on: after everything
        // else, removed with its mark only past its own bounds (256 KiB of
        // JSON, depth 16, 4 MiB of weight).
        r(
            "customFields",
            "custom_fields",
            Class::Value,
            256 * KIB,
            Slot::Any,
        )
        .mark(Mark::Flag(Flag::CustomFieldsDropped))
        .order(6, Short::Capped(MAX_CUSTOM_FIELDS_WEIGHT)),
    ],
};

/// A subscription: 512 KiB of weight without its capped `customFields`; the
/// three `tunread*` lists 192 KiB together (1,000 ids of 17 bytes each).
pub static SUBSCRIPTION: Profile = Profile {
    name: "SUBSCRIPTION",
    table: &SUBSCRIPTION_TABLE,
    budget: 512 << 10,
    shares: &[(3, 192 << 10)],
    pruned: None,
};

// ===== USER =====

/// `emails[]`.
pub static EMAIL: Table = Table {
    name: "EMAIL",
    model: "Email",
    rules: &[
        r("address", "address", TOKEN, MAX_TOKEN, Slot::Req).over(Over::DropEntry),
        r("verified", "verified", BOOL, 0, Slot::Req),
    ],
};

static EMAILS: ListRule = ListRule {
    elem: Elem::Object(&EMAIL),
    max: 16,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: false,
    shown: None,
};

/// `settings` of the own user: only `preferences`, written back by
/// `users.setPreferences` (EXEMPT) and kept apart from the budget: they are
/// set by the user or an administrator only, and their absence acts (the
/// service room binding, `dontAskAgainList`). `profile` (the server writes
/// only `{}` there, nothing reads it) has no rule: it is removed unweighed.
pub static USER_SETTINGS: Table = Table {
    name: "USER_SETTINGS",
    model: "UserSettings",
    rules: &[r("preferences", "preferences", Class::Exempt, 0, Slot::Opt)],
};

pub static ENABLED: Table = Table {
    name: "ENABLED",
    model: "Enabled",
    rules: &[r("enabled", "enabled", BOOL, 0, Slot::Req)],
};

/// `services` as the server sanitizes them (the two-factor switches).
pub static USER_SERVICES: Table = Table {
    name: "USER_SERVICES",
    model: "UserServices",
    rules: &[
        r("totp", "totp", Class::Object(&ENABLED), 0, Slot::Opt),
        r(
            "email2fa",
            "email2fa",
            Class::Object(&ENABLED),
            0,
            Slot::Opt,
        ),
        r("password", "password", Class::Value, 4 * KIB, Slot::Any),
    ],
};

/// `User` (design §3.4): its own `settings` apart from the budget.
pub static USER_TABLE: Table = Table {
    name: "USER",
    model: "User",
    rules: USER_RULES,
};

const USER_RULES: &[Rule] = &[
    // 1: identity, names, status, small fields.
    r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
    r(
        "username",
        "username",
        Class::Username,
        MAX_USERNAME,
        Slot::Opt,
    )
    .mark(Mark::Flag(Flag::UsernameOver)),
    r("name", "name", LABEL, MAX_LABEL, Slot::Opt).mark(Mark::Flag(Flag::NameCut)),
    r("nickname", "nickname", LABEL, MAX_LABEL, Slot::Opt).mark(Mark::Flag(Flag::NicknameCut)),
    // Over its bound: "", `Unknown` as today (`#[serde(other)]`).
    r("status", "status", TOKEN, MAX_TOKEN, Slot::Opt).over(Over::Empty),
    r(
        "statusText",
        "status_text",
        Class::LabelBytes,
        512,
        Slot::Opt,
    )
    .mark(Mark::Flag(Flag::StatusTextCut)),
    r(
        "statusDefault",
        "status_default",
        TOKEN,
        MAX_TOKEN,
        Slot::Lenient,
    ),
    r(
        "statusConnection",
        "status_connection",
        TOKEN,
        MAX_TOKEN,
        Slot::Opt,
    ),
    r(
        "statusExpiresAt",
        "status_expires_at",
        DATE,
        0,
        Slot::Lenient,
    ),
    r("roles", "roles", Class::List(&ROLES), 0, Slot::Opt),
    r("email", "email", TOKEN, MAX_TOKEN, Slot::Opt),
    r("avatarETag", "avatar_etag", TOKEN, MAX_TOKEN, Slot::Opt),
    r("avatarUrl", "avatar_url", URL, MAX_URL, Slot::Opt),
    r("utcOffset", "utc_offset", FLOAT, 0, Slot::Opt),
    r("active", "active", BOOL, 0, Slot::Opt),
    r("type", "kind", TOKEN, MAX_TOKEN, Slot::Opt),
    r("language", "language", TOKEN, MAX_TOKEN, Slot::Opt),
    r(
        "requirePasswordChange",
        "require_password_change",
        BOOL,
        0,
        Slot::Opt,
    ),
    r("isOauthUser", "is_oauth_user", BOOL, 0, Slot::Opt),
    r("bio", "bio", Class::Prose, 4 * KIB, Slot::Opt).mark(Mark::Flag(Flag::BioCut)),
    r("createdAt", "created_at", DATE, 0, Slot::Opt),
    r("lastLogin", "last_login", DATE, 0, Slot::Opt),
    r("_updatedAt", "updated_at", DATE, 0, Slot::Opt),
    // `AgentStatus` reads any value (other than a known string: `Unknown`).
    r(
        "statusLivechat",
        "status_livechat",
        TOKEN,
        MAX_TOKEN,
        Slot::Any,
    )
    .over(Over::Empty),
    r(
        "livechatStatusSystemModified",
        "livechat_status_system_modified",
        BOOL,
        0,
        Slot::Lenient,
    ),
    // 2: the public E2E key.
    r("e2e", "e2e", Class::Value, 64 * KIB, Slot::Any).order(2, Short::Drop(None)),
    // 3: a value whose absence is marked.
    r(
        "customFields",
        "custom_fields",
        Class::Value,
        64 * KIB,
        Slot::Any,
    )
    .mark(Mark::Flag(Flag::CustomFieldsDropped))
    .order(3, Short::Drop(Some(Flag::CustomFieldsDropped))),
    r("emails", "emails", Class::List(&EMAILS), 0, Slot::Opt).order(4, Short::Fit(None)),
    r(
        "services",
        "services",
        Class::Object(&USER_SERVICES),
        0,
        Slot::Opt,
    )
    .order(5, Short::Drop(None)),
    // Apart from the budget: the own user's settings.
    r(
        "settings",
        "settings",
        Class::Object(&USER_SETTINGS),
        0,
        Slot::Opt,
    )
    .order(6, Short::Keep),
];

/// A user: 128 KiB of weight, its own `settings` apart.
pub static USER: Profile = Profile {
    name: "USER",
    table: &USER_TABLE,
    budget: 128 << 10,
    shares: &[],
    pruned: None,
};

// ===== INQUIRY =====

/// `defaultAgent` of an inquiry: an over-long agent id drops it.
pub static SELECTED_AGENT: Table = Table {
    name: "SELECTED_AGENT",
    model: "SelectedAgent",
    rules: &[
        r("agentId", "agent_id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r(
            "username",
            "username",
            Class::Username,
            MAX_USERNAME,
            Slot::Opt,
        ),
    ],
};

/// `Inquiry` (design §3.3.6, §3.4 "Visitor"): the queue entry of an
/// omnichannel room; `name`, `message` and `v` are written by anonymous
/// widget visitors. Refused on `_id` and `rid`; the light last message is
/// apart from the budget, as a room's.
pub static INQUIRY_TABLE: Table = Table {
    name: "INQUIRY",
    model: "Inquiry",
    rules: &[
        // 1: identity, names, state, small fields.
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        r("rid", "rid", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        r("name", "name", LABEL, MAX_LABEL, Slot::Opt),
        r("status", "status", TOKEN, MAX_TOKEN, Slot::Lenient),
        r("t", "t", TOKEN, MAX_TOKEN, Slot::Lenient),
        r("ts", "ts", DATE, 0, Slot::Lenient),
        r("queuedAt", "queued_at", DATE, 0, Slot::Lenient),
        r("takenAt", "taken_at", DATE, 0, Slot::Lenient),
        r("v", "v", Class::Object(&VISITOR_REF), 0, Slot::Lenient),
        r("department", "department", ID, MAX_ID, Slot::Lenient),
        r(
            "defaultAgent",
            "default_agent",
            Class::Object(&SELECTED_AGENT),
            0,
            Slot::Lenient,
        ),
        r("priorityWeight", "priority_weight", INT, 0, Slot::Lenient),
        r(
            "estimatedWaitingTimeQueue",
            "estimated_waiting_time_queue",
            INT,
            0,
            Slot::Lenient,
        ),
        r("locked", "locked", BOOL, 0, Slot::Lenient),
        r("_updatedAt", "updated_at", DATE, 0, Slot::Lenient),
        // 2: the visitor's first message.
        r("message", "message", Class::Prose, MAX_PROSE, Slot::Lenient).order(2, Short::Keep),
        // 10: not displayed as it is.
        r("source", "source", Class::Value, 16 * KIB, Slot::Lenient).order(10, Short::Drop(None)),
        // Apart from the budget: the light last message has its own.
        r(
            "lastMessage",
            "last_message",
            Class::Record(&LAST_MESSAGE),
            0,
            Slot::Lenient,
        )
        .order(11, Short::Keep),
    ],
};

/// An inquiry: 256 KiB of weight without its last message.
pub static INQUIRY: Profile = Profile {
    name: "INQUIRY",
    table: &INQUIRY_TABLE,
    budget: 256 << 10,
    shares: &[],
    pruned: None,
};

// ===== Display variants =====
//
// Smaller structs of the server's users and rooms, read by other endpoints:
// each a table of the rules of `USER` or `ROOM` it reads (with the slot of
// a field its model takes leniently), plus its own keys. Each is a record of
// its own wherever serde meets it; a list of them reads leniently, so one
// refused entry drops only itself.

/// `UserSummary.subscription` (room member lists).
pub static MEMBER_SUBSCRIPTION: Table = Table {
    name: "MEMBER_SUBSCRIPTION",
    model: "MemberSubscription",
    rules: &[r("ts", "ts", DATE, 0, Slot::Lenient)],
};

/// `UserSummary`: spotlight, autocomplete, presence, room members.
pub static USER_SUMMARY_TABLE: Table = Table {
    name: "USER_SUMMARY",
    model: "UserSummary",
    rules: &USER_SUMMARY_RULES,
};

static USER_SUMMARY_RULES: [Rule; 11] = extend(
    USER_RULES,
    &[
        "_id",
        "username",
        "name",
        "status",
        "statusText",
        "roles",
        "avatarETag",
        "utcOffset",
        "_updatedAt",
    ],
    &[],
    &[
        r("outside", "outside", BOOL, 0, Slot::Opt),
        r(
            "subscription",
            "subscription",
            Class::Object(&MEMBER_SUBSCRIPTION),
            0,
            Slot::Lenient,
        ),
    ],
);

pub static USER_SUMMARY: Profile = Profile {
    name: "USER_SUMMARY",
    table: &USER_SUMMARY_TABLE,
    budget: 32 << 10,
    shares: &[],
    pruned: None,
};

/// `VideoConfUser`: a member of a call (`VideoConference.users`).
pub static VIDEO_CONF_USER_TABLE: Table = Table {
    name: "VIDEO_CONF_USER",
    model: "VideoConfUser",
    rules: &VIDEO_CONF_USER_RULES,
};

static VIDEO_CONF_USER_RULES: [Rule; 11] = extend(
    USER_RULES,
    &["_id", "username", "name", "avatarETag"],
    &[rule_of(USER_RULES, "avatarETag").slot(Slot::Lenient)],
    &[
        r("ts", "ts", DATE, 0, Slot::Lenient),
        r("joined", "joined", BOOL, 0, Slot::Lenient),
        r("joinedAt", "joined_at", DATE, 0, Slot::Lenient),
        r("declined", "declined", BOOL, 0, Slot::Lenient),
        r("declinedAt", "declined_at", DATE, 0, Slot::Lenient),
        r("leftAt", "left_at", DATE, 0, Slot::Lenient),
        r("ringingAt", "ringing_at", DATE, 0, Slot::Lenient),
    ],
);

pub static VIDEO_CONF_USER: Profile = Profile {
    name: "VIDEO_CONF_USER",
    table: &VIDEO_CONF_USER_TABLE,
    budget: 8 << 10,
    shares: &[],
    pruned: None,
};

/// `AdminUser.rooms[]`: an entry whose `_id` or `rid` is over its bound is
/// dropped (an entry, never an empty id).
pub static ADMIN_USER_ROOM: Table = Table {
    name: "ADMIN_USER_ROOM",
    model: "AdminUserRoom",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r("rid", "rid", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r("name", "name", Class::NameList, MAX_NAME_LIST, Slot::Opt),
        r("t", "t", TOKEN, MAX_TOKEN, Slot::Opt),
        r("unread", "unread", UINT, 0, Slot::Opt),
        r("roles", "roles", Class::List(&ROLES), 0, Slot::Lenient),
    ],
};

/// Rooms of a user kept for the admin view (it shows 12 names and the
/// count): the first 1,000 within the share.
pub const MAX_ADMIN_USER_ROOMS: usize = 1_000;

/// The share of `AdminUser.rooms`: 1,000 entries of up to about 4 KB of
/// weight each fit (an ordinary entry with a role weighs about 2.2 KB, one
/// with a 1 KB name about 3.1 KB); heavier entries are cut by it.
const ADMIN_USER_ROOMS_SHARE: usize = 4 << 20;

static ADMIN_USER_ROOMS: ListRule = ListRule {
    elem: Elem::Object(&ADMIN_USER_ROOM),
    max: MAX_ADMIN_USER_ROOMS,
    keep: Keep::Head,
    total: Some(Total::Rooms),
    mark: None,
    id_cost: false,
    shown: None,
};

/// `AdminUser.roles`: the editor sends the whole list back and the server
/// replaces the user's roles with it, so a list that lost an entry is
/// marked (and its roles are not editable); 1,000 is far above any real
/// user's roles.
static ADMIN_USER_ROLES: ListRule = ListRule {
    max: 1000,
    mark: Some(Flag::RolesCut),
    ..ROLES
};

/// `AdminUser.emails`: a dropped entry (an address over its bound) is
/// marked, so the editor neither shows the second address as the first nor
/// requires an address it cannot show.
static ADMIN_USER_EMAILS: ListRule = ListRule {
    mark: Some(Flag::EmailDropped),
    ..EMAILS
};

/// `AdminUser`: `users.info` with the user's rooms, `users.listByStatus`,
/// `users.create`, `users.update`. The registration `reason` is written by
/// whoever registers. `customFields` (an administrator's schema filled by
/// members; the editor does not send them) are kept whole up to their cap,
/// after everything else, and dropped with their mark over it.
pub static ADMIN_USER_TABLE: Table = Table {
    name: "ADMIN_USER",
    model: "AdminUser",
    rules: &ADMIN_USER_RULES,
};

static ADMIN_USER_RULES: [Rule; 21] = extend(
    USER_RULES,
    &[
        "_id",
        "username",
        "name",
        "nickname",
        "status",
        "statusText",
        "roles",
        "avatarETag",
        "active",
        "type",
        "requirePasswordChange",
        "bio",
        "createdAt",
        "lastLogin",
        "customFields",
        "emails",
    ],
    &[
        rule_of(USER_RULES, "status").slot(Slot::Lenient),
        r(
            "roles",
            "roles",
            Class::List(&ADMIN_USER_ROLES),
            0,
            Slot::Lenient,
        ),
        rule_of(USER_RULES, "active").slot(Slot::Lenient),
        rule_of(USER_RULES, "requirePasswordChange").slot(Slot::Lenient),
        rule_of(USER_RULES, "createdAt").slot(Slot::Lenient),
        rule_of(USER_RULES, "lastLogin").slot(Slot::Lenient),
        r(
            "emails",
            "emails",
            Class::List(&ADMIN_USER_EMAILS),
            0,
            Slot::Lenient,
        )
        .order(4, Short::Fit(Some(Flag::EmailDropped))),
        r("customFields", "custom_fields", Class::Exempt, 0, Slot::Any)
            .mark(Mark::Flag(Flag::CustomFieldsDropped))
            .order(8, Short::Capped(MAX_CUSTOM_FIELDS_WEIGHT)),
    ],
    &[
        r("reason", "reason", Class::Prose, 4 * KIB, Slot::Opt).mark(Mark::Flag(Flag::ReasonCut)),
        r("federated", "federated", BOOL, 0, Slot::Lenient),
        r(
            "freeSwitchExtension",
            "free_switch_extension",
            TOKEN,
            MAX_TOKEN,
            Slot::Opt,
        ),
        r(
            "canViewAllInfo",
            "can_view_all_info",
            BOOL,
            0,
            Slot::Lenient,
        ),
        r(
            "rooms",
            "rooms",
            Class::List(&ADMIN_USER_ROOMS),
            0,
            Slot::Lenient,
        )
        .order(7, Short::Head),
    ],
);

/// An admin user: a user's 128 KiB, and its rooms within their own share.
pub static ADMIN_USER: Profile = Profile {
    name: "ADMIN_USER",
    table: &ADMIN_USER_TABLE,
    budget: (128 << 10) + ADMIN_USER_ROOMS_SHARE,
    shares: &[(7, ADMIN_USER_ROOMS_SHARE)],
    pruned: None,
};

/// `AdminRoom`: the admin projection of a room, and `favorite`.
pub static ADMIN_ROOM_TABLE: Table = Table {
    name: "ADMIN_ROOM",
    model: "AdminRoom",
    rules: &ADMIN_ROOM_RULES,
};

static ADMIN_ROOM_RULES: [Rule; 28] = extend(
    ROOM_RULES,
    &[
        "_id",
        "prid",
        "teamId",
        "t",
        "name",
        "fname",
        "ro",
        "archived",
        "encrypted",
        "teamMain",
        "msgs",
        "usersCount",
        "default",
        "featured",
        "broadcast",
        "reactWhenReadOnly",
        "avatarETag",
        "u",
        "ts",
        "federated",
        "topic",
        "announcement",
        "description",
        "usernames",
        "uids",
        "muted",
        "customFields",
    ],
    &[
        rule_of(ROOM_RULES, "t").slot(Slot::Lenient),
        rule_of(ROOM_RULES, "ro").slot(Slot::Lenient),
        rule_of(ROOM_RULES, "archived").slot(Slot::Lenient),
        rule_of(ROOM_RULES, "encrypted").slot(Slot::Lenient),
        rule_of(ROOM_RULES, "teamMain").slot(Slot::Lenient),
        rule_of(ROOM_RULES, "default").slot(Slot::Lenient),
        rule_of(ROOM_RULES, "featured").slot(Slot::Lenient),
        rule_of(ROOM_RULES, "broadcast").slot(Slot::Lenient),
        rule_of(ROOM_RULES, "reactWhenReadOnly").slot(Slot::Lenient),
        rule_of(ROOM_RULES, "federated").slot(Slot::Lenient),
        rule_of(ROOM_RULES, "usernames").slot(Slot::Lenient),
        rule_of(ROOM_RULES, "uids").slot(Slot::Lenient),
        rule_of(ROOM_RULES, "muted").slot(Slot::Lenient),
    ],
    &[r("favorite", "favorite", BOOL, 0, Slot::Lenient)],
);

/// An admin room: a room's budget, `muted` within its share.
pub static ADMIN_ROOM: Profile = Profile {
    name: "ADMIN_ROOM",
    table: &ADMIN_ROOM_TABLE,
    budget: 1 << 20,
    shares: &[(8, 256 << 10)],
    pruned: None,
};

/// `TeamMember.user`: its id is checked by `TeamMember`'s gate before the
/// walk (a member without one is refused); here an over-long one drops the
/// object, never leaves it with an empty id.
pub static TEAM_MEMBER_USER: Table = Table {
    name: "TEAM_MEMBER_USER",
    model: "TeamMemberUser",
    rules: &TEAM_MEMBER_USER_RULES,
};

static TEAM_MEMBER_USER_RULES: [Rule; 4] = extend(
    USER_RULES,
    &["_id", "username", "name", "status"],
    &[
        rule_of(USER_RULES, "_id").over(Over::DropEntry),
        rule_of(USER_RULES, "status").slot(Slot::Lenient),
    ],
    &[],
);

/// `TeamMember` (`teams.members`).
pub static TEAM_MEMBER_TABLE: Table = Table {
    name: "TEAM_MEMBER",
    model: "TeamMember",
    rules: &[
        r(
            "user",
            "user",
            Class::Object(&TEAM_MEMBER_USER),
            0,
            Slot::Req,
        ),
        r("roles", "roles", Class::List(&ROLES), 0, Slot::Lenient),
        r(
            "createdBy",
            "created_by",
            Class::Object(&USER_REF),
            0,
            Slot::Lenient,
        ),
        r("createdAt", "created_at", DATE, 0, Slot::Lenient),
    ],
};

pub static TEAM_MEMBER: Profile = Profile {
    name: "TEAM_MEMBER",
    table: &TEAM_MEMBER_TABLE,
    budget: 16 << 10,
    shares: &[],
    pruned: None,
};

/// `RoomSummary`: spotlight, `rooms.autocomplete.*`.
pub static ROOM_SUMMARY_TABLE: Table = Table {
    name: "ROOM_SUMMARY",
    model: "RoomSummary",
    rules: &ROOM_SUMMARY_RULES,
};

static ROOM_SUMMARY_RULES: [Rule; 8] = extend(
    ROOM_RULES,
    &[
        "_id",
        "prid",
        "t",
        "name",
        "fname",
        "teamMain",
        "usersCount",
        "avatarETag",
    ],
    &[],
    &[],
);

pub static ROOM_SUMMARY: Profile = Profile {
    name: "ROOM_SUMMARY",
    table: &ROOM_SUMMARY_TABLE,
    budget: 32 << 10,
    shares: &[],
    pruned: None,
};

/// `RoomParent`: `parent` of `rooms.info` (a team's main room, a
/// discussion's parent).
pub static ROOM_PARENT_TABLE: Table = Table {
    name: "ROOM_PARENT",
    model: "RoomParent",
    rules: &ROOM_PARENT_RULES,
};

static ROOM_PARENT_RULES: [Rule; 5] =
    extend(ROOM_RULES, &["_id", "prid", "t", "name", "fname"], &[], &[]);

pub static ROOM_PARENT: Profile = Profile {
    name: "ROOM_PARENT",
    table: &ROOM_PARENT_TABLE,
    budget: 32 << 10,
    shares: &[],
    pruned: None,
};

/// `TeamAutocompleteItem`: a team's main room (`teams.autocomplete`).
pub static TEAM_AUTOCOMPLETE_TABLE: Table = Table {
    name: "TEAM_AUTOCOMPLETE",
    model: "TeamAutocompleteItem",
    rules: &TEAM_AUTOCOMPLETE_RULES,
};

static TEAM_AUTOCOMPLETE_RULES: [Rule; 6] = extend(
    ROOM_RULES,
    &["_id", "teamId", "t", "name", "fname", "avatarETag"],
    &[],
    &[],
);

pub static TEAM_AUTOCOMPLETE: Profile = Profile {
    name: "TEAM_AUTOCOMPLETE",
    table: &TEAM_AUTOCOMPLETE_TABLE,
    budget: 32 << 10,
    shares: &[],
    pruned: None,
};

/// `DirectoryEntry`: a row of `directory`, a room (channels, teams) or a
/// user. Every field but `_id` is lenient, as the screen read them by hand:
/// a long name is absent (the row shows the username or the id), a long
/// title or topic is cut, a long username is absent (the row opens nothing).
pub static DIRECTORY_ENTRY_TABLE: Table = Table {
    name: "DIRECTORY_ENTRY",
    model: "DirectoryEntry",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        r("t", "t", TOKEN, MAX_TOKEN, Slot::Lenient),
        r(
            "name",
            "name",
            Class::NameList,
            MAX_NAME_LIST,
            Slot::Lenient,
        ),
        r("fname", "fname", LABEL, MAX_LABEL, Slot::Lenient),
        r(
            "username",
            "username",
            Class::Username,
            MAX_USERNAME,
            Slot::Lenient,
        ),
        r("topic", "topic", LABEL, MAX_LABEL, Slot::Lenient),
        r("usersCount", "users_count", UINT, 0, Slot::Lenient),
        r("roomsCount", "rooms_count", UINT, 0, Slot::Lenient),
        r("teamMain", "team_main", BOOL, 0, Slot::Lenient),
        r("createdAt", "created_at", DATE, 0, Slot::Lenient),
        r("ts", "ts", DATE, 0, Slot::Lenient),
        r("avatarETag", "avatar_etag", TOKEN, MAX_TOKEN, Slot::Lenient),
    ],
};

pub static DIRECTORY_ENTRY: Profile = Profile {
    name: "DIRECTORY_ENTRY",
    table: &DIRECTORY_ENTRY_TABLE,
    budget: 32 << 10,
    shares: &[],
    pruned: None,
};

/// `FileItem`: an upload of a room's files list (`IUploadWithUser`). The
/// name is cut as a message's file name; a long type, address or uploader
/// is absent; encrypted metadata over 64 KiB is dropped with
/// `EncryptedTooLarge` (the file then shows as one that cannot be
/// decrypted).
pub static FILE_ITEM_TABLE: Table = Table {
    name: "FILE_ITEM",
    model: "FileItem",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        r("name", "name", Class::LabelBytes, KIB, Slot::Req),
        r("size", "size", UINT, 0, Slot::Req),
        r("type", "mime", TOKEN, MAX_TOKEN, Slot::Opt),
        r("typeGroup", "type_group", TOKEN, MAX_TOKEN, Slot::Opt),
        r("path", "path", URL, MAX_URL, Slot::Opt),
        r("url", "url", URL, MAX_URL, Slot::Opt),
        r("uploadedAt", "uploaded_at", DATE, 0, Slot::Lenient),
        r("user", "user", Class::Object(&USER_REF), 0, Slot::Lenient),
        r("content", "content", Class::Value, 64 * KIB, Slot::Any)
            .mark(Mark::Flag(Flag::EncryptedTooLarge))
            .order(2, Short::Drop(Some(Flag::EncryptedTooLarge))),
    ],
};

pub static FILE_ITEM: Profile = Profile {
    name: "FILE_ITEM",
    table: &FILE_ITEM_TABLE,
    budget: 128 << 10,
    shares: &[],
    pruned: None,
};

/// `UserInRole` (`roles.getUsersInRole`).
pub static USER_IN_ROLE_TABLE: Table = Table {
    name: "USER_IN_ROLE",
    model: "UserInRole",
    rules: &USER_IN_ROLE_RULES,
};

static USER_IN_ROLE_RULES: [Rule; 6] = extend(
    USER_RULES,
    &[
        "_id",
        "username",
        "name",
        "avatarETag",
        "createdAt",
        "emails",
    ],
    &[
        rule_of(USER_RULES, "createdAt").slot(Slot::Lenient),
        rule_of(USER_RULES, "emails").slot(Slot::Lenient),
    ],
    &[],
);

pub static USER_IN_ROLE: Profile = Profile {
    name: "USER_IN_ROLE",
    table: &USER_IN_ROLE_TABLE,
    budget: 32 << 10,
    shares: &[],
    pruned: None,
};

// ===== Member-written records (commit 6d) =====
//
// Records with no marks (no consumer reads what was cut). A table used as a
// list entry or as a nested object drops it for an over-long identifier
// (`Over::Refuse` acts only at a record's top level).

/// `VideoConference.users[]`: [`VIDEO_CONF_USER_TABLE`] whose over-long
/// `_id` drops the member (inside the call's walk), never leaves it with an
/// empty id. Each kept member then passes its own gate as well.
pub static VIDEO_CONF_USER_ENTRY: Table = Table {
    name: "VIDEO_CONF_USER_ENTRY",
    model: "VideoConfUser",
    rules: &VIDEO_CONF_USER_ENTRY_RULES,
};

static VIDEO_CONF_USER_ENTRY_RULES: [Rule; VIDEO_CONF_USER_RULES.len()] = derive(
    &VIDEO_CONF_USER_RULES,
    &[rule_of(USER_RULES, "_id").over(Over::DropEntry)],
    None,
);

/// Members of a call kept (the newest, the tail: the server appends a
/// member when it joins or is added and never removes one). For
/// `video-conference.info` the reader (`RestClient::videoconf_info`) first
/// moves the signed-in user's own entry to the end, so it is kept too.
pub const MAX_CALL_MEMBERS: usize = 1_000;

/// Weight of a walked call member with every field of its table set to an
/// ordinary value (probe P1 of commit 6d: 3,358; one whose strings reach
/// their bounds weighs 5,231).
pub(super) const CALL_MEMBER_WEIGHT: usize = 3_500;

/// The share of `users`: [`MAX_CALL_MEMBERS`] ordinary members and 10 %.
pub(super) const CALL_MEMBERS_SHARE: usize = MAX_CALL_MEMBERS * CALL_MEMBER_WEIGHT * 11 / 10;

static VIDEO_CONF_MEMBERS: ListRule = ListRule {
    elem: Elem::Object(&VIDEO_CONF_USER_ENTRY),
    max: MAX_CALL_MEMBERS,
    keep: Keep::Tail,
    total: None,
    mark: None,
    id_cost: false,
    shown: None,
};

pub static VIDEO_CONF_MESSAGES: Table = Table {
    name: "VIDEO_CONF_MESSAGES",
    model: "VideoConfMessages",
    rules: &[
        r("started", "started", ID, MAX_ID, Slot::Opt),
        r("ended", "ended", ID, MAX_ID, Slot::Opt),
    ],
};

pub static VIDEO_CONF_CAPABILITIES: Table = Table {
    name: "VIDEO_CONF_CAPABILITIES",
    model: "VideoConfCapabilities",
    rules: &[
        r("mic", "mic", BOOL, 0, Slot::Lenient),
        r("cam", "cam", BOOL, 0, Slot::Lenient),
        r("title", "title", BOOL, 0, Slot::Lenient),
        r("persistentChat", "persistent_chat", BOOL, 0, Slot::Lenient),
        r("embedded", "embedded", BOOL, 0, Slot::Lenient),
    ],
};

/// `VideoConference` (`video-conference.info`, `.list`).
pub static VIDEO_CONFERENCE_TABLE: Table = Table {
    name: "VIDEO_CONFERENCE",
    model: "VideoConference",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        // `VideoConfKind` reads any value.
        r("type", "kind", TOKEN, MAX_TOKEN, Slot::Any),
        r("rid", "rid", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        // `VideoConfStatus` reads any value (a number other than a code: `Unknown`).
        r("status", "status", UINT, 0, Slot::Any),
        r(
            "users",
            "users",
            Class::List(&VIDEO_CONF_MEMBERS),
            0,
            Slot::Lenient,
        )
        .order(2, Short::Tail),
        r(
            "messages",
            "messages",
            Class::Object(&VIDEO_CONF_MESSAGES),
            0,
            Slot::Lenient,
        ),
        r("url", "url", URL, MAX_URL, Slot::Lenient),
        r(
            "createdBy",
            "created_by",
            Class::Object(&USER_REF),
            0,
            Slot::Lenient,
        ),
        r("createdAt", "created_at", DATE, 0, Slot::Lenient),
        r(
            "endedBy",
            "ended_by",
            Class::Object(&USER_REF),
            0,
            Slot::Lenient,
        ),
        r("endedAt", "ended_at", DATE, 0, Slot::Lenient),
        r("providerName", "provider_name", TOKEN, MAX_TOKEN, Slot::Req).over(Over::Empty),
        r("ringing", "ringing", BOOL, 0, Slot::Lenient),
        r("discussionRid", "discussion_rid", ID, MAX_ID, Slot::Lenient),
        r("title", "title", LABEL, MAX_LABEL, Slot::Lenient),
        r("anonymousUsers", "anonymous_users", UINT, 0, Slot::Lenient),
        r(
            "capabilities",
            "capabilities",
            Class::Object(&VIDEO_CONF_CAPABILITIES),
            0,
            Slot::Lenient,
        ),
        // Read by no consumer.
        r(
            "chatAccess",
            "chat_access",
            Class::Value,
            16 * KIB,
            Slot::Any,
        )
        .order(10, Short::Drop(None)),
    ],
};

/// A call: 64 KiB of weight besides the share of its members.
pub static VIDEO_CONFERENCE: Profile = Profile {
    name: "VIDEO_CONFERENCE",
    table: &VIDEO_CONFERENCE_TABLE,
    budget: (64 << 10) + CALL_MEMBERS_SHARE,
    shares: &[(2, CALL_MEMBERS_SHARE)],
    pruned: None,
};

/// `ReadReceipt` (`chat.getMessageReadReceipts`): `userId` is the identity
/// the readers are told apart by; the other ids are read by no consumer.
pub static READ_RECEIPT_TABLE: Table = Table {
    name: "READ_RECEIPT",
    model: "ReadReceipt",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Empty),
        r("roomId", "room_id", ID, MAX_ID, Slot::Req).over(Over::Empty),
        r("userId", "user_id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        r("messageId", "message_id", ID, MAX_ID, Slot::Req).over(Over::Empty),
        r("ts", "ts", DATE, 0, Slot::Lenient),
        r("user", "user", Class::Object(&USER_REF), 0, Slot::Lenient),
    ],
};

pub static READ_RECEIPT: Profile = Profile {
    name: "READ_RECEIPT",
    table: &READ_RECEIPT_TABLE,
    budget: 8 << 10,
    shares: &[],
    pruned: None,
};

/// Participants of a joinable call kept (the server sends at most 2).
pub const MAX_JOINABLE_PARTICIPANTS: usize = 8;

static JOINABLE_PARTICIPANTS: ListRule = ListRule {
    elem: Elem::Object(&USER_REF),
    max: MAX_JOINABLE_PARTICIPANTS,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: false,
    shown: None,
};

/// `JoinableCall` (`video-conference.joinable`).
pub static JOINABLE_CALL_TABLE: Table = Table {
    name: "JOINABLE_CALL",
    model: "JoinableCall",
    rules: &[
        r("callId", "call_id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        r("name", "name", LABEL, MAX_LABEL, Slot::Req),
        r("createdAt", "created_at", DATE, 0, Slot::Lenient),
        r("usersCount", "users_count", UINT, 0, Slot::Req),
        r(
            "participants",
            "participants",
            Class::List(&JOINABLE_PARTICIPANTS),
            0,
            Slot::Lenient,
        ),
        r("joined", "joined", BOOL, 0, Slot::Req),
        r("declined", "declined", BOOL, 0, Slot::Req),
        r("ringingAt", "ringing_at", DATE, 0, Slot::Lenient),
    ],
};

pub static JOINABLE_CALL: Profile = Profile {
    name: "JOINABLE_CALL",
    table: &JOINABLE_CALL_TABLE,
    budget: 16 << 10,
    shares: &[],
    pruned: None,
};

/// Addresses and phone numbers of a visitor or a contact kept (the first).
pub const MAX_CONTACT_ADDRESSES: usize = 16;

/// `visitorEmails[]`, `Contact.emails[]`: the address is sent back as a
/// transcript recipient, so it is exact; over its bound the entry is
/// dropped, never cut.
pub static VISITOR_EMAIL: Table = Table {
    name: "VISITOR_EMAIL",
    model: "VisitorEmail",
    rules: &[r("address", "address", TOKEN, MAX_TOKEN, Slot::Req).over(Over::DropEntry)],
};

/// `phone[]`, `Contact.phones[]`: exact, as the addresses.
pub static VISITOR_PHONE: Table = Table {
    name: "VISITOR_PHONE",
    model: "VisitorPhone",
    rules: &[r("phoneNumber", "phone_number", TOKEN, MAX_TOKEN, Slot::Req).over(Over::DropEntry)],
};

static VISITOR_EMAILS: ListRule = ListRule {
    elem: Elem::Object(&VISITOR_EMAIL),
    max: MAX_CONTACT_ADDRESSES,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: false,
    shown: None,
};

static VISITOR_PHONES: ListRule = ListRule {
    elem: Elem::Object(&VISITOR_PHONE),
    ..VISITOR_EMAILS
};

/// `lastChat` of a visitor, a contact or a channel: absent with an
/// over-long room id.
pub static LAST_CHAT: Table = Table {
    name: "LAST_CHAT",
    model: "LastChat",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r("ts", "ts", DATE, 0, Slot::Lenient),
    ],
};

/// `Visitor` (`livechat/visitors.info`): everything but `userAgent`, `ip`
/// and `host` is written by the visitor (`livechat/visitor` takes plain
/// strings without a length).
pub static VISITOR_TABLE: Table = Table {
    name: "VISITOR",
    model: "Visitor",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        r(
            "username",
            "username",
            Class::Username,
            MAX_USERNAME,
            Slot::Opt,
        ),
        r("name", "name", LABEL, MAX_LABEL, Slot::Opt),
        r("token", "token", TOKEN, MAX_TOKEN, Slot::Opt),
        r(
            "visitorEmails",
            "visitor_emails",
            Class::List(&VISITOR_EMAILS),
            0,
            Slot::Lenient,
        ),
        r(
            "phone",
            "phone",
            Class::List(&VISITOR_PHONES),
            0,
            Slot::Lenient,
        ),
        // Over its bound: "", `Unknown` as today (`#[serde(other)]`).
        r("status", "status", TOKEN, MAX_TOKEN, Slot::Lenient).over(Over::Empty),
        r("ts", "ts", DATE, 0, Slot::Lenient),
        r(
            "userAgent",
            "user_agent",
            Class::LabelBytes,
            KIB,
            Slot::Lenient,
        ),
        r("ip", "ip", TOKEN, MAX_TOKEN, Slot::Lenient),
        r("host", "host", URL, MAX_URL, Slot::Lenient),
        r(
            "lastChat",
            "last_chat",
            Class::Object(&LAST_CHAT),
            0,
            Slot::Lenient,
        ),
        r("department", "department", ID, MAX_ID, Slot::Lenient),
        r(
            "activity",
            "activity",
            Class::List(&ACTIVITY),
            0,
            Slot::Lenient,
        ),
        r("_updatedAt", "updated_at", DATE, 0, Slot::Lenient),
        // Read by no consumer.
        r("lastAgent", "last_agent", Class::Value, 4 * KIB, Slot::Any).order(10, Short::Drop(None)),
        r(
            "contactManager",
            "contact_manager",
            Class::Value,
            4 * KIB,
            Slot::Any,
        )
        .order(10, Short::Drop(None)),
        r(
            "livechatData",
            "livechat_data",
            Class::Value,
            64 * KIB,
            Slot::Any,
        )
        .order(10, Short::Drop(None)),
    ],
};

pub static VISITOR: Profile = Profile {
    name: "VISITOR",
    table: &VISITOR_TABLE,
    budget: 128 << 10,
    shares: &[],
    pruned: None,
};

/// `IOmnichannelSource` of a contact channel (`details`, `visitor.source`).
pub static OMNICHANNEL_SOURCE: Table = Table {
    name: "OMNICHANNEL_SOURCE",
    model: "OmnichannelSource",
    rules: &[
        // `SourceType` reads any string (`#[serde(other)]`).
        r("type", "kind", TOKEN, MAX_TOKEN, Slot::Lenient),
        r("id", "id", ID, MAX_ID, Slot::Opt),
        r("alias", "alias", LABEL, MAX_LABEL, Slot::Opt),
        r("label", "label", LABEL, MAX_LABEL, Slot::Opt),
        r("sidebarIcon", "sidebar_icon", TOKEN, MAX_TOKEN, Slot::Opt),
        r("defaultIcon", "default_icon", TOKEN, MAX_TOKEN, Slot::Opt),
        r("destination", "destination", LABEL, MAX_LABEL, Slot::Opt),
    ],
};

/// `visitor` of a contact channel: absent with an over-long visitor id
/// (the model's default, as a channel without one).
pub static CONTACT_VISITOR: Table = Table {
    name: "CONTACT_VISITOR",
    model: "ContactVisitor",
    rules: &[
        r("visitorId", "visitor_id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r(
            "source",
            "source",
            Class::Object(&OMNICHANNEL_SOURCE),
            0,
            Slot::Lenient,
        ),
    ],
};

/// `ContactChannel` (`omnichannel/contacts.channels`, `Contact.channels`).
pub static CONTACT_CHANNEL_TABLE: Table = Table {
    name: "CONTACT_CHANNEL",
    model: "ContactChannel",
    rules: &[
        r("name", "name", TOKEN, MAX_TOKEN, Slot::Req).over(Over::Empty),
        r(
            "visitor",
            "visitor",
            Class::Object(&CONTACT_VISITOR),
            0,
            Slot::Lenient,
        ),
        r("blocked", "blocked", BOOL, 0, Slot::Lenient),
        r("verified", "verified", BOOL, 0, Slot::Lenient),
        r(
            "details",
            "details",
            Class::Object(&OMNICHANNEL_SOURCE),
            0,
            Slot::Lenient,
        ),
        r(
            "lastChat",
            "last_chat",
            Class::Object(&LAST_CHAT),
            0,
            Slot::Lenient,
        ),
    ],
};

pub static CONTACT_CHANNEL: Profile = Profile {
    name: "CONTACT_CHANNEL",
    table: &CONTACT_CHANNEL_TABLE,
    budget: 16 << 10,
    shares: &[],
    pruned: None,
};

/// Channels of a contact kept (the first).
pub const MAX_CONTACT_CHANNELS: usize = 64;

/// The share of `Contact.channels`: 64 channels of up to 8 KiB of weight
/// (a channel with every field set weighs about 5.3 KB, one whose labels
/// reach their bounds about 13 KB: 40 such fit).
pub(super) const CONTACT_CHANNELS_SHARE: usize = 512 << 10;

static CONTACT_CHANNELS: ListRule = ListRule {
    elem: Elem::Object(&CONTACT_CHANNEL_TABLE),
    max: MAX_CONTACT_CHANNELS,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: false,
    shown: None,
};

/// `Contact` (`omnichannel/contacts.get`, `contacts.search`): made from a
/// visitor's registration or by an agent.
pub static CONTACT_TABLE: Table = Table {
    name: "CONTACT",
    model: "Contact",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        r("name", "name", LABEL, MAX_LABEL, Slot::Opt),
        r(
            "emails",
            "emails",
            Class::List(&VISITOR_EMAILS),
            0,
            Slot::Lenient,
        ),
        r(
            "phones",
            "phones",
            Class::List(&VISITOR_PHONES),
            0,
            Slot::Lenient,
        ),
        r("unknown", "unknown", BOOL, 0, Slot::Lenient),
        r(
            "channels",
            "channels",
            Class::List(&CONTACT_CHANNELS),
            0,
            Slot::Lenient,
        )
        .order(3, Short::Head),
        r(
            "lastChat",
            "last_chat",
            Class::Object(&LAST_CHAT),
            0,
            Slot::Lenient,
        ),
        r(
            "activity",
            "activity",
            Class::List(&ACTIVITY),
            0,
            Slot::Lenient,
        ),
        r(
            "preRegistration",
            "pre_registration",
            BOOL,
            0,
            Slot::Lenient,
        ),
        r("createdAt", "created_at", DATE, 0, Slot::Lenient),
        r("_updatedAt", "updated_at", DATE, 0, Slot::Lenient),
        // Read by no consumer.
        r(
            "contactManager",
            "contact_manager",
            Class::Value,
            4 * KIB,
            Slot::Any,
        )
        .order(10, Short::Drop(None)),
        r(
            "customFields",
            "custom_fields",
            Class::Value,
            64 * KIB,
            Slot::Any,
        )
        .order(10, Short::Drop(None)),
        r(
            "conflictingFields",
            "conflicting_fields",
            Class::Value,
            16 * KIB,
            Slot::Any,
        )
        .order(10, Short::Drop(None)),
    ],
};

/// A contact: 128 KiB of weight besides the share of its channels.
pub static CONTACT: Profile = Profile {
    name: "CONTACT",
    table: &CONTACT_TABLE,
    budget: (128 << 10) + CONTACT_CHANNELS_SHARE,
    shares: &[(3, CONTACT_CHANNELS_SHARE)],
    pruned: None,
};

/// `LivechatAgent.departments`: department ids, exact.
static AGENT_DEPARTMENTS: ListRule = ListRule {
    elem: Elem::Str(Class::Id, MAX_ID),
    max: 1000,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: true,
    shown: None,
};

/// `LivechatAgent` (`livechat/users/agent`, the forward picker): a user
/// whose `_id` is sent back as the forward's target (refused when over).
pub static LIVECHAT_AGENT_TABLE: Table = Table {
    name: "LIVECHAT_AGENT",
    model: "LivechatAgent",
    rules: &LIVECHAT_AGENT_RULES,
};

static LIVECHAT_AGENT_RULES: [Rule; 8] = extend(
    USER_RULES,
    &[
        "_id",
        "username",
        "name",
        "status",
        "statusLivechat",
        "emails",
    ],
    &[
        // Without USER's marks: the record has none.
        r(
            "username",
            "username",
            Class::Username,
            MAX_USERNAME,
            Slot::Opt,
        ),
        r("name", "name", LABEL, MAX_LABEL, Slot::Opt),
        rule_of(USER_RULES, "status").slot(Slot::Lenient),
    ],
    &[
        r(
            "departments",
            "departments",
            Class::List(&AGENT_DEPARTMENTS),
            0,
            Slot::Lenient,
        ),
        // Read by no consumer.
        r("livechat", "livechat", Class::Value, 4 * KIB, Slot::Any).order(10, Short::Drop(None)),
    ],
);

pub static LIVECHAT_AGENT: Profile = Profile {
    name: "LIVECHAT_AGENT",
    table: &LIVECHAT_AGENT_TABLE,
    budget: 32 << 10,
    shares: &[],
    pruned: None,
};

/// `Team` (`teams.info`, `teams.create`, the conversions, `rooms.info`
/// `team`; through `flatten` the entries of `teams.list`, `teams.listAll`
/// and `users.listTeams`). No consumer reads its ids or its name, so an
/// over-long one becomes empty and the team is never refused (a done
/// conversion stays done); a list entry with an over-long id is refused
/// before the gate (`rest::record`).
pub static TEAM_TABLE: Table = Table {
    name: "TEAM",
    model: "Team",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Empty),
        r("name", "name", Class::NameList, MAX_NAME_LIST, Slot::Req).over(Over::Empty),
        // `TeamType` reads any value.
        r("type", "kind", UINT, 0, Slot::Any),
        r("roomId", "room_id", ID, MAX_ID, Slot::Req).over(Over::Empty),
        r(
            "createdBy",
            "created_by",
            Class::Object(&USER_REF),
            0,
            Slot::Lenient,
        ),
        r("createdAt", "created_at", DATE, 0, Slot::Lenient),
        r("_updatedAt", "updated_at", DATE, 0, Slot::Lenient),
    ],
};

pub static TEAM: Profile = Profile {
    name: "TEAM",
    table: &TEAM_TABLE,
    budget: 32 << 10,
    shares: &[],
    pruned: None,
};

/// `e2e` of a member without the room key.
pub static RAW_E2E: Table = Table {
    name: "RAW_E2E",
    model: "RawE2e",
    rules: &[r(
        "public_key",
        "public_key",
        Class::Key,
        MAX_KEY,
        Slot::Opt,
    )],
};

/// A member without the room key (`e2e.getUsersOfRoomWithoutKey`,
/// `e2e.fetchUsersWaitingForGroupKey`): the id is the key's recipient
/// (refused when over); a public key over 16 KiB (no real one is) is
/// removed, and the member is then skipped as one without a key.
pub static RAW_USER_WITHOUT_KEY_TABLE: Table = Table {
    name: "RAW_USER_WITHOUT_KEY",
    model: "RawUserWithoutKey",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        r("e2e", "e2e", Class::Object(&RAW_E2E), 0, Slot::Opt),
        r("public_key", "public_key", Class::Key, MAX_KEY, Slot::Opt),
    ],
};

pub static RAW_USER_WITHOUT_KEY: Profile = Profile {
    name: "RAW_USER_WITHOUT_KEY",
    table: &RAW_USER_WITHOUT_KEY_TABLE,
    budget: 48 << 10,
    shares: &[],
    pruned: None,
};

/// `room` of a report and `rooms[]` of a reported author's row.
pub static REPORT_ROOM: Table = Table {
    name: "REPORT_ROOM",
    model: "ReportRoom",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry),
        r("name", "name", Class::NameList, MAX_NAME_LIST, Slot::Opt),
        r("fname", "fname", LABEL, MAX_LABEL, Slot::Opt),
        r("t", "t", TOKEN, MAX_TOKEN, Slot::Opt),
        r("federated", "federated", BOOL, 0, Slot::Lenient),
    ],
};

/// `ReportUser` (`user` of the moderation details): its id names the user
/// the console acts on (refused when over).
pub static REPORT_USER_TABLE: Table = Table {
    name: "REPORT_USER",
    model: "ReportUser",
    rules: &REPORT_USER_RULES,
};

const REPORT_USER_RULES: [Rule; 5] = [
    r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
    r(
        "username",
        "username",
        Class::Username,
        MAX_USERNAME,
        Slot::Opt,
    ),
    r("name", "name", LABEL, MAX_LABEL, Slot::Opt),
    r("emails", "emails", Class::List(&EMAILS), 0, Slot::Lenient),
    r("createdAt", "created_at", DATE, 0, Slot::Lenient),
];

pub static REPORT_USER: Profile = Profile {
    name: "REPORT_USER",
    table: &REPORT_USER_TABLE,
    budget: 16 << 10,
    shares: &[],
    pruned: None,
};

/// A [`REPORT_USER_TABLE`] inside a report or a row: an over-long id drops
/// the user (the row of `moderation.userReports` is refused before its
/// walk for that, see `UserReportsRow::gate`).
pub static REPORT_USER_ENTRY: Table = Table {
    name: "REPORT_USER_ENTRY",
    model: "ReportUser",
    rules: &REPORT_USER_ENTRY_RULES,
};

static REPORT_USER_ENTRY_RULES: [Rule; REPORT_USER_RULES.len()] = derive(
    &REPORT_USER_RULES,
    &[r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::DropEntry)],
    None,
);

/// Rooms of a reported author's row kept (the first).
pub const MAX_REPORT_ROOMS: usize = 64;

/// Weight of a walked report room with ordinary values (measured by
/// `report_rooms_within_their_share`).
pub(super) const REPORT_ROOM_WEIGHT: usize = 2_048;

/// The share of `rooms`: [`MAX_REPORT_ROOMS`] ordinary rooms and 10 %.
pub(super) const REPORT_ROOMS_SHARE: usize = MAX_REPORT_ROOMS * REPORT_ROOM_WEIGHT * 11 / 10;

static REPORT_ROOMS: ListRule = ListRule {
    elem: Elem::Object(&REPORT_ROOM),
    max: MAX_REPORT_ROOMS,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: false,
    shown: None,
};

/// Room ids of a reported author's row kept (read by no consumer).
const MAX_REPORT_ROOM_IDS: usize = 1_000;

static REPORT_ROOM_IDS: ListRule = ListRule {
    elem: Elem::Str(Class::Id, MAX_ID),
    max: MAX_REPORT_ROOM_IDS,
    keep: Keep::Head,
    total: None,
    mark: None,
    id_cost: true,
    shown: None,
};

/// Characters of a row's reported text kept: one table cell (the whole
/// message is in the details, gated as a message).
pub const MAX_REPORT_ROW_TEXT: usize = 1_000;

/// `ReportedMessagesRow` (`moderation.reportsByUsers`): `userId` opens the
/// details and is acted on (refused when over).
pub static REPORTED_MESSAGES_ROW_TABLE: Table = Table {
    name: "REPORTED_MESSAGES_ROW",
    model: "ReportedMessagesRow",
    rules: &[
        r("userId", "user_id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        r(
            "username",
            "username",
            Class::Username,
            MAX_USERNAME,
            Slot::Opt,
        ),
        r("name", "name", LABEL, MAX_LABEL, Slot::Opt),
        r("message", "message", LABEL, MAX_REPORT_ROW_TEXT, Slot::Opt),
        r("msgId", "msg_id", ID, MAX_ID, Slot::Opt),
        r("ts", "ts", DATE, 0, Slot::Lenient),
        r("count", "count", UINT, 0, Slot::Req),
        r(
            "rooms",
            "rooms",
            Class::List(&REPORT_ROOMS),
            0,
            Slot::Lenient,
        )
        .order(2, Short::Head),
        r(
            "roomIds",
            "room_ids",
            Class::List(&REPORT_ROOM_IDS),
            0,
            Slot::Lenient,
        ),
        r("isUserDeleted", "is_user_deleted", BOOL, 0, Slot::Lenient),
    ],
};

/// A row: 64 KiB of weight besides its room ids at their bound and the
/// share of its rooms.
pub static REPORTED_MESSAGES_ROW: Profile = Profile {
    name: "REPORTED_MESSAGES_ROW",
    table: &REPORTED_MESSAGES_ROW_TABLE,
    budget: (64 << 10) + MAX_REPORT_ROOM_IDS * (MAX_ID + super::ID_ENTRY_COST) + REPORT_ROOMS_SHARE,
    shares: &[(2, REPORT_ROOMS_SHARE)],
    pruned: None,
};

/// `UserReportsRow` (`moderation.userReports`): refused before its walk
/// without a usable `reportedUser._id` (`UserReportsRow::gate`).
pub static USER_REPORTS_ROW_TABLE: Table = Table {
    name: "USER_REPORTS_ROW",
    model: "UserReportsRow",
    rules: &[
        r(
            "reportedUser",
            "reported_user",
            Class::Object(&REPORT_USER_ENTRY),
            0,
            Slot::Req,
        ),
        r("count", "count", UINT, 0, Slot::Req),
        r("ts", "ts", DATE, 0, Slot::Lenient),
    ],
};

pub static USER_REPORTS_ROW: Profile = Profile {
    name: "USER_REPORTS_ROW",
    table: &USER_REPORTS_ROW_TABLE,
    budget: 16 << 10,
    shares: &[],
    pruned: None,
};

/// `ReportedMessage` (`moderation.user.reportedMessages`): the message
/// passes the message gate apart from the budget (its marks reach
/// `message.bounded`); a refused one is absent and the report stays.
pub static REPORTED_MESSAGE_TABLE: Table = Table {
    name: "REPORTED_MESSAGE",
    model: "ReportedMessage",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        r(
            "message",
            "message",
            Class::Record(&MESSAGE),
            0,
            Slot::Lenient,
        )
        .order(11, Short::Keep),
        r(
            "room",
            "room",
            Class::Object(&REPORT_ROOM),
            0,
            Slot::Lenient,
        ),
        r("ts", "ts", DATE, 0, Slot::Lenient),
    ],
};

pub static REPORTED_MESSAGE: Profile = Profile {
    name: "REPORTED_MESSAGE",
    table: &REPORTED_MESSAGE_TABLE,
    budget: 64 << 10,
    shares: &[],
    pruned: None,
};

/// `ModerationReport` (`moderation.reports`, `.reportInfo`,
/// `.user.reportsByUserId`): the reporter's reason is prose; the message as
/// in [`REPORTED_MESSAGE_TABLE`].
pub static MODERATION_REPORT_TABLE: Table = Table {
    name: "MODERATION_REPORT",
    model: "ModerationReport",
    rules: &[
        r("_id", "id", ID, MAX_ID, Slot::Req).over(Over::Refuse),
        r(
            "description",
            "description",
            Class::Prose,
            MAX_PROSE,
            Slot::Opt,
        ),
        r(
            "reportedBy",
            "reported_by",
            Class::Object(&REPORT_USER_ENTRY),
            0,
            Slot::Lenient,
        ),
        r(
            "reportedUser",
            "reported_user",
            Class::Object(&REPORT_USER_ENTRY),
            0,
            Slot::Lenient,
        ),
        r(
            "message",
            "message",
            Class::Record(&MESSAGE),
            0,
            Slot::Lenient,
        )
        .order(11, Short::Keep),
        r(
            "room",
            "room",
            Class::Object(&REPORT_ROOM),
            0,
            Slot::Lenient,
        ),
        r("ts", "ts", DATE, 0, Slot::Lenient),
        r("_hidden", "hidden", BOOL, 0, Slot::Lenient),
        // Read by no consumer.
        r(
            "moderationInfo",
            "moderation_info",
            Class::Value,
            16 * KIB,
            Slot::Any,
        )
        .order(10, Short::Drop(None)),
    ],
};

/// A report: 128 KiB of weight besides its message.
pub static MODERATION_REPORT: Profile = Profile {
    name: "MODERATION_REPORT",
    table: &MODERATION_REPORT_TABLE,
    budget: 128 << 10,
    shares: &[],
    pruned: None,
};

// Each share limits a list of its profile (risk R1 of commit 6b): a share
// is an order, and a table built by `extend` keeps the orders of its base.
const _: () = assert!(
    shares_named(&MESSAGE)
        && shares_named(&OUTBOX)
        && shares_named(&LAST_MESSAGE)
        && shares_named(&ROOM)
        && shares_named(&SUBSCRIPTION)
        && shares_named(&ADMIN_USER)
        && shares_named(&ADMIN_ROOM)
        && shares_named(&VIDEO_CONFERENCE)
        && shares_named(&CONTACT)
        && shares_named(&REPORTED_MESSAGES_ROW)
);
