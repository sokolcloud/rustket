//! Record responses, read one record at a time (design §3.2.1), and the
//! capped body reads every JSON answer of the client goes through.
//!
//! A response that holds records (messages, rooms, …) is not parsed into one
//! `Value`. An envelope visitor keeps the small scalars ([`Scalars`]), skips
//! every other unknown key without building it, and hands the keys that hold
//! records to their slots: a list ([`ListSlot`]), a single record
//! ([`OneSlot`]) or an object of more slots ([`NestedSlot`]). Each element is
//! built as a `Value` while its weight (`bound::value_weight`, §3.3.3, and
//! `bound::MAP_NODE_COST` for every object with an entry) is counted; once the weight passes the cap the element stops being built,
//! the rest of it is skipped and it is refused, except that a `lastMessage`,
//! an `md`, or an array or object under a key inside `attachments`, past
//! what is left of the cap minus a reserve (the cap / 32) is read as `null`
//! ([`value_of`]; an `md` past `bound::MAX_MD_WEIGHT`, which no model takes,
//! goes whatever is left): the room is kept
//! without its last message, the message without its formatting data or a
//! quote's or pin notice's copied parts. Its raw `ts` and `_updatedAt`
//! are taken whatever its fate. Its type's [`Record::from_element`] then
//! makes the model. Each element a list keeps is charged against the
//! answer's bound of kept bytes ([`super::RestConfig::answer_kept_cap`]).
//! A list of rooms or subscriptions near it loses parts of its records, the
//! heaviest first ([`Part`]); an answer still past it is
//! [`Error::BodyTooLarge`].
//!
//! A body of at most [`PARSE_IN_PLACE_MAX`] bytes is parsed from the collected
//! bytes. A longer one is parsed on a blocking thread that reads the bytes
//! collected so far and then the rest of the response through a bounded
//! channel of chunks; a cancelled caller drops the response and the channel,
//! and the parse ends on the closed channel.
//!
//! A response that is one record as a whole (`me`, an admin room, a video
//! call) is read by [`RootSlot`]: the whole top-level value is the element.
//! A `method.call` body is read whole (to [`METHOD_BODY_MAX`] at most); past
//! [`PARSE_IN_PLACE_MAX`] its parses run on a blocking thread.

use std::fmt;
use std::io::{self, Read};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::{Buf, Bytes};
use reqwest::Method;
use serde::Serialize;
use serde::de::{
    self, DeserializeOwned, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess,
    Visitor,
};
use serde_json::{Map, Number, Value};
use tokio::sync::mpsc;

use super::{Query, RestClient, error_body, redirect_error};
use crate::RcDate;
use crate::bound::{self, GateError, raw_key_weight, raw_node_weight};
use crate::error::{Error, MethodError, Result};
use crate::models::admin::{
    AdminRoom, AdminUser, ModerationReport, ReportUser, ReportedMessage, ReportedMessagesRow,
    SettingDef, UserInRole, UserReportsRow,
};
use crate::models::lenient::{Counted, DropLog, LoggedId, raw_time};
use crate::models::{
    AppInfo, AppLanguages, AppSetting, Contact, ContactChannel, CustomEmoji, CustomUserStatus,
    DirectoryEntry, History, Inquiry, JoinableCall, LivechatAgent, Message, Paginated, ReadReceipt,
    Removed, Room, RoomParent, RoomRole, RoomSummary, Setting, SlashCommand, Subscription,
    SyncMessages, Team, TeamAutocompleteItem, TeamListItem, TeamMember, TeamRoomOfUser,
    UpdatedSince, User, UserSummary, UserTeam, VideoConference,
};
use crate::proxy::RequestBuilder;

/// A record response of at most this many bytes is parsed from the collected
/// bytes; past it the parse moves to a blocking thread.
pub(crate) const PARSE_IN_PLACE_MAX: usize = 8 << 20;
/// Every other JSON body, and all pages of a list together: past this,
/// [`Error::BodyTooLarge`]. A body held whole is read to
/// [`RestClient::whole_body_max`], less on the phones.
pub(crate) const JSON_BODY_MAX: usize = 64 << 20;
/// Weight of one answer read as a `Value`, and of all pages of a list
/// together ([`RestClient::value_cap`], less on the phones): past this,
/// [`Error::BodyTooLarge`].
pub(crate) const VALUE_WEIGHT_MAX: usize = 128 << 20;
/// Weight of one element of a list read by [`RestClient::pages`], and of a
/// setting wherever it comes from: a heavier one is left out.
pub(crate) const LISTED_WEIGHT_MAX: usize = 4 << 20;
/// Elements asked for per page (server cap: `API_Upper_Count_Limit`, 100).
pub(crate) const PAGE: usize = 100;
/// Elements of one list, by pages or in one answer.
pub(crate) const LISTED_MAX: usize = 10_000;
/// The time limit of a whole list, in API timeouts.
const PAGES_TIMEOUTS: u32 = 5;
/// `method.call` bodies (one stored message is at most about 117 MB
/// double-encoded): past this, [`Error::BodyTooLarge`].
pub(crate) const METHOD_BODY_MAX: usize = 256 << 20;
/// Weight of one envelope scalar; a heavier one is absent (no check of the
/// envelope reads a value that large).
const SCALAR_WEIGHT_MAX: u64 = 64 << 10;
/// Weight a raw time is read to once its element is past the cap (a raw time
/// is at most 255 bytes).
const TIME_PROBE_WEIGHT: u64 = 4 << 10;
/// Chunks in flight between the response and a streamed parse.
const STREAM_CHUNKS: usize = 4;
/// Bytes a streamed parse reads ahead (serde_json reads one byte per call).
const STREAM_BUFFER: usize = 64 << 10;
/// Containers open at once in a streamed body: serde_json refuses the 128th
/// in a value it builds, as it refused the whole body before; [`Guard`]
/// refuses it in a value serde_json skips (that keeps one byte per open
/// container, without a limit).
const MAX_DEPTH: u32 = 127;
/// Reserved for a capped body by its declared length, at most.
const RESERVE_MAX: usize = 1 << 20;
/// What `tokio::time::sleep` clamps a delay to (about 30 years): adding
/// more to an `Instant` can overflow.
const FAR_FUTURE: Duration = Duration::from_secs(86_400 * 365 * 30);

// ===== capped body reads =====

/// How much of an answer is read as one `Value`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Caps {
    /// Bytes of the (decoded) body.
    pub(crate) body: usize,
    /// Weight of the value made of it.
    pub(crate) weight: u64,
}

/// What the sign-in screen asks a server nobody has signed in to yet
/// (`info`, `settings.oauth`, a few public settings).
pub(crate) const SIGN_IN_CAPS: Caps = Caps {
    body: 1 << 20,
    weight: 4 << 20,
};

/// A JSON text out of an answer as a `Value` of at most `cap` of weight:
/// `None` past it.
pub fn text_within(text: &str, cap: u64) -> serde_json::Result<Option<Value>> {
    body_within(text.as_bytes(), cap)
}

/// What one answer read by its [`Slots`] may take.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ListCaps {
    /// Bytes of the (decoded) body, streamed ones and skipped ones included.
    pub(crate) body: usize,
    /// What its lists keep ([`Kept`]).
    pub(crate) kept: usize,
    /// The largest cap of its slots' elements: a streamed string is not
    /// held past it ([`Guard`]).
    pub(crate) element: usize,
}

/// A body as a `Value` within `cap` of weight: `None` past it. Everything in
/// it counts, nothing is weighed apart. The JSON errors are those of
/// `serde_json::from_slice`.
pub(crate) fn body_within(body: &[u8], cap: u64) -> serde_json::Result<Option<Value>> {
    let mut weigh = Weigh::new(cap);
    weigh.whole = true;
    let mut de = serde_json::Deserializer::from_slice(body);
    let v = Build(&mut weigh).deserialize(&mut de)?;
    de.end()?;
    Ok((!weigh.over).then_some(v))
}

/// [`body_within`] of a whole answer, on a blocking thread past
/// [`PARSE_IN_PLACE_MAX`]; the body comes back for the error it may hold.
pub(crate) async fn weighed(body: Vec<u8>, cap: u64) -> Result<(Value, Vec<u8>)> {
    let long = body.len() > PARSE_IN_PLACE_MAX;
    let read = move || (body_within(&body, cap), body);
    let (v, body) = if long {
        off_worker(read).await?
    } else {
        read()
    };
    match v {
        Ok(Some(v)) => Ok((v, body)),
        Ok(None) => Err(Error::BodyTooLarge),
        Err(e) => Err(invalid_json(&e, body.len(), looks_like_html(&body))),
    }
}

/// Runs a parse off the async worker. A caller that goes away leaves it to
/// run to its end (it holds the body it was given, no more), and its result
/// is dropped.
async fn off_worker<T: Send + 'static>(parse: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    let job = tokio::task::spawn_blocking(move || {
        let _running = Running::enter();
        parse()
    });
    match job.await {
        Ok(r) => Ok(r),
        Err(e) => match e.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            Err(_) => Err(Error::Protocol("response parse cancelled".into())),
        },
    }
}

/// The error fields of a body too long to be parsed as an error
/// ([`super::ERROR_BODY_MAX`]), as a small JSON body: each within
/// [`SCALAR_WEIGHT_MAX`]. `None` when it is not a JSON object.
pub(crate) fn error_fields(body: &[u8]) -> Option<Vec<u8>> {
    let p = parse_slice(body, (), 0).ok()?;
    p.scalars.object.then(|| p.scalars.error_body())
}

/// Why a capped body read stopped.
pub(crate) enum ReadError {
    Http(reqwest::Error),
    TooLarge,
}

impl From<ReadError> for Error {
    fn from(e: ReadError) -> Self {
        match e {
            ReadError::Http(e) => e.into(),
            ReadError::TooLarge => Error::BodyTooLarge,
        }
    }
}

/// The whole body of `resp`, refused past `max` bytes. The count is over the
/// chunks as the parser sees them (decoded when the answer is compressed).
/// `content_length` is reqwest's exact size of that same decoded body (known
/// only when no decoding changes it, never the header of a compressed body),
/// so a longer one is refused before it is read.
pub(crate) async fn read_capped(
    mut resp: reqwest::Response,
    max: usize,
) -> std::result::Result<Vec<u8>, ReadError> {
    let mut out = match resp.content_length() {
        Some(n) if n > max as u64 => return Err(ReadError::TooLarge),
        // A declared length is not yet a body: reserve a little of it.
        Some(n) => Vec::with_capacity(usize::try_from(n).unwrap_or(0).min(RESERVE_MAX)),
        None => Vec::new(),
    };
    while let Some(chunk) = resp.chunk().await.map_err(ReadError::Http)? {
        if chunk.len() > max - out.len() {
            return Err(ReadError::TooLarge);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// The error of a body that is not JSON: serde's text without payload, the
/// bytes read, and a hint at an HTML page. Never the body.
pub(crate) fn invalid_json(e: &serde_json::Error, len: usize, html: bool) -> Error {
    Error::Protocol(format!(
        "invalid JSON: {}; {len} bytes{}",
        crate::SafeJsonError(e),
        if html { ", an HTML page?" } else { "" }
    ))
}

fn looks_like_html(body: &[u8]) -> bool {
    body.trim_ascii_start().starts_with(b"<")
}

// ===== records =====

/// What one element of a record response became.
pub(crate) enum Element<T> {
    /// The model, and what it costs to keep when a gate made it (otherwise
    /// the list charges the weight it read).
    Kept(T, Option<Cost>),
    /// Kept out by the client's bounds; nothing to reset for it.
    Refused,
    /// Failed to parse (counted as `dropped`, with today's consequences).
    Invalid(serde_json::Error),
}

/// What a record costs to keep: the parts it can be listed without, by
/// [`Part`], and all the rest. A list charges the sum and gives a part's
/// share back when it drops the part, so what it was charged and what it gets
/// back are one number.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Cost {
    own: u64,
    parts: [u64; Part::COUNT],
}

impl Cost {
    fn whole(own: u64) -> Self {
        Self {
            own,
            ..Self::default()
        }
    }
}

/// A record type read by [`ListSlot`] and [`OneSlot`]. `from_element` is the
/// one place that decides how an element's owned `Value` becomes the model.
pub(crate) trait Record: Sized + Send + 'static {
    fn from_element(v: Value) -> Element<Self>;

    /// Whether the record holds `part`; `None` when its list never drops it.
    fn has_part(&self, _part: Part) -> Option<bool> {
        None
    }

    /// Takes `part` out of the record.
    fn drop_part(&mut self, _part: Part) {}
}

/// A part a record is listed without when its answer keeps too much.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// As a last message the gate refused: none.
    LastMessage,
    /// As fields past the gate's bound: none, and the record's mark
    /// `custom_fields_dropped`.
    CustomFields,
}

impl Part {
    const COUNT: usize = 2;
    const ALL: [Self; Self::COUNT] = [Self::LastMessage, Self::CustomFields];
    /// The JSON keys, in the order of [`Self::ALL`].
    const KEYS: [&'static str; Self::COUNT] = ["lastMessage", "customFields"];
}

/// Today's typed parse: the model, or invalid; refused only when a nested
/// gated record outside a lenient slot was refused ([`bound::is_refusal`]).
pub(crate) fn typed<T: DeserializeOwned>(v: Value) -> Element<T> {
    match serde_json::from_value(v) {
        Ok(t) => Element::Kept(t, None),
        Err(e) if bound::is_refusal(&e) => Element::Refused,
        Err(e) => Element::Invalid(e),
    }
}

/// The gate under `p`, in place on the element's own value. The cost of a
/// [`Part`] the record can be listed without stands apart; one the model does
/// not hold (`null`, or a last message its own model refused) costs nothing.
///
/// A last message costs what it weighs as a value of its room, not its own
/// `weight`, which counts a mention as an identifier: less than the model
/// holds for it.
fn gated<T: bound::Bounded + Record>(v: Value, p: &bound::Profile) -> Element<T> {
    match bound::from_value_apart::<T, { Part::COUNT }>(v, p, Part::KEYS) {
        Ok((t, own, parts)) => {
            let mut cost = Cost::whole(own);
            for part in Part::ALL {
                let c = parts[part as usize];
                match t.has_part(part) {
                    None => cost.own = cost.own.saturating_add(c),
                    Some(true) => cost.parts[part as usize] = c,
                    Some(false) => {}
                }
            }
            Element::Kept(t, Some(cost))
        }
        Err(GateError::Refused(_)) => Element::Refused,
        Err(GateError::Invalid(e)) => Element::Invalid(e),
    }
}

impl Record for Message {
    fn from_element(v: Value) -> Element<Self> {
        gated(v, &bound::MESSAGE)
    }
}

/// An entry of a `remove` list whose `_id` or `rid` is over
/// [`bound::MAX_ID`] bytes or not a string is refused (design §3.3.6), as
/// the record it removes would be; absent, and a `null` `rid`, pass.
impl Record for Removed {
    fn from_element(v: Value) -> Element<Self> {
        let over = |key: &str, null_ok: bool| match v.get(key) {
            None => false,
            Some(Value::Null) => !null_ok,
            Some(Value::String(s)) => s.len() > bound::MAX_ID,
            Some(_) => true,
        };
        if over("_id", false) || over("rid", true) {
            let len = |key: &str| v.get(key).and_then(Value::as_str).map(str::len);
            let (id_len, rid_len) = (len("_id"), len("rid"));
            tracing::debug!(id_len, rid_len, "remove entry refused");
            return Element::Refused;
        }
        typed(v)
    }
}

impl Record for Room {
    fn from_element(v: Value) -> Element<Self> {
        gated(v, &bound::ROOM)
    }

    fn has_part(&self, part: Part) -> Option<bool> {
        Some(match part {
            Part::LastMessage => self.last_message.is_some(),
            Part::CustomFields => self.custom_fields.is_some(),
        })
    }

    fn drop_part(&mut self, part: Part) {
        match part {
            Part::LastMessage => self.last_message = None,
            Part::CustomFields => {
                self.bounded.custom_fields_dropped |= self.custom_fields.take().is_some();
            }
        }
    }
}

impl Record for Subscription {
    fn from_element(v: Value) -> Element<Self> {
        gated(v, &bound::SUBSCRIPTION)
    }

    fn has_part(&self, part: Part) -> Option<bool> {
        (part == Part::CustomFields).then_some(self.custom_fields.is_some())
    }

    fn drop_part(&mut self, part: Part) {
        if part == Part::CustomFields {
            self.bounded.custom_fields_dropped |= self.custom_fields.take().is_some();
        }
    }
}

impl Record for User {
    fn from_element(v: Value) -> Element<Self> {
        gated(v, &bound::USER)
    }
}

impl Record for Inquiry {
    fn from_element(v: Value) -> Element<Self> {
        gated(v, &bound::INQUIRY)
    }
}

/// The display variants (commit 6b), the member-written records of
/// commit 6d and the directory's rows: each through its own profile.
macro_rules! gated_records {
    ($($t:ty => $p:expr),+ $(,)?) => {
        $(impl Record for $t {
            fn from_element(v: Value) -> Element<Self> {
                gated(v, &$p)
            }
        })+
    };
}

gated_records!(
    UserSummary => bound::USER_SUMMARY,
    RoomSummary => bound::ROOM_SUMMARY,
    RoomParent => bound::ROOM_PARENT,
    TeamAutocompleteItem => bound::TEAM_AUTOCOMPLETE,
    AdminUser => bound::ADMIN_USER,
    AdminRoom => bound::ADMIN_ROOM,
    UserInRole => bound::USER_IN_ROLE,
    VideoConference => bound::VIDEO_CONFERENCE,
    ReadReceipt => bound::READ_RECEIPT,
    RoomRole => bound::ROOM_ROLE,
    JoinableCall => bound::JOINABLE_CALL,
    crate::models::Visitor => bound::VISITOR,
    Contact => bound::CONTACT,
    ContactChannel => bound::CONTACT_CHANNEL,
    LivechatAgent => bound::LIVECHAT_AGENT,
    Team => bound::TEAM,
    super::e2e::RawUserWithoutKey => bound::RAW_USER_WITHOUT_KEY,
    ReportUser => bound::REPORT_USER,
    ReportedMessagesRow => bound::REPORTED_MESSAGES_ROW,
    ReportedMessage => bound::REPORTED_MESSAGE,
    ModerationReport => bound::MODERATION_REPORT,
    DirectoryEntry => bound::DIRECTORY_ENTRY,
    crate::models::FileItem => bound::FILE_ITEM,
);

/// Refused before the walk without `reportedUser._id` ([`UserReportsRow::gate`]).
impl Record for UserReportsRow {
    fn from_element(v: Value) -> Element<Self> {
        match UserReportsRow::gate(v) {
            Ok(t) => Element::Kept(t, None),
            Err(GateError::Refused(_)) => Element::Refused,
            Err(GateError::Invalid(e)) => Element::Invalid(e),
        }
    }
}

/// A list entry of a team (`flatten` of the gated [`Team`]): refused when
/// its `_id` or `roomId` is a string over [`bound::MAX_ID`] bytes (the
/// gate of a team would leave the entry with an empty id); else the
/// derived code, whose `team` passes the gate.
fn team_entry<T: DeserializeOwned>(v: Value) -> Element<T> {
    let over = |key: &str| {
        v.get(key)
            .and_then(Value::as_str)
            .map(str::len)
            .filter(|n| *n > bound::MAX_ID)
    };
    if let Some(len) = over("_id").or_else(|| over("roomId")) {
        tracing::debug!(len, "team entry refused");
        return Element::Refused;
    }
    typed(v)
}

impl Record for TeamListItem {
    fn from_element(v: Value) -> Element<Self> {
        team_entry(v)
    }
}

impl Record for UserTeam {
    fn from_element(v: Value) -> Element<Self> {
        team_entry(v)
    }
}

/// Refused before the walk without `user._id` ([`TeamMember::gate`]).
impl Record for TeamMember {
    fn from_element(v: Value) -> Element<Self> {
        match TeamMember::gate(v) {
            Ok(t) => Element::Kept(t, None),
            Err(GateError::Refused(_)) => Element::Refused,
            Err(GateError::Invalid(e)) => Element::Invalid(e),
        }
    }
}

/// `null` is `None`, as serde reads an `Option` (`subscriptions.getOne` of a
/// room the user left).
impl<T: Record> Record for Option<T> {
    fn from_element(v: Value) -> Element<Self> {
        if v.is_null() {
            return Element::Kept(None, None);
        }
        match T::from_element(v) {
            Element::Kept(t, w) => Element::Kept(Some(t), w),
            Element::Refused => Element::Refused,
            Element::Invalid(e) => Element::Invalid(e),
        }
    }
}

/// Today's typed parse for the other types read through a slot: records
/// that hold a user, a room or a message as a part (their gates are not
/// this commit's), and the small values beside them.
macro_rules! typed_records {
    ($($t:ty),+ $(,)?) => {
        $(impl Record for $t {
            fn from_element(v: Value) -> Element<Self> {
                typed(v)
            }
        })+
    };
}

typed_records!(
    bool,
    TeamRoomOfUser,
    Setting,
    CustomUserStatus,
    SlashCommand,
    AppSetting,
);

/// What a string on the heap costs beside its bytes.
const STRING_COST: usize = 48;

/// Charged what its model holds: a table of tens of thousands is mostly
/// small strings, whose JSON values weigh ten times as much.
impl Record for CustomEmoji {
    fn from_element(v: Value) -> Element<Self> {
        match typed::<Self>(v) {
            Element::Kept(e, _) => {
                let etag = e.etag.as_deref().unwrap_or_default();
                let own = [&e.id, &e.name, &e.extension]
                    .into_iter()
                    .chain(&e.aliases)
                    .map(|s| s.len() + STRING_COST)
                    .sum::<usize>()
                    + etag.len()
                    + STRING_COST;
                Element::Kept(e, Some(Cost::whole(own as u64)))
            }
            other => other,
        }
    }
}

/// Its texts are bounded while they are taken out of the value, and charged
/// as they are kept.
impl Record for AppLanguages {
    fn from_element(v: Value) -> Element<Self> {
        match Self::from_value(&v) {
            Some(a) => {
                let own = a.texts_cost() as u64;
                Element::Kept(a, Some(Cost::whole(own)))
            }
            None => Element::Invalid(de::Error::custom("an app without an id")),
        }
    }
}

/// Charged also the filters it parsed out of its strings.
impl Record for SettingDef {
    fn from_element(v: Value) -> Element<Self> {
        let own = bound::held_weight(&v);
        match typed::<Self>(v) {
            Element::Kept(d, _) => {
                let own = [&d.enable_query, &d.display_query]
                    .into_iter()
                    .flatten()
                    .flat_map(|q| &q.filters)
                    .fold(own, |a, f| a.saturating_add(bound::held_weight(f)));
                Element::Kept(d, Some(Cost::whole(own)))
            }
            other => other,
        }
    }
}

/// Without its translations, which are most of an app and which nobody reads
/// from here ([`RestClient::apps_languages`] and `app_languages` have them).
impl Record for AppInfo {
    fn from_element(mut v: Value) -> Element<Self> {
        if let Some(o) = v.as_object_mut() {
            o.remove("languages");
        }
        let own = bound::held_weight(&v);
        match typed(v) {
            Element::Kept(a, _) => Element::Kept(a, Some(Cost::whole(own))),
            other => other,
        }
    }
}

fn log_refused<T>() {
    let ty = std::any::type_name::<T>();
    tracing::warn!(ty, "refusing a record past the weight cap");
}

// ===== building one value, by weight =====

/// The running weight of one value being read, against its cap.
struct Weigh {
    used: u64,
    cap: u64,
    over: bool,
    /// How many `attachments` values the one being read is inside
    /// ([`value_of`]): from 1 on, every array or object under a key is
    /// weighed apart.
    nest: u32,
    /// What a value weighed apart leaves of the weigher around it
    /// ([`Apart`]): the element's cap / [`RESERVE_DIVISOR`], taken where the
    /// element's weigher is made and the same in every weigher nested in it.
    reserve: u64,
    /// The value being read is kept or dropped as a whole (an `md`, a body or
    /// a result read as one value): nothing in it is weighed apart.
    whole: bool,
}

/// An element's cap over this is the room a value weighed apart leaves to
/// the rest of its level (16 MiB at [`bound::ELEMENT_HARD_CAP`]).
const RESERVE_DIVISOR: u64 = 32;

impl Weigh {
    /// The weigher of an element (a list's entry, a root record, a frame).
    fn new(cap: u64) -> Self {
        Self {
            used: 0,
            cap,
            over: false,
            nest: 0,
            reserve: cap / RESERVE_DIVISOR,
            whole: false,
        }
    }

    /// A weigher for a part of the element `self` is reading: its own
    /// `cap`, the element's reserve.
    fn nested(&self, cap: u64) -> Self {
        Self {
            used: 0,
            cap,
            over: false,
            nest: 0,
            reserve: self.reserve,
            whole: self.whole,
        }
    }

    /// Adds `w`; `false` once the total has passed the cap (and from then on).
    fn add(&mut self, w: u64) -> bool {
        if !self.over {
            self.used = self.used.saturating_add(w);
            self.over = self.used > self.cap;
        }
        !self.over
    }
}

/// The kept bytes of one answer, against
/// [`super::RestConfig::answer_kept_cap`]: every list of the answer charges
/// each element it keeps (a repeated key does not give its charge back).
pub(crate) struct Kept {
    used: u64,
    cap: u64,
    /// The bound was passed: the parse stopped with [`KEPT_OVER_TEXT`].
    over: bool,
    /// What the custom fields in `used` cost.
    fields: u64,
    /// The parts the records of the list being read still have, by [`Part`]:
    /// what each was charged, and its record's place in the list.
    parts: [Vec<(u64, usize)>; Part::COUNT],
    /// Parts every further element of the answer is listed without.
    without: [bool; Part::COUNT],
}

/// The custom fields of one answer may cost its bound over this. Rustket
/// reads only those of its own service room, so the others may not crowd out
/// the list.
const FIELDS_DIVISOR: u64 = 8;

impl Kept {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            used: 0,
            cap: cap as u64,
            over: false,
            fields: 0,
            parts: Default::default(),
            without: [false; Part::COUNT],
        }
    }

    /// Keeps `t`, of cost `cost`, in `items`: charged are the element and
    /// the growth of its list (whose capacity doubles), and its cost. Past
    /// the bound parts of the list's records are dropped; `false` when that
    /// was not enough.
    fn keep<T: Record>(&mut self, items: &mut Vec<T>, mut t: T, cost: Cost) -> bool {
        if items.is_empty() {
            // The places are those of this list.
            self.parts.iter_mut().for_each(Vec::clear);
        }
        let size = 2 * std::mem::size_of::<T>() as u64;
        self.used = self.used.saturating_add(size).saturating_add(cost.own);
        for part in Part::ALL {
            let c = cost.parts[part as usize];
            if c == 0 {
                continue;
            }
            if self.without[part as usize] {
                t.drop_part(part);
                continue;
            }
            self.used = self.used.saturating_add(c);
            if part == Part::CustomFields {
                self.fields = self.fields.saturating_add(c);
            }
            self.parts[part as usize].push((c, items.len()));
        }
        items.push(t);
        let fields_max = self.cap / FIELDS_DIVISOR;
        if self.fields > fields_max {
            self.lighten(items, Part::CustomFields, |k| k.fields <= fields_max / 2);
        }
        for part in Part::ALL {
            if self.used > self.cap {
                self.lighten(items, part, |k| k.used <= k.cap / 2);
            }
        }
        self.over |= self.used > self.cap;
        !self.over
    }

    /// Whether an element of cost `cost` can still be kept.
    fn has_room<T>(&self, cost: &Cost) -> bool {
        let size = 2 * std::mem::size_of::<T>() as u64;
        let parts = cost
            .parts
            .iter()
            .fold(cost.own, |a, c| a.saturating_add(*c));
        self.used.saturating_add(size).saturating_add(parts) <= self.cap
    }

    /// Drops `part` of the records of `items`, the heaviest first, until
    /// `enough`; when all of them do not do, also of every element to come.
    /// So the list is looked through again only after it grew by as much as
    /// this freed.
    fn lighten<T: Record>(&mut self, items: &mut [T], part: Part, enough: impl Fn(&Self) -> bool) {
        if self.without[part as usize] {
            return;
        }
        self.parts[part as usize].sort_unstable();
        let mut dropped = 0usize;
        while !enough(self) {
            let Some((cost, i)) = self.parts[part as usize].pop() else {
                break;
            };
            items[i].drop_part(part);
            dropped += 1;
            self.used = self.used.saturating_sub(cost);
            if part == Part::CustomFields {
                self.fields = self.fields.saturating_sub(cost);
            }
        }
        self.without[part as usize] = !enough(self);
        if dropped > 0 {
            tracing::warn!(
                ty = std::any::type_name::<T>(),
                ?part,
                dropped,
                "records listed without a part: the answer keeps too much"
            );
        }
    }
}

/// The error a list gives when its answer passed its bound of kept bytes;
/// the parse maps it to [`Error::BodyTooLarge`] (by [`Kept::over`], not by
/// the text).
const KEPT_OVER_TEXT: &str = "answer past its bound of kept bytes";

fn skip_seq<'de, A: SeqAccess<'de>>(mut seq: A) -> std::result::Result<(), A::Error> {
    while seq.next_element::<IgnoredAny>()?.is_some() {}
    Ok(())
}

fn skip_map<'de, A: MapAccess<'de>>(mut map: A) -> std::result::Result<(), A::Error> {
    while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
    Ok(())
}

/// Builds a `Value` as `serde_json` does, counting its weight. Once the cap is
/// passed it builds nothing more (what it held is released), skips the rest
/// of the value and gives `Null`: the caller looks at [`Weigh::over`].
struct Build<'a>(&'a mut Weigh);

impl<'de> DeserializeSeed<'de> for Build<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl Build<'_> {
    fn leaf(self, v: Value) -> Value {
        if self.0.add(raw_node_weight(0)) {
            v
        } else {
            Value::Null
        }
    }
}

impl<'de> Visitor<'de> for Build<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_bool<E: de::Error>(self, b: bool) -> std::result::Result<Value, E> {
        Ok(self.leaf(Value::Bool(b)))
    }

    fn visit_i64<E: de::Error>(self, n: i64) -> std::result::Result<Value, E> {
        Ok(self.leaf(Value::Number(n.into())))
    }

    fn visit_u64<E: de::Error>(self, n: u64) -> std::result::Result<Value, E> {
        Ok(self.leaf(Value::Number(n.into())))
    }

    fn visit_f64<E: de::Error>(self, n: f64) -> std::result::Result<Value, E> {
        Ok(self.leaf(Number::from_f64(n).map_or(Value::Null, Value::Number)))
    }

    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<Value, E> {
        Ok(if self.0.add(raw_node_weight(s.len())) {
            Value::String(s.to_owned())
        } else {
            Value::Null
        })
    }

    fn visit_string<E: de::Error>(self, s: String) -> std::result::Result<Value, E> {
        Ok(if self.0.add(raw_node_weight(s.len())) {
            Value::String(s)
        } else {
            Value::Null
        })
    }

    fn visit_unit<E: de::Error>(self) -> std::result::Result<Value, E> {
        Ok(self.leaf(Value::Null))
    }

    fn visit_none<E: de::Error>(self) -> std::result::Result<Value, E> {
        Ok(self.leaf(Value::Null))
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        Build(self.0).deserialize(d)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        let st = self.0;
        if !st.add(raw_node_weight(0)) {
            skip_seq(seq)?;
            return Ok(Value::Null);
        }
        let mut out = Vec::new();
        while let Some(v) = seq.next_element_seed(Build(&mut *st))? {
            if st.over {
                drop(out);
                skip_seq(seq)?;
                return Ok(Value::Null);
            }
            out.push(v);
        }
        Ok(Value::Array(out))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        let st = self.0;
        if !st.add(raw_node_weight(0)) {
            skip_map(map)?;
            return Ok(Value::Null);
        }
        let mut out = Map::new();
        while let Some(key) = map.next_key_seed(Key {
            first: out.is_empty(),
            st: &mut *st,
        })? {
            let Some(key) = key else {
                drop(out);
                map.next_value::<IgnoredAny>()?;
                skip_map(map)?;
                return Ok(Value::Null);
            };
            let v = value_of(&mut map, &key, st)?;
            if st.over {
                drop(out);
                skip_map(map)?;
                return Ok(Value::Null);
            }
            out.insert(key, v);
        }
        Ok(Value::Object(out))
    }
}

/// The value of `key` in an object that [`Build`] (or a seed built on it)
/// reads within `st`. Weighed apart: at any depth the value of `lastMessage`
/// (a room's or an inquiry's last message) and of `md`; and inside an
/// `attachments` value (`st.nest > 0`) the value of every key that is an
/// array or an object, whatever its name ([`Apart`]): what a quote or a pin
/// notice copies from another message (`md`, `attachments`, `translations`,
/// `content`, ...) sits there, so one member's heavy message would otherwise
/// take every message quoting or pinning it with it. Never apart: a scalar
/// inside `attachments` (the `description` an edit starts from is never
/// dropped on its own), the entries of a list, and a message's own keys
/// (its `attachments`, `content`, `translations`): a message heavy there is
/// refused whole. A value weighed apart is built with a weigher of its own
/// against what is left of the cap minus the element's reserve (its cap /
/// [`RESERVE_DIVISOR`]): if it fits, it is kept and charged to `st`; if not,
/// nothing of it is kept, the rest of it is only scanned and it is `Null`
/// (charged as one), as if the server had not sent that key. Apart values
/// nest: an inner one is weighed against what is left of the one around it,
/// minus the same reserve. So a record is read as `serde_json` reads it when
/// every apart value ends with the reserve to spare at its level (always up
/// to cap × (1 − depth / 32), depth counting the apart levels), and it is
/// refused only when its own part (one value per dropped part) passes the
/// cap, or passes the reserve after a kept apart value. `st.nest` counts the `attachments` values being read. Inside an
/// `md` nothing is apart: it is kept or dropped as a whole, and one past
/// [`bound::MAX_MD_WEIGHT`] is [`refused_md`] whatever is left.
fn value_of<'de, A: MapAccess<'de>>(
    map: &mut A,
    key: &str,
    st: &mut Weigh,
) -> std::result::Result<Value, A::Error> {
    if st.whole {
        return map.next_value_seed(Build(st));
    }
    let raise = key == "attachments";
    if matches!(key, "lastMessage" | "md") {
        return map.next_value_seed(Apart {
            st,
            raise: false,
            scalars: true,
            md: key == "md",
        });
    }
    if st.nest > 0 {
        return map.next_value_seed(Apart {
            st,
            raise,
            scalars: false,
            md: false,
        });
    }
    st.nest += u32::from(raise);
    let v = map.next_value_seed(Build(&mut *st));
    st.nest -= u32::from(raise);
    v
}

/// One value weighed apart from `st` ([`value_of`]): an array or an object
/// is built with a weigher of its own; a scalar too when `scalars`, otherwise
/// it is built within `st` by [`Build`]'s own visitor, as if not apart (no
/// allocation, the same weight). The seed learns which it is when serde calls
/// its visitor. `raise`: the value is an `attachments` value. `md`: it is an
/// `md`, which has a limit of its own ([`bound::MAX_MD_WEIGHT`]) wherever
/// more than that is left.
struct Apart<'a> {
    st: &'a mut Weigh,
    raise: bool,
    scalars: bool,
    md: bool,
}

/// What stands for an `md` over its own limit: a tree deeper than the models
/// take, so that they drop it and mark the loss as for any other tree
/// outside their limits.
fn refused_md() -> Value {
    (0..crate::models::md::MAX_MD_DEPTH)
        .fold(Value::Array(Vec::new()), |v, _| Value::Array(vec![v]))
}

impl Apart<'_> {
    /// Builds the value with a weigher of its own, against what is left of
    /// `st` minus the element's reserve, and charges it to `st`; past that
    /// (or with no more than the reserve left) it is `Null`. The reserve is
    /// what the rest of `st`'s level always keeps after a kept apart value,
    /// so a copied part sized to what is left does not by itself make the
    /// record around it (a quoting message, a pin notice, a room through
    /// the keys after its `lastMessage`) fail. That record is still refused
    /// when its own part after the kept value weighs more than the reserve,
    /// and other members can grow a quoting message's or a pin notice's own
    /// part that far (tens of thousands of reactions or thread followers);
    /// a room's keys after its `lastMessage` stay far under it.
    fn apart<E>(
        self,
        build: impl FnOnce(Build<'_>) -> std::result::Result<Value, E>,
    ) -> std::result::Result<Value, E> {
        let st = self.st;
        let left = st.cap.saturating_sub(st.used);
        let room = left.saturating_sub(st.reserve);
        let own = self.md && bound::MAX_MD_WEIGHT < room;
        let mut apart = st.nested(if own { bound::MAX_MD_WEIGHT } else { room });
        apart.nest = st.nest + u32::from(self.raise);
        apart.whole = self.md;
        let v = build(Build(&mut apart))?;
        if apart.over && own {
            let v = refused_md();
            st.add(bound::value_weight(&v));
            Ok(v)
        } else if apart.over {
            st.add(raw_node_weight(0));
            Ok(Value::Null)
        } else {
            st.add(apart.used);
            Ok(v)
        }
    }

    fn scalar<E>(
        self,
        build: impl FnOnce(Build<'_>) -> std::result::Result<Value, E>,
    ) -> std::result::Result<Value, E> {
        if self.scalars {
            self.apart(build)
        } else {
            build(Build(self.st))
        }
    }
}

impl<'de> DeserializeSeed<'de> for Apart<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Apart<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_bool<E: de::Error>(self, b: bool) -> std::result::Result<Value, E> {
        self.scalar(|v| v.visit_bool(b))
    }

    fn visit_i64<E: de::Error>(self, n: i64) -> std::result::Result<Value, E> {
        self.scalar(|b| b.visit_i64(n))
    }

    fn visit_u64<E: de::Error>(self, n: u64) -> std::result::Result<Value, E> {
        self.scalar(|b| b.visit_u64(n))
    }

    fn visit_f64<E: de::Error>(self, n: f64) -> std::result::Result<Value, E> {
        self.scalar(|b| b.visit_f64(n))
    }

    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<Value, E> {
        self.scalar(|b| b.visit_str(s))
    }

    fn visit_string<E: de::Error>(self, s: String) -> std::result::Result<Value, E> {
        self.scalar(|b| b.visit_string(s))
    }

    fn visit_unit<E: de::Error>(self) -> std::result::Result<Value, E> {
        self.scalar(|b| b.visit_unit())
    }

    fn visit_none<E: de::Error>(self) -> std::result::Result<Value, E> {
        self.scalar(|b| b.visit_none())
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        self.deserialize(d)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<Value, A::Error> {
        self.apart(|b| b.visit_seq(seq))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<Value, A::Error> {
        self.apart(|b| b.visit_map(map))
    }
}

/// One whole JSON text built by [`Build`] within `cap` of raw weight: the
/// value and its weight, or `None` once the cap was passed (what was built
/// is released and the rest of the text is only scanned). Up to the cap it
/// errors as `serde_json::from_str::<Value>` does, trailing characters
/// included, except inside a value weighed apart that is dropped (it does not
/// fit, or it is the 32nd nested apart level, which has nothing left): the
/// rest of that value is skipped by `serde_json`'s iterative `ignore_value`,
/// which checks syntax only (no depth limit, no number range), so a light
/// text over 128 deep under 32 apart levels is `Ok` (with `null` there)
/// where `from_str` errors. Past the cap the rest is checked the same way,
/// so such a text is over the cap, not an error.
pub(crate) fn value_within(text: &str, cap: u64) -> serde_json::Result<(Option<Value>, u64)> {
    let mut weigh = Weigh::new(cap);
    let mut de = serde_json::Deserializer::from_str(text);
    let v = Build(&mut weigh).deserialize(&mut de)?;
    de.end()?;
    Ok(((!weigh.over).then_some(v), weigh.used))
}

/// For the stack test (`tests/stack.rs`): builds `text` with
/// [`value_within`], the builder every DDP frame and every gated REST record
/// is read with, clones and drops what it built, and gives the nesting of
/// the value (a scalar is 1), or `None` past the cap.
#[doc(hidden)]
pub fn built_depth(text: &str, cap: u64) -> serde_json::Result<Option<usize>> {
    let Some(v) = value_within(text, cap)?.0 else {
        return Ok(None);
    };
    let copy = v.clone();
    drop(v);
    let mut most = 0;
    let mut stack = vec![(&copy, 1usize)];
    while let Some((v, d)) = stack.pop() {
        most = most.max(d);
        match v {
            Value::Array(a) => stack.extend(a.iter().map(|x| (x, d + 1))),
            Value::Object(o) => stack.extend(o.values().map(|x| (x, d + 1))),
            _ => {}
        }
    }
    Ok(Some(most))
}

/// An object key, counted; `None` (nothing allocated) once the cap is passed.
struct Key<'a> {
    st: &'a mut Weigh,
    /// The object's first key, charged with the map's node.
    first: bool,
}

/// What an object key adds, with the node of the map for its `first`.
fn key_cost(len: usize, first: bool) -> u64 {
    raw_key_weight(len).saturating_add(if first { bound::MAP_NODE_COST } else { 0 })
}

impl<'de> DeserializeSeed<'de> for Key<'_> {
    type Value = Option<String>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Self::Value, D::Error> {
        d.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for Key<'_> {
    type Value = Option<String>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an object key")
    }

    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<Self::Value, E> {
        Ok(self
            .st
            .add(key_cost(s.len(), self.first))
            .then(|| s.to_owned()))
    }

    fn visit_string<E: de::Error>(self, s: String) -> std::result::Result<Self::Value, E> {
        Ok(self.st.add(key_cost(s.len(), self.first)).then_some(s))
    }
}

// ===== one element of a list, with its raw times =====

#[derive(Clone, Copy)]
enum TimeKey {
    Ts,
    UpdatedAt,
}

impl TimeKey {
    fn name(self) -> &'static str {
        match self {
            Self::Ts => "ts",
            Self::UpdatedAt => "_updatedAt",
        }
    }
}

/// The raw times of one element (last key wins, as in its `Value`).
#[derive(Default)]
struct Times {
    ts: Option<RcDate>,
    updated: Option<RcDate>,
}

enum ElementKey {
    Time(TimeKey),
    Kept(String),
    /// Past the cap: the value is skipped.
    Skip,
}

struct ElementKeySeed<'a> {
    st: &'a mut Weigh,
    first: bool,
}

impl<'de> DeserializeSeed<'de> for ElementKeySeed<'_> {
    type Value = ElementKey;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<ElementKey, D::Error> {
        d.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for ElementKeySeed<'_> {
    type Value = ElementKey;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an object key")
    }

    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<ElementKey, E> {
        let time = match s {
            "ts" => Some(TimeKey::Ts),
            "_updatedAt" => Some(TimeKey::UpdatedAt),
            _ => None,
        };
        // A time key is read even past the cap; any other key only before it.
        let building = self.st.add(key_cost(s.len(), self.first));
        Ok(match time {
            Some(t) => ElementKey::Time(t),
            None if building => ElementKey::Kept(s.to_owned()),
            None => ElementKey::Skip,
        })
    }
}

/// One element of a list: [`Build`], and its top-level `ts` and `_updatedAt`
/// taken as raw times wherever they stand, also once the cap was passed.
struct ElementSeed<'a> {
    st: &'a mut Weigh,
    times: &'a mut Times,
}

impl<'de> DeserializeSeed<'de> for ElementSeed<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for ElementSeed<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_bool<E: de::Error>(self, b: bool) -> std::result::Result<Value, E> {
        Build(self.st).visit_bool(b)
    }

    fn visit_i64<E: de::Error>(self, n: i64) -> std::result::Result<Value, E> {
        Build(self.st).visit_i64(n)
    }

    fn visit_u64<E: de::Error>(self, n: u64) -> std::result::Result<Value, E> {
        Build(self.st).visit_u64(n)
    }

    fn visit_f64<E: de::Error>(self, n: f64) -> std::result::Result<Value, E> {
        Build(self.st).visit_f64(n)
    }

    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<Value, E> {
        Build(self.st).visit_str(s)
    }

    fn visit_string<E: de::Error>(self, s: String) -> std::result::Result<Value, E> {
        Build(self.st).visit_string(s)
    }

    fn visit_unit<E: de::Error>(self) -> std::result::Result<Value, E> {
        Build(self.st).visit_unit()
    }

    fn visit_none<E: de::Error>(self) -> std::result::Result<Value, E> {
        Build(self.st).visit_none()
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<Value, A::Error> {
        Build(self.st).visit_seq(seq)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        let ElementSeed { st, times } = self;
        // `out` is `Some` exactly while the element is within the cap.
        let mut out = st.add(raw_node_weight(0)).then(Map::new);
        let mut first = true;
        while let Some(key) = map.next_key_seed(ElementKeySeed {
            st: &mut *st,
            first,
        })? {
            first = false;
            if st.over {
                out = None;
            }
            match key {
                ElementKey::Time(t) => {
                    // Room for the whole value while building, so that it
                    // is built as any other; past the cap, a small probe.
                    let room = if st.over {
                        TIME_PROBE_WEIGHT
                    } else {
                        (st.cap - st.used).max(TIME_PROBE_WEIGHT)
                    };
                    let mut local = st.nested(room);
                    let v = map.next_value_seed(Build(&mut local))?;
                    let at = (!local.over).then(|| raw_time(&v)).flatten();
                    match t {
                        TimeKey::Ts => times.ts = at,
                        TimeKey::UpdatedAt => times.updated = at,
                    }
                    if local.over {
                        st.over = true;
                    } else {
                        st.add(local.used);
                    }
                    match out.as_mut() {
                        Some(o) if !st.over => {
                            o.insert(t.name().to_owned(), v);
                        }
                        _ => out = None,
                    }
                }
                ElementKey::Kept(k) => {
                    let v = value_of(&mut map, &k, st)?;
                    match out.as_mut() {
                        Some(o) if !st.over => {
                            o.insert(k, v);
                        }
                        _ => out = None,
                    }
                }
                ElementKey::Skip => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(out.map_or(Value::Null, Value::Object))
    }
}

/// Accepts any JSON value other than the visitor's own kind, consuming it.
macro_rules! accept_other_values {
    () => {
        fn visit_bool<E: de::Error>(self, _: bool) -> std::result::Result<(), E> {
            Ok(())
        }
        fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<(), E> {
            Ok(())
        }
        fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<(), E> {
            Ok(())
        }
        fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<(), E> {
            Ok(())
        }
        fn visit_str<E: de::Error>(self, _: &str) -> std::result::Result<(), E> {
            Ok(())
        }
        fn visit_unit<E: de::Error>(self) -> std::result::Result<(), E> {
            Ok(())
        }
        fn visit_none<E: de::Error>(self) -> std::result::Result<(), E> {
            Ok(())
        }
    };
}

/// The elements of one list into `out`. Anything but an array is an empty
/// list, as with `lenient::counted`.
struct ListSeed<'a, T> {
    cap: u64,
    most: usize,
    values: bool,
    cut: Option<&'a mut bool>,
    out: &'a mut Counted<T>,
    kept: &'a mut Kept,
}

impl<'de, T: Record> DeserializeSeed<'de> for ListSeed<'_, T> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de, T: Record> Visitor<'de> for ListSeed<'_, T> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list of records")
    }

    accept_other_values!();

    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> std::result::Result<(), A::Error> {
        if !self.values {
            return skip_map(map);
        }
        let mut log = DropLog::default();
        while map.next_key::<IgnoredAny>()?.is_some() {
            let (mut st, mut times) = (Weigh::new(self.cap), Times::default());
            let v = map.next_value_seed(ElementSeed {
                st: &mut st,
                times: &mut times,
            })?;
            self.take(&mut log, v, &st, times)?;
        }
        self.end(&log);
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> std::result::Result<(), A::Error> {
        let mut log = DropLog::default();
        loop {
            let (mut st, mut times) = (Weigh::new(self.cap), Times::default());
            let seed = ElementSeed {
                st: &mut st,
                times: &mut times,
            };
            let Some(v) = seq.next_element_seed(seed)? else {
                self.end(&log);
                return Ok(());
            };
            self.take(&mut log, v, &st, times)?;
        }
    }
}

impl<T: Record> ListSeed<'_, T> {
    /// Takes one element read; an error once the list is past its bounds,
    /// unless it is one that is cut there.
    fn take<E: de::Error>(
        &mut self,
        log: &mut DropLog,
        v: Value,
        st: &Weigh,
        times: Times,
    ) -> std::result::Result<(), E> {
        if self.out.raw_len >= self.most {
            self.kept.over = true;
            tracing::warn!(
                ty = std::any::type_name::<T>(),
                most = self.most,
                "a list longer than asked for"
            );
            return Err(de::Error::custom(KEPT_OVER_TEXT));
        }
        let cut = self.cut.as_deref_mut();
        if !take_element(self.out, log, v, st, times, self.kept, cut) {
            tracing::warn!(
                ty = std::any::type_name::<T>(),
                kept = self.out.items.len(),
                "answer past its bound of kept bytes"
            );
            return Err(de::Error::custom(KEPT_OVER_TEXT));
        }
        Ok(())
    }

    fn end(&self, log: &DropLog) {
        log.finish::<T>(self.out.refused, self.out.dropped);
        if self.cut.as_deref() == Some(&true) {
            tracing::warn!(
                ty = std::any::type_name::<T>(),
                kept = self.out.items.len(),
                of = self.out.raw_len,
                "a list past its bounds: cut"
            );
        }
    }
}

/// Counts one element read into `out` and keeps its model if it has one,
/// charged to `kept` (its cost by the gate, else the weight read); a refused
/// or invalid element costs nothing. `false` when the answer passed its
/// bound ([`Kept::keep`]). With `cut` it never does: the first element there
/// is no room for and every later one are refused, and `cut` says so. A
/// refusal by the gate is logged by the gate (debug, lengths only).
fn take_element<T: Record>(
    out: &mut Counted<T>,
    log: &mut DropLog,
    v: Value,
    st: &Weigh,
    times: Times,
    kept: &mut Kept,
    cut: Option<&mut bool>,
) -> bool {
    out.raw_len += 1;
    out.note_times(times.ts, times.updated);
    if cut.as_deref() == Some(&true) {
        out.refused += 1;
        return true;
    }
    if st.over {
        out.refused += 1;
        if log.take_line() {
            log_refused::<T>();
        }
        return true;
    }
    let id = LoggedId::of(&v);
    match T::from_element(v) {
        Element::Kept(t, w) => {
            let cost = w.unwrap_or(Cost::whole(st.used));
            if let Some(cut) = cut
                && !kept.has_room::<T>(&cost)
            {
                *cut = true;
                out.refused += 1;
                return true;
            }
            if !kept.keep(&mut out.items, t, cost) {
                return false;
            }
        }
        Element::Refused => out.refused += 1,
        Element::Invalid(e) => {
            out.dropped += 1;
            if log.take_line() {
                id.log_skipped::<T>(&e);
            }
        }
    }
    true
}

// ===== the envelope =====

/// One key of an envelope that holds records.
pub(crate) trait Slot: Send + 'static {
    fn key(&self) -> &'static str;
    /// Forgets an earlier value of the key: when a key repeats, the last one
    /// wins, as in a `Value`, and what the earlier one held is released first.
    fn reset(&mut self);
    /// Reads the key's value; a list charges what it keeps to `kept`.
    fn read<'de, D: Deserializer<'de>>(
        &mut self,
        d: D,
        kept: &mut Kept,
    ) -> std::result::Result<(), D::Error>;
}

/// The slots of one envelope (a tuple of [`Slot`]s, or a [`RootSlot`]).
pub(crate) trait Slots: Send + 'static {
    fn find(&self, key: &str) -> Option<usize>;
    fn reset(&mut self);
    fn read<'de, A: MapAccess<'de>>(
        &mut self,
        i: usize,
        map: &mut A,
        kept: &mut Kept,
    ) -> std::result::Result<(), A::Error>;

    /// The whole body is one record ([`RootSlot`]): [`Self::read_root`]
    /// reads it instead of the envelope's keys.
    fn is_root(&self) -> bool {
        false
    }

    /// Reads the whole body, its envelope scalars into `scalars`; only
    /// called when [`Self::is_root`].
    fn read_root<'de, D: Deserializer<'de>>(
        &mut self,
        d: D,
        _scalars: &mut Scalars,
    ) -> std::result::Result<(), D::Error> {
        d.deserialize_any(IgnoredAny).map(drop)
    }
}

struct SlotSeed<'a, S>(&'a mut S, &'a mut Kept);

impl<'de, S: Slot> DeserializeSeed<'de> for SlotSeed<'_, S> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        self.0.reset();
        self.0.read(d, self.1)
    }
}

macro_rules! slots_tuple {
    ($($n:tt $t:ident),+) => {
        impl<$($t: Slot),+> Slots for ($($t,)+) {
            fn find(&self, key: &str) -> Option<usize> {
                $(if self.$n.key() == key {
                    return Some($n);
                })+
                None
            }

            fn reset(&mut self) {
                $(self.$n.reset();)+
            }

            fn read<'de, M: MapAccess<'de>>(
                &mut self,
                i: usize,
                map: &mut M,
                kept: &mut Kept,
            ) -> std::result::Result<(), M::Error> {
                match i {
                    $($n => map.next_value_seed(SlotSeed(&mut self.$n, kept)),)+
                    _ => map.next_value::<IgnoredAny>().map(drop),
                }
            }
        }
    };
}

/// No slot: only the envelope's scalars are read (an answer whose records
/// nobody uses).
impl Slots for () {
    fn find(&self, _key: &str) -> Option<usize> {
        None
    }

    fn reset(&mut self) {}

    fn read<'de, A: MapAccess<'de>>(
        &mut self,
        _i: usize,
        map: &mut A,
        _kept: &mut Kept,
    ) -> std::result::Result<(), A::Error> {
        map.next_value::<IgnoredAny>().map(drop)
    }
}

slots_tuple!(0 A);
slots_tuple!(0 A, 1 B);
slots_tuple!(0 A, 1 B, 2 C);

const SCALAR_KEYS: [&str; 11] = [
    "success",
    "status",
    "count",
    "offset",
    "total",
    "unreadNotLoaded",
    "error",
    "errorType",
    "message",
    "reason",
    "details",
];

/// The error fields of an envelope, as [`Error::from_response`] reads them.
const ERROR_KEYS: [&str; 5] = ["error", "errorType", "message", "reason", "details"];

/// The small scalars of an envelope (last key wins). Each is a `Value` of at
/// most [`SCALAR_WEIGHT_MAX`]; a heavier one is absent, which every check
/// reads as today's code reads such a value (not a boolean, not `"error"`,
/// not a number).
#[derive(Default)]
pub(crate) struct Scalars {
    values: [Option<Value>; SCALAR_KEYS.len()],
    /// The body was a JSON object.
    pub(crate) object: bool,
}

impl Scalars {
    pub(crate) fn get(&self, key: &str) -> Option<&Value> {
        let i = SCALAR_KEYS.iter().position(|k| *k == key)?;
        self.values[i].as_ref()
    }

    pub(crate) fn u64(&self, key: &str) -> Option<u64> {
        self.get(key).and_then(Value::as_u64)
    }

    /// `success: false` or `status: "error"`, as in today's 2xx check.
    pub(crate) fn failed(&self) -> bool {
        self.get("success").and_then(Value::as_bool) == Some(false)
            || self.get("status").and_then(Value::as_str) == Some("error")
    }

    /// The error fields as a small JSON body for [`Error::from_response`]
    /// (a streamed answer is not held whole).
    fn error_body(&self) -> Vec<u8> {
        let fields: Map<String, Value> = ERROR_KEYS
            .iter()
            .filter_map(|k| Some(((*k).to_owned(), self.get(k)?.clone())))
            .collect();
        serde_json::to_vec(&fields).unwrap_or_default()
    }

    fn read<'de, A: MapAccess<'de>>(
        &mut self,
        i: usize,
        map: &mut A,
    ) -> std::result::Result<(), A::Error> {
        let mut st = Weigh::new(SCALAR_WEIGHT_MAX);
        let v = map.next_value_seed(Build(&mut st))?;
        self.values[i] = (!st.over).then_some(v);
        Ok(())
    }
}

enum EnvKey {
    Slot(usize),
    Scalar(usize),
    Other,
}

struct EnvKeySeed<'a, S> {
    slots: &'a S,
    scalars: bool,
}

impl<'de, S: Slots> DeserializeSeed<'de> for EnvKeySeed<'_, S> {
    type Value = EnvKey;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<EnvKey, D::Error> {
        d.deserialize_str(self)
    }
}

impl<'de, S: Slots> Visitor<'de> for EnvKeySeed<'_, S> {
    type Value = EnvKey;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an object key")
    }

    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<EnvKey, E> {
        if let Some(i) = self.slots.find(s) {
            return Ok(EnvKey::Slot(i));
        }
        Ok(match SCALAR_KEYS.iter().position(|k| *k == s) {
            Some(j) if self.scalars => EnvKey::Scalar(j),
            _ => EnvKey::Other,
        })
    }
}

/// The keys of one envelope object: slots first, then (with `scalars`) the
/// scalars; every other key is skipped without being built.
fn read_map<'de, A: MapAccess<'de>, S: Slots>(
    mut map: A,
    slots: &mut S,
    mut scalars: Option<&mut Scalars>,
    kept: &mut Kept,
) -> std::result::Result<(), A::Error> {
    loop {
        let seed = EnvKeySeed {
            slots: &*slots,
            scalars: scalars.is_some(),
        };
        let Some(key) = map.next_key_seed(seed)? else {
            return Ok(());
        };
        match (key, scalars.as_deref_mut()) {
            (EnvKey::Slot(i), _) => slots.read(i, &mut map, kept)?,
            (EnvKey::Scalar(j), Some(sc)) => sc.read(j, &mut map)?,
            _ => {
                map.next_value::<IgnoredAny>()?;
            }
        }
    }
}

/// A whole response body: an object read by [`read_map`]; any other JSON
/// value is consumed and leaves `Scalars::object` false.
struct Envelope<'a, S> {
    slots: &'a mut S,
    scalars: &'a mut Scalars,
    kept: &'a mut Kept,
}

impl<'de, S: Slots> DeserializeSeed<'de> for Envelope<'_, S> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
        if self.slots.is_root() {
            return self.slots.read_root(d, self.scalars);
        }
        d.deserialize_any(self)
    }
}

impl<'de, S: Slots> Visitor<'de> for Envelope<'_, S> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a response object")
    }

    accept_other_values!();

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<(), A::Error> {
        skip_seq(seq)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<(), A::Error> {
        self.scalars.object = true;
        read_map(map, self.slots, Some(self.scalars), self.kept)
    }
}

// ===== slots =====

fn cap_of(cap: usize) -> u64 {
    cap as u64
}

/// A list of records under `key`; `found` is `None` when the key is absent.
pub(crate) struct ListSlot<T> {
    key: &'static str,
    cap: u64,
    /// More elements than this are [`Error::BodyTooLarge`].
    most: usize,
    /// The values of an object are elements too.
    values: bool,
    /// The list ends where its bound of kept bytes does, instead of failing
    /// the answer; whether it did.
    cut: Option<bool>,
    pub(crate) found: Option<Counted<T>>,
}

impl<T: Record> ListSlot<T> {
    pub(crate) fn new(key: &'static str, cap: usize) -> Self {
        Self {
            key,
            cap: cap_of(cap),
            most: usize::MAX,
            values: false,
            cut: None,
            found: None,
        }
    }

    /// The list, or as much of it as its bound of kept bytes has room for:
    /// what comes after is counted as refused, and logged.
    pub(crate) fn or_cut(self) -> Self {
        Self {
            cut: Some(false),
            ..self
        }
    }

    /// The list of an object's values too, in the order they are written.
    pub(crate) fn or_values(self) -> Self {
        Self {
            values: true,
            ..self
        }
    }

    /// The list, of at most `most` elements.
    pub(crate) fn most(self, most: usize) -> Self {
        Self { most, ..self }
    }

    /// The list; a missing key is a protocol error.
    pub(crate) fn required(self) -> Result<Counted<T>> {
        self.found.ok_or_else(|| missing(self.key))
    }

    /// The list; a missing key is an empty list.
    pub(crate) fn or_empty(self) -> Counted<T> {
        self.found.unwrap_or_default()
    }
}

impl<T: Record> Slot for ListSlot<T> {
    fn key(&self) -> &'static str {
        self.key
    }

    fn reset(&mut self) {
        self.found = None;
    }

    fn read<'de, D: Deserializer<'de>>(
        &mut self,
        d: D,
        kept: &mut Kept,
    ) -> std::result::Result<(), D::Error> {
        let mut c = Counted::default();
        if let Some(cut) = &mut self.cut {
            *cut = false;
        }
        ListSeed {
            cap: self.cap,
            most: self.most,
            values: self.values,
            cut: self.cut.as_mut(),
            out: &mut c,
            kept,
        }
        .deserialize(d)?;
        self.found = Some(c);
        Ok(())
    }
}

/// One record under `key`; `found` is `None` when the key is absent.
pub(crate) struct OneSlot<T> {
    key: &'static str,
    cap: u64,
    pub(crate) found: Option<Element<T>>,
}

impl<T: Record> OneSlot<T> {
    pub(crate) fn new(key: &'static str, cap: usize) -> Self {
        Self {
            key,
            cap: cap_of(cap),
            found: None,
        }
    }

    /// The model: a missing key is a protocol error, a refused record
    /// [`Error::Refused`], an invalid one today's [`Error::Json`].
    pub(crate) fn into_result(self) -> Result<T> {
        match self.found {
            None => Err(missing(self.key)),
            Some(Element::Kept(t, _)) => Ok(t),
            Some(Element::Refused) => Err(Error::Refused),
            Some(Element::Invalid(e)) => Err(Error::Json(e)),
        }
    }

    /// As [`Self::into_result`], but a missing key is `None` (a field with a
    /// default).
    pub(crate) fn into_option(self) -> Result<Option<T>> {
        match self.found {
            None => Ok(None),
            Some(Element::Kept(t, _)) => Ok(Some(t)),
            Some(Element::Refused) => Err(Error::Refused),
            Some(Element::Invalid(e)) => Err(Error::Json(e)),
        }
    }

    /// The model if the record is kept; `None` otherwise (lenient fields).
    pub(crate) fn kept(self) -> Option<T> {
        match self.found {
            Some(Element::Kept(t, _)) => Some(t),
            _ => None,
        }
    }
}

impl<T: Record> Slot for OneSlot<T> {
    fn key(&self) -> &'static str {
        self.key
    }

    fn reset(&mut self) {
        self.found = None;
    }

    /// One element, bounded by the element cap: not charged to `kept`.
    fn read<'de, D: Deserializer<'de>>(
        &mut self,
        d: D,
        _kept: &mut Kept,
    ) -> std::result::Result<(), D::Error> {
        let mut st = Weigh::new(self.cap);
        let v = Build(&mut st).deserialize(d)?;
        self.found = Some(if st.over {
            log_refused::<T>();
            Element::Refused
        } else {
            T::from_element(v)
        });
        Ok(())
    }
}

/// A `Value` under `key` within a weight of its own ([`Error::BodyTooLarge`]
/// past it, [`Self::into_value`]). Read only from a body parsed whole
/// ([`parse_slice`]), never through [`RestClient::records`]: the streamed
/// path cuts strings past the element cap.
pub(crate) struct ValueSlot {
    key: &'static str,
    cap: u64,
    found: Option<Value>,
    over: bool,
}

impl ValueSlot {
    pub(crate) fn new(key: &'static str, cap: u64) -> Self {
        Self {
            key,
            cap,
            found: None,
            over: false,
        }
    }

    /// The value; a missing key is `null`.
    pub(crate) fn into_value(self) -> Result<Value> {
        if self.over {
            return Err(Error::BodyTooLarge);
        }
        Ok(self.found.unwrap_or(Value::Null))
    }
}

impl Slot for ValueSlot {
    fn key(&self) -> &'static str {
        self.key
    }

    fn reset(&mut self) {
        self.found = None;
        self.over = false;
    }

    fn read<'de, D: Deserializer<'de>>(
        &mut self,
        d: D,
        _kept: &mut Kept,
    ) -> std::result::Result<(), D::Error> {
        let mut st = Weigh::new(self.cap);
        st.whole = true;
        let v = Build(&mut st).deserialize(d)?;
        self.over = st.over;
        self.found = (!st.over).then_some(v);
        Ok(())
    }
}

/// The `error` of a method's frame: its error fields, each within
/// [`SCALAR_WEIGHT_MAX`] (a heavier one is absent), everything else skipped
/// unbuilt. Found, whatever its type, the method failed.
#[derive(Default)]
struct ErrorSlot {
    found: Option<Scalars>,
}

impl ErrorSlot {
    fn into_error(self) -> Option<Error> {
        let fields = self.found?.error_body();
        let e: MethodError = serde_json::from_slice(&fields).unwrap_or_default();
        Some(Error::from_method_error(e))
    }
}

impl Slot for ErrorSlot {
    fn key(&self) -> &'static str {
        "error"
    }

    fn reset(&mut self) {
        self.found = None;
    }

    fn read<'de, D: Deserializer<'de>>(
        &mut self,
        d: D,
        kept: &mut Kept,
    ) -> std::result::Result<(), D::Error> {
        let scalars = self.found.insert(Scalars::default());
        d.deserialize_any(ErrorVisitor(scalars, kept))
    }
}

struct ErrorVisitor<'a>(&'a mut Scalars, &'a mut Kept);

impl<'de> Visitor<'de> for ErrorVisitor<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a method error")
    }

    accept_other_values!();

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<(), A::Error> {
        skip_seq(seq)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<(), A::Error> {
        read_map(map, &mut (), Some(self.0), self.1)
    }
}

/// A string under `key` (`None` for any other value, consumed unbuilt),
/// whole whatever its length. Read only from a body parsed whole
/// ([`parse_slice`]: `method.call`, [`RestClient::in_place`]), never through
/// [`RestClient::records`]: the streamed path cuts strings past the element
/// cap.
pub(crate) struct TextSlot {
    key: &'static str,
    pub(crate) found: Option<String>,
}

impl TextSlot {
    pub(crate) fn new(key: &'static str) -> Self {
        Self { key, found: None }
    }
}

impl Slot for TextSlot {
    fn key(&self) -> &'static str {
        self.key
    }

    fn reset(&mut self) {
        self.found = None;
    }

    fn read<'de, D: Deserializer<'de>>(
        &mut self,
        d: D,
        _kept: &mut Kept,
    ) -> std::result::Result<(), D::Error> {
        d.deserialize_any(TextVisitor(&mut self.found))
    }
}

struct TextVisitor<'a>(&'a mut Option<String>);

impl<'de> Visitor<'de> for TextVisitor<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a string")
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_none<E: de::Error>(self) -> std::result::Result<(), E> {
        Ok(())
    }

    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<(), E> {
        *self.0 = Some(s.to_owned());
        Ok(())
    }

    fn visit_string<E: de::Error>(self, s: String) -> std::result::Result<(), E> {
        *self.0 = Some(s);
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<(), A::Error> {
        skip_seq(seq)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<(), A::Error> {
        skip_map(map)
    }
}

/// What an object-valued key turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Found {
    Missing,
    Object,
    /// Any other JSON value (consumed unbuilt).
    Other,
}

/// An object under `key` whose own keys are more slots (`chat.syncMessages`'
/// `result`); its other keys are skipped.
pub(crate) struct NestedSlot<S> {
    key: &'static str,
    pub(crate) inner: S,
    pub(crate) found: Found,
}

impl<S: Slots> NestedSlot<S> {
    pub(crate) fn new(key: &'static str, inner: S) -> Self {
        Self {
            key,
            inner,
            found: Found::Missing,
        }
    }

    /// The inner slots if the key held an object: a missing key is a
    /// protocol error, another value an invalid type.
    pub(crate) fn into_inner(self) -> Result<S> {
        match self.found {
            Found::Object => Ok(self.inner),
            Found::Missing => Err(missing(self.key)),
            Found::Other => Err(not_an_object()),
        }
    }
}

impl<S: Slots> Slot for NestedSlot<S> {
    fn key(&self) -> &'static str {
        self.key
    }

    fn reset(&mut self) {
        self.inner.reset();
        self.found = Found::Missing;
    }

    fn read<'de, D: Deserializer<'de>>(
        &mut self,
        d: D,
        kept: &mut Kept,
    ) -> std::result::Result<(), D::Error> {
        d.deserialize_any(NestedVisitor(self, kept))
    }
}

struct NestedVisitor<'a, S>(&'a mut NestedSlot<S>, &'a mut Kept);

impl<'de, S: Slots> Visitor<'de> for NestedVisitor<'_, S> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an object")
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> std::result::Result<(), E> {
        self.0.found = Found::Other;
        Ok(())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<(), E> {
        self.0.found = Found::Other;
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<(), E> {
        self.0.found = Found::Other;
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<(), E> {
        self.0.found = Found::Other;
        Ok(())
    }
    fn visit_str<E: de::Error>(self, _: &str) -> std::result::Result<(), E> {
        self.0.found = Found::Other;
        Ok(())
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<(), E> {
        self.0.found = Found::Other;
        Ok(())
    }
    fn visit_none<E: de::Error>(self) -> std::result::Result<(), E> {
        self.0.found = Found::Other;
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<(), A::Error> {
        self.0.found = Found::Other;
        skip_seq(seq)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<(), A::Error> {
        self.0.found = Found::Object;
        read_map(map, &mut self.0.inner, None, self.1)
    }
}

/// The whole body as one element: the top-level value, envelope scalars
/// (`success`, `status`, …) included, built by [`Build`] within `cap` (a
/// user's `status` and a call's `status` are fields of the record). The
/// scalars are also read as an envelope's are, for the `success: false`
/// check, also once the element is past its cap. `found` is the value, or
/// `None` once it passed the cap (refused).
pub(crate) struct RootSlot {
    cap: u64,
    pub(crate) found: Option<Value>,
}

impl RootSlot {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            cap: cap_of(cap),
            found: None,
        }
    }
}

impl Slots for RootSlot {
    fn find(&self, _key: &str) -> Option<usize> {
        None
    }

    fn reset(&mut self) {
        self.found = None;
    }

    fn read<'de, A: MapAccess<'de>>(
        &mut self,
        _i: usize,
        map: &mut A,
        _kept: &mut Kept,
    ) -> std::result::Result<(), A::Error> {
        map.next_value::<IgnoredAny>().map(drop)
    }

    fn is_root(&self) -> bool {
        true
    }

    /// The element, bounded by the element cap: not charged to `kept`.
    fn read_root<'de, D: Deserializer<'de>>(
        &mut self,
        d: D,
        scalars: &mut Scalars,
    ) -> std::result::Result<(), D::Error> {
        let mut st = Weigh::new(self.cap);
        let v = RootSeed {
            st: &mut st,
            scalars,
        }
        .deserialize(d)?;
        self.found = (!st.over).then_some(v);
        Ok(())
    }
}

enum RootKey {
    /// An envelope scalar ([`SCALAR_KEYS`]); the key while the element is
    /// within its cap.
    Scalar(usize, Option<String>),
    Kept(String),
    /// Past the cap: the value is skipped.
    Skip,
}

struct RootKeySeed<'a>(&'a mut Weigh);

impl<'de> DeserializeSeed<'de> for RootKeySeed<'_> {
    type Value = RootKey;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<RootKey, D::Error> {
        d.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for RootKeySeed<'_> {
    type Value = RootKey;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an object key")
    }

    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<RootKey, E> {
        let scalar = SCALAR_KEYS.iter().position(|k| *k == s);
        // A scalar is read even past the cap; any other key only before it.
        let building = self.0.add(raw_key_weight(s.len()));
        Ok(match scalar {
            Some(j) => RootKey::Scalar(j, building.then(|| s.to_owned())),
            None if building => RootKey::Kept(s.to_owned()),
            None => RootKey::Skip,
        })
    }
}

/// The body of a [`RootSlot`]: [`Build`], and the envelope scalars of a
/// top-level object taken as [`Scalars::read`] takes them.
struct RootSeed<'a> {
    st: &'a mut Weigh,
    scalars: &'a mut Scalars,
}

impl<'de> DeserializeSeed<'de> for RootSeed<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for RootSeed<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_bool<E: de::Error>(self, b: bool) -> std::result::Result<Value, E> {
        Build(self.st).visit_bool(b)
    }

    fn visit_i64<E: de::Error>(self, n: i64) -> std::result::Result<Value, E> {
        Build(self.st).visit_i64(n)
    }

    fn visit_u64<E: de::Error>(self, n: u64) -> std::result::Result<Value, E> {
        Build(self.st).visit_u64(n)
    }

    fn visit_f64<E: de::Error>(self, n: f64) -> std::result::Result<Value, E> {
        Build(self.st).visit_f64(n)
    }

    fn visit_str<E: de::Error>(self, s: &str) -> std::result::Result<Value, E> {
        Build(self.st).visit_str(s)
    }

    fn visit_string<E: de::Error>(self, s: String) -> std::result::Result<Value, E> {
        Build(self.st).visit_string(s)
    }

    fn visit_unit<E: de::Error>(self) -> std::result::Result<Value, E> {
        Build(self.st).visit_unit()
    }

    fn visit_none<E: de::Error>(self) -> std::result::Result<Value, E> {
        Build(self.st).visit_none()
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<Value, A::Error> {
        Build(self.st).visit_seq(seq)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        let RootSeed { st, scalars } = self;
        scalars.object = true;
        // `out` is `Some` exactly while the element is within the cap.
        let mut out = st.add(raw_node_weight(0)).then(Map::new);
        while let Some(key) = map.next_key_seed(RootKeySeed(&mut *st))? {
            if st.over {
                out = None;
            }
            match key {
                RootKey::Scalar(j, k) => {
                    // Room for the whole value while building, so that it
                    // is built as any other; past the cap, a scalar's.
                    let room = if st.over {
                        SCALAR_WEIGHT_MAX
                    } else {
                        (st.cap - st.used).max(SCALAR_WEIGHT_MAX)
                    };
                    let mut local = st.nested(room);
                    let v = map.next_value_seed(Build(&mut local))?;
                    let small = !local.over && local.used <= SCALAR_WEIGHT_MAX;
                    scalars.values[j] = small.then(|| v.clone());
                    if local.over {
                        st.over = true;
                    } else {
                        st.add(local.used);
                    }
                    match (out.as_mut(), k) {
                        (Some(o), Some(k)) if !st.over => {
                            o.insert(k, v);
                        }
                        _ => out = None,
                    }
                }
                RootKey::Kept(k) => {
                    let v = value_of(&mut map, &k, st)?;
                    match out.as_mut() {
                        Some(o) if !st.over => {
                            o.insert(k, v);
                        }
                        _ => out = None,
                    }
                }
                RootKey::Skip => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(out.map_or(Value::Null, Value::Object))
    }
}

/// The model of a whole-body record ([`RootSlot`]) of a gated type: a
/// refused one is [`Error::Refused`], an invalid one [`Error::Json`] with
/// the gate's fixed text ([`bound::INVALID_TEXT`]), as its `Deserialize`
/// on the body gave it.
pub(crate) fn root_record<T: Record>(v: Value) -> Result<T> {
    match T::from_element(v) {
        Element::Kept(t, _) => Ok(t),
        Element::Refused => Err(Error::Refused),
        Element::Invalid(_) => Err(Error::Json(de::Error::custom(bound::INVALID_TEXT))),
    }
}

/// The `result` of `loadHistory`: `null`, `false` or a history object.
pub(crate) struct HistoryResult {
    cap: usize,
    pub(crate) found: HistoryFound,
}

pub(crate) enum HistoryFound {
    Null,
    False,
    Object(History),
    /// Any other JSON value.
    Other,
}

impl HistoryResult {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            cap,
            found: HistoryFound::Null,
        }
    }
}

impl Slot for HistoryResult {
    fn key(&self) -> &'static str {
        "result"
    }

    fn reset(&mut self) {
        self.found = HistoryFound::Null;
    }

    fn read<'de, D: Deserializer<'de>>(
        &mut self,
        d: D,
        kept: &mut Kept,
    ) -> std::result::Result<(), D::Error> {
        d.deserialize_any(HistoryVisitor(self, kept))
    }
}

struct HistoryVisitor<'a>(&'a mut HistoryResult, &'a mut Kept);

impl<'de> Visitor<'de> for HistoryVisitor<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a history object")
    }

    fn visit_bool<E: de::Error>(self, b: bool) -> std::result::Result<(), E> {
        self.0.found = if b {
            HistoryFound::Other
        } else {
            HistoryFound::False
        };
        Ok(())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<(), E> {
        self.0.found = HistoryFound::Other;
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<(), E> {
        self.0.found = HistoryFound::Other;
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<(), E> {
        self.0.found = HistoryFound::Other;
        Ok(())
    }
    fn visit_str<E: de::Error>(self, _: &str) -> std::result::Result<(), E> {
        self.0.found = HistoryFound::Other;
        Ok(())
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<(), E> {
        self.0.found = HistoryFound::Null;
        Ok(())
    }
    fn visit_none<E: de::Error>(self) -> std::result::Result<(), E> {
        self.0.found = HistoryFound::Null;
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> std::result::Result<(), A::Error> {
        self.0.found = HistoryFound::Other;
        skip_seq(seq)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<(), A::Error> {
        let mut slots = history_slots(self.0.cap);
        let mut scalars = Scalars::default();
        read_map(map, &mut slots, Some(&mut scalars), self.1)?;
        self.0.found = HistoryFound::Object(history_from(slots, &scalars));
        Ok(())
    }
}

/// The record keys of a history (`rooms.history`, the `loadHistory` result).
pub(crate) type HistorySlots = (ListSlot<Message>, OneSlot<Message>);

pub(crate) fn history_slots(cap: usize) -> HistorySlots {
    (
        ListSlot::new("messages", cap),
        OneSlot::new("firstUnread", cap),
    )
}

/// A history from its slots; `firstUnread` is lenient (refused or invalid:
/// `None`) and not counted, as before.
pub(crate) fn history_from(slots: HistorySlots, scalars: &Scalars) -> History {
    let (messages, first) = slots;
    History::from_counted(
        messages.found.unwrap_or_default(),
        first.kept().map(Box::new),
        scalars.u64("unreadNotLoaded"),
    )
}

/// The record keys of `chat.syncMessages`.
pub(crate) type SyncSlots = (NestedSlot<(ListSlot<Message>, ListSlot<Removed>)>,);

pub(crate) fn sync_slots(cap: usize) -> SyncSlots {
    (NestedSlot::new(
        "result",
        (ListSlot::new("updated", cap), ListSlot::new("deleted", cap)),
    ),)
}

pub(crate) fn sync_from(slots: SyncSlots) -> Result<SyncMessages> {
    let (updated, deleted) = slots.0.into_inner()?;
    Ok(SyncMessages::from_counted(
        updated.found.unwrap_or_default(),
        deleted.found.unwrap_or_default(),
    ))
}

fn missing(key: &str) -> Error {
    Error::Protocol(format!("missing `{key}` in response"))
}

/// The error of a value that had to be an object (today's typed parse gave
/// an invalid type).
pub(crate) fn not_an_object() -> Error {
    Error::Json(de::Error::custom("invalid type, expected an object"))
}

// ===== parsing =====

/// A list fetched by [`RestClient::pages`].
pub(crate) struct Listed<T> {
    pub(crate) items: Vec<T>,
    /// The server has more than these.
    pub(crate) cut: bool,
}

/// The slots of a parsed record response and its envelope's scalars.
pub(crate) struct Parsed<S> {
    pub(crate) slots: S,
    pub(crate) scalars: Scalars,
    /// What the lists were charged ([`Kept`]).
    pub(crate) kept: u64,
    /// Bytes of the body.
    pub(crate) read: usize,
}

/// Why a record parse failed.
#[derive(Debug)]
pub(crate) enum ParseError {
    Json(serde_json::Error),
    /// The answer passed its bound of kept bytes: [`Error::BodyTooLarge`].
    TooLarge,
}

/// The envelope of `de` into `slots`, every list charged to one bound of
/// `kept_cap` bytes.
fn parse_with<'de, S: Slots, R: serde_json::de::Read<'de>>(
    mut de: serde_json::Deserializer<R>,
    mut slots: S,
    kept_cap: usize,
) -> std::result::Result<Parsed<S>, ParseError> {
    let mut scalars = Scalars::default();
    let mut kept = Kept::new(kept_cap);
    let parsed = Envelope {
        slots: &mut slots,
        scalars: &mut scalars,
        kept: &mut kept,
    }
    .deserialize(&mut de)
    .and_then(|()| de.end());
    match parsed {
        Ok(()) => Ok(Parsed {
            slots,
            scalars,
            kept: kept.used,
            read: 0,
        }),
        Err(_) if kept.over => Err(ParseError::TooLarge),
        Err(e) => Err(ParseError::Json(e)),
    }
}

fn parse_slice<S: Slots>(
    body: &[u8],
    slots: S,
    kept_cap: usize,
) -> std::result::Result<Parsed<S>, ParseError> {
    parse_with(serde_json::Deserializer::from_slice(body), slots, kept_cap)
}

fn parse_reader<S: Slots, R: Read>(
    r: R,
    slots: S,
    kept_cap: usize,
) -> std::result::Result<Parsed<S>, ParseError> {
    parse_with(serde_json::Deserializer::from_reader(r), slots, kept_cap)
}

/// A whole body already collected: an empty one reads as `{}` (as before),
/// a failed envelope gives today's error from the body itself.
fn finish_in_place<S: Slots>(
    body: &[u8],
    slots: S,
    status: u16,
    reset: Option<i64>,
    kept_cap: usize,
) -> Result<Parsed<S>> {
    let text: &[u8] = if body.iter().all(u8::is_ascii_whitespace) {
        b"{}"
    } else {
        body
    };
    let mut parsed = parse_slice(text, slots, kept_cap).map_err(|e| match e {
        ParseError::TooLarge => Error::BodyTooLarge,
        ParseError::Json(e) => invalid_json(&e, body.len(), looks_like_html(body)),
    })?;
    if parsed.scalars.failed() {
        return Err(Error::from_response(status, reset, body));
    }
    parsed.read = body.len();
    Ok(parsed)
}

static STREAMED_STARTED: AtomicUsize = AtomicUsize::new(0);
static STREAMED_RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Marks one streamed parse as running while it lives.
struct Running;

impl Running {
    fn enter() -> Self {
        STREAMED_STARTED.fetch_add(1, Ordering::SeqCst);
        STREAMED_RUNNING.fetch_add(1, Ordering::SeqCst);
        Running
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        STREAMED_RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Parses of this process on a blocking thread (streamed bodies and
/// `method.call` bodies past [`PARSE_IN_PLACE_MAX`]): `(started, still
/// running)`. For tests.
#[doc(hidden)]
pub fn streamed_parses() -> (usize, usize) {
    (
        STREAMED_STARTED.load(Ordering::SeqCst),
        STREAMED_RUNNING.load(Ordering::SeqCst),
    )
}

/// Where [`Guard`] stands in the JSON text.
#[derive(Clone, Copy)]
enum Lex {
    /// Outside strings.
    Out,
    /// In a string.
    Str,
    /// After a backslash in a string.
    Esc,
    /// In a `\u` escape: hex digits still to come, the value so far.
    Hex(u8, u32),
}

/// What [`Guard::pass`] makes of one byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pass {
    Keep,
    Drop,
    /// An opening bracket past [`MAX_DEPTH`].
    TooDeep,
}

/// Bounds what serde_json holds while it parses a streamed body. It holds a
/// whole string or key in its scratch buffer before any visitor weighs it:
/// the guard drops the rest of one past `max` decoded bytes, at a character
/// boundary, so the parser sees a valid string of `max + 1` to `max + 4`
/// bytes (text that is not UTF-8 has no boundary: it is cut at any byte past
/// that, and the parser refuses it where it reads it; a skipped string is
/// not checked). `max` is [`guard_max`]: a string past it weighs more than
/// the element cap on its own, and an envelope scalar is kept whole, so the
/// value that holds such a string is refused (or an envelope key matches
/// nothing) exactly as if it were whole. serde_json also keeps one byte per
/// open container of a value it skips: the guard stops the body at a
/// container nested past [`MAX_DEPTH`]. Its state follows the parser's
/// while the JSON is valid. On invalid JSON the parser fails first, except
/// in a dropped tail, which it never sees (an answer the whole-body parse
/// refused may then be read), and except text that is not UTF-8, which
/// serde_json checks only at the closing quote.
struct Guard {
    lex: Lex,
    depth: u32,
    /// Decoded bytes of the current string so far.
    len: usize,
    max: usize,
    dropping: bool,
    /// The last escape was a leading surrogate: the string may not stop
    /// before its trailing half.
    after_high: bool,
}

/// The [`Guard`]'s `max` for an element cap of `cap`: a string of `L` bytes
/// weighs `L + VALUE_COST` ([`raw_node_weight`]), so one of more than
/// `cap − VALUE_COST` bytes puts any element that holds it past the cap,
/// cut or whole; never below [`SCALAR_WEIGHT_MAX`], the cap of an envelope
/// scalar. serde_json's scratch buffer for a string then stays under the
/// cap (it doubles past it otherwise).
fn guard_max(cap: usize) -> usize {
    cap.saturating_sub(bound::VALUE_COST)
        .max(SCALAR_WEIGHT_MAX as usize)
}

impl Guard {
    fn new(max: usize) -> Self {
        Self {
            lex: Lex::Out,
            depth: 0,
            len: 0,
            max,
            dropping: false,
            after_high: false,
        }
    }

    fn pass(&mut self, b: u8) -> Pass {
        match self.lex {
            Lex::Out => {
                match b {
                    b'"' => {
                        self.lex = Lex::Str;
                        self.len = 0;
                        self.dropping = false;
                        self.after_high = false;
                    }
                    b'[' | b'{' if self.depth >= MAX_DEPTH => return Pass::TooDeep,
                    b'[' | b'{' => self.depth += 1,
                    b']' | b'}' => self.depth = self.depth.saturating_sub(1),
                    _ => {}
                }
                Pass::Keep
            }
            Lex::Str if b == b'"' => {
                self.lex = Lex::Out;
                Pass::Keep
            }
            Lex::Str => {
                // A byte that starts a character or an escape, not between
                // the halves of a surrogate pair: the string may stop here.
                // A valid string has one by `max + 4`; past that the text is
                // not UTF-8 (serde_json checks it only at the closing quote
                // and refuses the prefix of a string it reads), so it stops
                // at any byte.
                let boundary = b & 0xC0 != 0x80 && !self.after_high;
                if !self.dropping
                    && self.len > self.max
                    && (boundary || self.len > self.max.saturating_add(4))
                {
                    self.dropping = true;
                }
                if b == b'\\' {
                    self.lex = Lex::Esc;
                } else {
                    self.len = self.len.saturating_add(1);
                    self.after_high = false;
                }
                self.kept()
            }
            Lex::Esc => {
                if b == b'u' {
                    self.lex = Lex::Hex(4, 0);
                } else {
                    self.lex = Lex::Str;
                    self.len = self.len.saturating_add(1);
                    self.after_high = false;
                }
                self.kept()
            }
            Lex::Hex(left, v) => {
                let v = v << 4 | char::from(b).to_digit(16).unwrap_or(0);
                if left > 1 {
                    self.lex = Lex::Hex(left - 1, v);
                } else {
                    self.lex = Lex::Str;
                    self.after_high = (0xD800..=0xDBFF).contains(&v);
                    // The bytes serde_json makes of it; the two halves of a
                    // pair are one 4-byte character.
                    let n = match v {
                        0..=0x7F => 1,
                        0x80..=0x7FF | 0xD800..=0xDFFF => 2,
                        _ => 3,
                    };
                    self.len = self.len.saturating_add(n);
                }
                self.kept()
            }
        }
    }

    fn kept(&self) -> Pass {
        if self.dropping {
            Pass::Drop
        } else {
            Pass::Keep
        }
    }
}

/// The bytes of a streamed body through its [`Guard`]: those collected
/// first, then each chunk the response gives. A closed channel is the end
/// of the body: the response ended, failed, or the caller went away.
struct ChunkReader {
    cur: Bytes,
    rx: mpsc::Receiver<Bytes>,
    /// Body bytes taken, dropped ones included.
    read: usize,
    guard: Guard,
}

impl Read for ChunkReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut n = 0;
        while n < buf.len() {
            if self.cur.is_empty() {
                // 0 only at the end of the body: a chunk dropped whole is
                // not the end.
                if n > 0 {
                    break;
                }
                match self.rx.blocking_recv() {
                    Some(chunk) => self.cur = chunk,
                    None => break,
                }
                continue;
            }
            let mut used = 0;
            let mut deep = false;
            for &b in self.cur.iter() {
                if n == buf.len() {
                    break;
                }
                match self.guard.pass(b) {
                    Pass::Keep => {
                        buf[n] = b;
                        n += 1;
                    }
                    Pass::Drop => {}
                    Pass::TooDeep => {
                        deep = true;
                        break;
                    }
                }
                used += 1;
            }
            self.cur.advance(used);
            self.read += used;
            if deep {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(n)
    }
}

/// Feeds the response's chunks to the parse until the body ends, the parse
/// takes no more (it ended), reading fails or more than `left` bytes came.
/// Returning drops the response and the channel.
async fn pump(
    mut resp: reqwest::Response,
    tx: mpsc::Sender<Bytes>,
    mut left: usize,
) -> std::result::Result<(), ReadError> {
    while let Some(chunk) = resp.chunk().await.map_err(ReadError::Http)? {
        left = left.checked_sub(chunk.len()).ok_or(ReadError::TooLarge)?;
        if tx.send(chunk).await.is_err() {
            break;
        }
    }
    Ok(())
}

/// A body past [`PARSE_IN_PLACE_MAX`]: parsed on a blocking thread from
/// `head` and the rest of `resp`. Dropping this future drops the response
/// and the channel, so the parse ends at its next read; when the parse ends
/// first, the response is dropped on return. `deadline` is the call's own
/// time limit, which also bounds a parse slower than the network. The
/// [`Guard`] cuts no string that `caps.element` would keep ([`guard_max`]).
async fn streamed<S: Slots>(
    resp: reqwest::Response,
    head: Vec<u8>,
    slots: S,
    status: u16,
    reset: Option<i64>,
    caps: ListCaps,
    deadline: tokio::time::Instant,
) -> Result<Parsed<S>> {
    let html = looks_like_html(&head);
    let left = caps.body.saturating_sub(head.len());
    let (tx, rx) = mpsc::channel(STREAM_CHUNKS);
    let mut reader = ChunkReader {
        cur: Bytes::from(head),
        rx,
        read: 0,
        guard: Guard::new(guard_max(caps.element)),
    };
    let mut parse = tokio::task::spawn_blocking(move || {
        let _running = Running::enter();
        let buffered = io::BufReader::with_capacity(STREAM_BUFFER, &mut reader);
        let parsed = parse_reader(buffered, slots, caps.kept);
        (parsed, reader.read)
    });
    let pump = pump(resp, tx, left);
    tokio::pin!(pump);
    let mut pumping = true;
    let mut body_error = None;
    let joined = tokio::time::timeout_at(deadline, async {
        loop {
            tokio::select! {
                r = &mut parse => return r,
                r = &mut pump, if pumping => {
                    pumping = false;
                    body_error = r.err();
                }
            }
        }
    })
    .await;
    let (parsed, read) = match joined {
        Err(_) => return Err(Error::Timeout("response body")),
        Ok(Err(e)) => match e.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            Err(_) => return Err(Error::Protocol("response parse cancelled".into())),
        },
        Ok(Ok(r)) => r,
    };
    if let Some(e) = body_error {
        return Err(e.into());
    }
    let mut parsed = parsed.map_err(|e| match e {
        ParseError::TooLarge => Error::BodyTooLarge,
        ParseError::Json(e) if e.is_io() => {
            // Only the guard fails a read.
            Error::Protocol(format!(
                "invalid JSON: nested deeper than {MAX_DEPTH} levels; {read} bytes{}",
                if html { ", an HTML page?" } else { "" }
            ))
        }
        ParseError::Json(e) => invalid_json(&e, read, html),
    })?;
    if parsed.scalars.failed() {
        return Err(Error::from_response(
            status,
            reset,
            &parsed.scalars.error_body(),
        ));
    }
    parsed.read = read;
    Ok(parsed)
}

/// The frame's parse of a `method.call` body into its `error` and
/// `result`, and the frame's length in bytes.
type MethodParsed<R> = (
    std::result::Result<Parsed<(ErrorSlot, R)>, ParseError>,
    usize,
);

/// The DDP frame of a `method.call` body (a JSON string under `message`)
/// and the frame's own parse; `None` without a frame. The frame's text is
/// released on return.
fn parse_method<R: Slot>(body: &[u8], result: R, kept_cap: usize) -> Option<MethodParsed<R>> {
    let text = parse_slice(body, (TextSlot::new("message"),), kept_cap)
        .ok()
        .and_then(|p| p.slots.0.found)?;
    let parsed = parse_slice(text.as_bytes(), (ErrorSlot::default(), result), kept_cap);
    Some((parsed, text.len()))
}

impl RestClient {
    /// The weight cap of one element ([`super::RestConfig::element_weight_cap`]).
    pub(crate) fn element_cap(&self) -> usize {
        self.config().element_weight_cap
    }

    /// The weight of one answer read as a `Value`: [`VALUE_WEIGHT_MAX`], on
    /// the phones their element cap.
    pub(crate) fn value_cap(&self) -> u64 {
        cap_of(self.element_cap().min(VALUE_WEIGHT_MAX))
    }

    /// What a whole list ([`Self::pages`], every public setting) may keep.
    pub(crate) fn list_cap(&self) -> usize {
        self.element_cap()
            .min(VALUE_WEIGHT_MAX)
            .min(self.config().answer_kept_cap)
    }

    /// The longest body held whole while it is parsed: a string in it is held
    /// up to three times (body, scratch buffer, value), so on the phones a
    /// quarter of their element cap.
    pub(crate) fn whole_body_max(&self) -> usize {
        JSON_BODY_MAX.min((self.element_cap() / 4).max(PARSE_IN_PLACE_MAX))
    }

    /// The caps of a list fetched whole (or of all its pages together) whose
    /// elements weigh at most [`Self::listed_cap`].
    pub(crate) fn list_caps(&self) -> ListCaps {
        ListCaps {
            body: JSON_BODY_MAX,
            kept: self.list_cap(),
            element: self.listed_cap(),
        }
    }

    /// The weight of one element of a list of small ones.
    pub(crate) fn listed_cap(&self) -> usize {
        self.element_cap().min(LISTED_WEIGHT_MAX)
    }

    /// One page of the list under `key` with what it leaves of `caps`; one of
    /// more than `count` elements, or past `caps`, is
    /// [`Error::BodyTooLarge`].
    pub(crate) async fn page<T: Record>(
        &self,
        path: &str,
        key: &'static str,
        offset: usize,
        count: usize,
        caps: ListCaps,
    ) -> Result<(Paginated<T>, ListCaps)> {
        let q = Query::new().push("offset", offset).push("count", count);
        let slots = (ListSlot::<T>::new(key, caps.element).most(count),);
        let p = self
            .records_within(self.get_request(path, &q), slots, caps)
            .await?;
        let left = ListCaps {
            body: caps.body.saturating_sub(p.read),
            kept: caps
                .kept
                .saturating_sub(usize::try_from(p.kept).unwrap_or(usize::MAX)),
            ..caps
        };
        let num = |k: &str| p.scalars.u64(k).unwrap_or(0);
        let (count, offset, total) = (num("count"), num("offset"), num("total"));
        let list = p.slots.0.required()?;
        Ok((Paginated::from_counted(list, count, offset, total), left))
    }

    /// The list under `key` of a paginated endpoint, [`PAGE`] elements asked
    /// for at a time (a server may give fewer): to [`LISTED_MAX`] elements,
    /// [`Self::list_caps`] for all pages together. Past that, or at a page
    /// longer than asked for, the list is what came before (logged,
    /// [`Listed::cut`]); nothing before it is the error. The time limit is for
    /// the whole list, and passing it an error: a slow answer may come the
    /// next time, a list cut there would pass for a whole one.
    pub(crate) async fn pages<T: Record>(
        &self,
        path: &str,
        key: &'static str,
    ) -> Result<Listed<T>> {
        let limit = self.config().api_timeout.min(FAR_FUTURE) * PAGES_TIMEOUTS;
        tokio::time::timeout(limit, self.pages_untimed(path, key))
            .await
            .unwrap_or(Err(Error::Timeout("a list of the server")))
    }

    async fn pages_untimed<T: Record>(&self, path: &str, key: &'static str) -> Result<Listed<T>> {
        let mut items = Vec::new();
        let mut offset = 0;
        let mut caps = self.list_caps();
        while offset < LISTED_MAX {
            let (page, left) = match self.page::<T>(path, key, offset, PAGE, caps).await {
                Ok(p) => p,
                Err(Error::BodyTooLarge) if offset > 0 => break,
                Err(e) => return Err(e),
            };
            caps = left;
            offset += page.raw_len;
            items.extend(page.items);
            if page.raw_len == 0 || offset as u64 >= page.total {
                return Ok(Listed { items, cut: false });
            }
        }
        tracing::warn!(key, kept = items.len(), "a list past its bounds: cut");
        Ok(Listed { items, cut: true })
    }

    /// Sends `rb` of which only the success counts: what else the answer
    /// holds is skipped unbuilt.
    pub(crate) async fn success(&self, rb: RequestBuilder) -> Result<()> {
        let caps = ListCaps {
            body: JSON_BODY_MAX,
            kept: 0,
            element: 0,
        };
        self.records_within(rb, (), caps).await.map(drop)
    }

    /// Sends `rb` and reads its record response into `slots`. Errors as
    /// [`RestClient::send`]: a redirect, a non-2xx answer, a body that is not
    /// JSON, `success: false` or `status: "error"`; and
    /// [`Error::BodyTooLarge`] when the lists of the answer keep more than
    /// [`super::RestConfig::answer_kept_cap`] bytes.
    pub(crate) async fn records<S: Slots>(
        &self,
        rb: RequestBuilder,
        slots: S,
    ) -> Result<Parsed<S>> {
        let caps = ListCaps {
            body: usize::MAX,
            kept: self.config().answer_kept_cap,
            element: self.element_cap(),
        };
        self.records_within(rb, slots, caps).await
    }

    /// [`Self::records`] within `caps`: [`Error::BodyTooLarge`] also past
    /// `caps.body`.
    pub(crate) async fn records_within<S: Slots>(
        &self,
        rb: RequestBuilder,
        slots: S,
        caps: ListCaps,
    ) -> Result<Parsed<S>> {
        let deadline = tokio::time::Instant::now() + self.config().api_timeout.min(FAR_FUTURE);
        let (mut resp, status, reset) = self.respond(rb).await?;
        let mut head = Vec::new();
        while head.len() <= PARSE_IN_PLACE_MAX {
            match resp.chunk().await? {
                Some(chunk) => head.extend_from_slice(&chunk),
                None => return finish_in_place(&head, slots, status, reset, caps.kept),
            }
            if head.len() > caps.body {
                return Err(Error::BodyTooLarge);
            }
        }
        streamed(resp, head, slots, status, reset, caps, deadline).await
    }

    /// Sends `rb` and reads its body, of at most [`PARSE_IN_PLACE_MAX`]
    /// bytes ([`Error::BodyTooLarge`] past it), into `slots` from the
    /// collected bytes: never streamed, so no string is cut (for
    /// [`TextSlot`]s). Errors otherwise as [`Self::records`].
    pub(crate) async fn in_place<S: Slots>(
        &self,
        rb: RequestBuilder,
        slots: S,
    ) -> Result<Parsed<S>> {
        let kept_cap = self.config().answer_kept_cap;
        let (resp, status, reset) = self.respond(rb).await?;
        let body = read_capped(resp, PARSE_IN_PLACE_MAX).await?;
        finish_in_place(&body, slots, status, reset, kept_cap)
    }

    /// The whole body as one element ([`RootSlot`]): [`Error::Refused`]
    /// past the element cap. Errors otherwise as [`Self::records`].
    pub(crate) async fn root(&self, rb: RequestBuilder) -> Result<Value> {
        let p = self.records(rb, RootSlot::new(self.element_cap())).await?;
        p.slots.found.ok_or_else(|| {
            tracing::warn!("refusing a whole-body record past the weight cap");
            Error::Refused
        })
    }

    /// A paginated list of records under `key` (`count`, `offset` and
    /// `total` beside it; a missing key is a protocol error).
    pub(crate) async fn list<T: Record>(
        &self,
        rb: RequestBuilder,
        key: &'static str,
    ) -> Result<Paginated<T>> {
        let p = self
            .records(rb, (ListSlot::<T>::new(key, self.element_cap()),))
            .await?;
        let c = p.slots.0.found.ok_or_else(|| missing(key))?;
        let num = |k: &str| p.scalars.u64(k).unwrap_or(0);
        Ok(Paginated::from_counted(
            c,
            num("count"),
            num("offset"),
            num("total"),
        ))
    }

    /// One record under `key`: [`Error::Refused`] when the client's bounds
    /// keep it out.
    pub(crate) async fn one<T: Record>(&self, rb: RequestBuilder, key: &'static str) -> Result<T> {
        let p = self
            .records(rb, (OneSlot::<T>::new(key, self.element_cap()),))
            .await?;
        let (slot,) = p.slots;
        slot.into_result()
    }

    /// `GET /api/v1/{path}{query}` read by [`Self::list`].
    pub(crate) async fn get_list<T: Record>(
        &self,
        path: &str,
        query: &Query,
        key: &'static str,
    ) -> Result<Paginated<T>> {
        let url = self.server().api(&query.apply(path));
        self.list(self.request(Method::GET, &url, None), key).await
    }

    /// `GET /api/v1/{path}{query}` read by [`Self::one`].
    pub(crate) async fn get_one<T: Record>(
        &self,
        path: &str,
        query: &Query,
        key: &'static str,
    ) -> Result<T> {
        let url = self.server().api(&query.apply(path));
        self.one(self.request(Method::GET, &url, None), key).await
    }

    /// `POST /api/v1/{path}` with a JSON body, read by [`Self::one`].
    pub(crate) async fn post_one<T: Record, B: Serialize + ?Sized>(
        &self,
        path: &str,
        body: &B,
        key: &'static str,
    ) -> Result<T> {
        let url = self.server().api(path);
        self.one(self.request(Method::POST, &url, None).json(body), key)
            .await
    }

    /// `GET /api/v1/{path}{query}`, to be read by [`Self::records`].
    pub(crate) fn get_request(&self, path: &str, query: &Query) -> RequestBuilder {
        let url = self.server().api(&query.apply(path));
        self.request(Method::GET, &url, None)
    }

    /// `POST /api/v1/{path}` with a JSON body, to be read by [`Self::records`].
    pub(crate) fn post_request<B: Serialize + ?Sized>(
        &self,
        path: &str,
        body: &B,
    ) -> RequestBuilder {
        let url = self.server().api(path);
        self.request(Method::POST, &url, None).json(body)
    }

    /// The records of the list under `key`, without pagination; a missing key
    /// (or a body that is not an object) is an empty list, as
    /// `lenient::vec_from_value` read it.
    pub(crate) async fn items<T: Record>(
        &self,
        rb: RequestBuilder,
        key: &'static str,
    ) -> Result<Vec<T>> {
        let p = self
            .records(rb, (ListSlot::<T>::new(key, self.element_cap()),))
            .await?;
        let (list,) = p.slots;
        Ok(list.or_empty().items)
    }

    /// An `{update: [...], remove: [...]}` delta (`rooms.get`,
    /// `subscriptions.get`); a missing key is an empty list, a body that is
    /// not an object an invalid type, as the typed parse had it.
    pub(crate) async fn updated_since<T: Record>(
        &self,
        rb: RequestBuilder,
    ) -> Result<UpdatedSince<T>> {
        let cap = self.element_cap();
        let p = self
            .records(
                rb,
                (
                    ListSlot::<T>::new("update", cap),
                    ListSlot::<Removed>::new("remove", cap),
                ),
            )
            .await?;
        if !p.scalars.object {
            return Err(not_an_object());
        }
        let (update, remove) = p.slots;
        Ok(UpdatedSince::from_counted(
            update.or_empty(),
            remove.or_empty(),
        ))
    }

    /// A Meteor method over REST (`method.call`/`method.callAnon`), its body
    /// read to `body_max` ([`METHOD_BODY_MAX`] for one that may hold messages)
    /// and its DDP frame (a JSON string inside the body) parsed once, its
    /// `result` into `result`; a body past [`PARSE_IN_PLACE_MAX`] is parsed on a blocking thread. Errors as before:
    /// a frame's `error` is a method error; a body without a frame is the
    /// error its status and body make; lists of `result` that keep more than
    /// `kept_cap` bytes are [`Error::BodyTooLarge`].
    pub(crate) async fn method_call_into<R: Slot>(
        &self,
        name: &str,
        params: Value,
        anonymous: bool,
        body_max: usize,
        kept_cap: usize,
        result: R,
    ) -> Result<R> {
        // The body and its frame are held side by side: on the phones no
        // more of each than one element may weigh.
        let body_max = body_max.min(self.element_cap().max(PARSE_IN_PLACE_MAX));
        let frame = serde_json::json!({
            "msg": "method",
            "id": crate::ids::random_id_len(8),
            "method": name,
            "params": params,
        });
        let endpoint = if anonymous {
            "method.callAnon"
        } else {
            "method.call"
        };
        // The server takes the method from the frame. A `/` goes as `:`, as
        // the web client sends it: proxies refuse or decode a `%2F`.
        let url = self.server().api(&format!(
            "{endpoint}/{}",
            crate::server_url::encode_segment(&name.replace('/', ":"))
        ));
        let body = serde_json::json!({ "message": frame.to_string() });
        let resp = self
            .request(Method::POST, &url, None)
            .json(&body)
            .send()
            .await?;
        if resp.status().is_redirection() {
            return Err(redirect_error(&resp));
        }
        let status = resp.status().as_u16();
        let ok_status = resp.status().is_success();
        let bytes = if ok_status {
            read_capped(resp, body_max).await?
        } else {
            error_body(resp).await?
        };
        // The DDP frame is stringified into `message`; a body without it is
        // an HTTP error. A 2xx frame that is not a JSON object is an invalid
        // answer whose error quotes nothing of it.
        let (parsed, bytes) = if bytes.len() > PARSE_IN_PLACE_MAX {
            off_worker(move || (parse_method(&bytes, result, kept_cap), bytes)).await?
        } else {
            (parse_method(&bytes, result, kept_cap), bytes)
        };
        let Some((parsed, text_len)) = parsed else {
            return Err(Error::from_response(
                if ok_status { 500 } else { status },
                None,
                &bytes,
            ));
        };
        let (error, result) = match parsed {
            Ok(p) if p.scalars.object => p.slots,
            Ok(_) if ok_status => return Err(not_an_object()),
            Err(ParseError::TooLarge) => return Err(Error::BodyTooLarge),
            Err(ParseError::Json(e)) if ok_status => {
                return Err(invalid_json(&e, text_len, false));
            }
            _ => return Err(Error::from_response(status, None, &bytes)),
        };
        if let Some(e) = error.into_error() {
            return Err(e);
        }
        if !ok_status {
            return Err(Error::from_response(status, None, &bytes));
        }
        Ok(result)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;

    fn build(v: &Value, cap: u64) -> (Value, Weigh) {
        let text = serde_json::to_vec(v).unwrap();
        let mut st = Weigh::new(cap);
        let mut de = serde_json::Deserializer::from_slice(&text);
        let out = Build(&mut st).deserialize(&mut de).unwrap();
        (out, st)
    }

    /// A method's error keeps its fields within the bound of a scalar: what
    /// is heavier is skipped, never built, and the code stays.
    #[test]
    fn a_methods_error_is_bounded_while_read() {
        let error = serde_json::json!({"details": vec![serde_json::json!({"": 0}); 5_000],
            "reason": "r".repeat(1 << 20), "error": "error-x", "extra": [1, 2]});
        let frame = serde_json::json!({"msg": "result", "error": error}).to_string();
        let slots = (ErrorSlot::default(), ValueSlot::new("result", 1 << 20));
        let (slot, _) = parse_slice(frame.as_bytes(), slots, 0).ok().unwrap().slots;
        let kept = slot.found.as_ref().unwrap().error_body();
        assert_eq!(kept, br#"{"error":"error-x"}"#);
        assert!(matches!(slot.into_error(), Some(Error::Method(_))));
    }

    /// The weight counted while reading is that of the built value, with the
    /// node of every map.
    #[test]
    fn counted_weight_is_the_bound_weight() {
        let v = json!({
            "_id": "a", "n": [1, -2, 3.5, null, true, "xyz"],
            "o": {"k": {"deep": ["s", {"x": ""}]}}, "e": {}, "a": []
        });
        let (out, st) = build(&v, u64::MAX);
        assert_eq!(out, v);
        assert!(!st.over);
        assert_eq!(st.used, crate::bound::read_weight(&v));
        assert_eq!(
            st.used,
            crate::bound::value_weight(&v) + 4 * bound::MAP_NODE_COST,
            "four objects with an entry, an empty one"
        );
    }

    #[test]
    fn past_the_cap_nothing_is_kept() {
        let v = json!({"a": "x".repeat(1000), "b": [1, 2, 3]});
        let w = crate::bound::read_weight(&v);
        let (out, st) = build(&v, w);
        assert!(!st.over);
        assert_eq!(out, v);
        let (out, st) = build(&v, w - 1);
        assert!(st.over);
        assert_eq!(out, Value::Null);
    }

    /// What a parse reads of `input` through a [`ChunkReader`] guarded at
    /// `max`, the body arriving in chunks of `step` bytes; read one byte per
    /// call (as serde_json does) and in large reads, which must agree.
    fn guarded(input: &[u8], max: usize, step: usize) -> io::Result<Vec<u8>> {
        let reader = || {
            let (tx, rx) = mpsc::channel(input.len() / step + 2);
            for c in input.chunks(step) {
                tx.try_send(Bytes::copy_from_slice(c)).unwrap();
            }
            ChunkReader {
                cur: Bytes::new(),
                rx,
                read: 0,
                guard: Guard::new(max),
            }
        };
        let mut one = reader();
        let mut bytewise = Vec::new();
        let mut byte = [0u8; 1];
        let bytewise = loop {
            match one.read(&mut byte) {
                Ok(0) => break Ok(bytewise),
                Ok(_) => bytewise.push(byte[0]),
                Err(e) => break Err(e),
            }
        };
        let mut r = reader();
        let mut whole = Vec::new();
        let read = r.read_to_end(&mut whole).map(|_| whole);
        assert_eq!(
            bytewise.as_ref().ok(),
            read.as_ref().ok(),
            "max {max} step {step}"
        );
        if read.is_ok() {
            assert_eq!(r.read, input.len());
        }
        read
    }

    /// Past `max` decoded bytes the guard drops the rest of a string or a
    /// key, at a character boundary, never inside an escape or between the
    /// halves of a surrogate pair, and an escaped quote does not end the
    /// drop: the parser sees valid JSON, the string a prefix of the whole of
    /// `max + 1` to `max + 4` bytes, the rest of the document intact, in any
    /// chunking. A string of at most `max` bytes is untouched.
    #[test]
    fn the_guard_cuts_a_long_string_to_a_valid_prefix() {
        // Escapes are built here: `esc("00e9")` is the six-byte escape of é.
        let esc = |hex: &str| format!("{}u{hex}", '\\');
        let pieces = [
            "a".to_owned(),
            "é".to_owned(),
            "€".to_owned(),
            "😀".to_owned(),
            esc("00e9"),
            esc("20ac"),
            esc("d83d") + &esc("de00"),
            r"\n".to_owned(),
            r#"\""#.to_owned(),
            r"\\".to_owned(),
            r"\/".to_owned(),
        ];
        let raw: String = (0..60)
            .map(|i| pieces[i * 7 % pieces.len()].as_str())
            .collect();
        let whole: String = serde_json::from_str(&format!("\"{raw}\"")).unwrap();
        for max in 0..whole.len() + 2 {
            for as_key in [false, true] {
                let doc = if as_key {
                    format!(r#"{{"{raw}":1,"b":[1,{{"c":"d"}}]}}"#)
                } else {
                    format!(r#"{{"a":"{raw}","b":[1,{{"c":"d"}}]}}"#)
                };
                let out = guarded(doc.as_bytes(), max, 1).unwrap();
                for step in [2, 3, 5, 7, doc.len()] {
                    assert_eq!(guarded(doc.as_bytes(), max, step).unwrap(), out);
                }
                let v: Value = serde_json::from_slice(&out).unwrap();
                assert_eq!(v["b"], json!([1, {"c": "d"}]));
                let s = if as_key {
                    let mut keys = v.as_object().unwrap().keys().map(String::as_str);
                    keys.find(|k| *k != "b").unwrap()
                } else {
                    v["a"].as_str().unwrap()
                };
                assert!(whole.starts_with(s), "max {max}");
                if whole.len() > max {
                    assert!(
                        s.len() > max && s.len() <= max + 4,
                        "max {max}: {}",
                        s.len()
                    );
                } else {
                    assert_eq!(s, whole);
                }
            }
        }
    }

    /// The guard stops a body at its 128th open container, as the `Value`
    /// parse did, brackets in strings not counted.
    #[test]
    fn the_guard_stops_a_body_nested_past_the_limit() {
        for (depth, ok) in [(127, true), (128, false)] {
            let doc = format!(
                r#"{{"s":"{}","y":{}{}}}"#,
                "[{".repeat(200),
                "[".repeat(depth - 1),
                "]".repeat(depth - 1)
            );
            assert_eq!(serde_json::from_str::<Value>(&doc).is_ok(), ok);
            match guarded(doc.as_bytes(), 1 << 20, 4096) {
                Ok(out) => {
                    assert!(ok, "{depth}");
                    assert_eq!(out, doc.as_bytes());
                }
                Err(e) => {
                    assert!(!ok, "{depth}");
                    assert_eq!(e.kind(), io::ErrorKind::InvalidData);
                }
            }
        }
    }

    /// A string that is not UTF-8 (continuation bytes only) has no
    /// character boundary: it is cut a few bytes past `max` all the same,
    /// and the parser refuses what it sees, as it refused the whole.
    #[test]
    fn the_guard_cuts_a_string_that_is_not_utf8() {
        let mut doc = br#"{"a":""#.to_vec();
        doc.extend(std::iter::repeat_n(0x80u8, 4096));
        doc.extend_from_slice(br#"","b":1}"#);
        assert!(serde_json::from_slice::<Value>(&doc).is_err());
        for max in [0, 1, 16, 100] {
            let out = guarded(&doc, max, 7).unwrap();
            assert!(
                out.len() <= doc.len() - 4096 + max + 5,
                "{max}: {}",
                out.len()
            );
            assert!(serde_json::from_slice::<Value>(&out).is_err(), "{max}");
        }
        // A 4-byte character that ends at `max + 4`, then a stray
        // continuation byte: the cut must not leave a valid string.
        for max in [0, 1, 16, 100] {
            let mut doc = br#"{"a":""#.to_vec();
            doc.extend(std::iter::repeat_n(b'a', max));
            doc.extend_from_slice("😀".as_bytes());
            doc.extend(std::iter::repeat_n(0x80u8, 8));
            doc.extend_from_slice(br#"","b":1}"#);
            let out = guarded(&doc, max, 7).unwrap();
            assert!(serde_json::from_slice::<Value>(&out).is_err(), "{max}");
        }
    }

    /// A raw element, kept as it was read.
    impl Record for Value {
        fn from_element(v: Value) -> Element<Self> {
            Element::Kept(v, None)
        }
    }

    /// The guard cuts a string past `cap − VALUE_COST`: every element is
    /// kept or refused as with the guard at `cap` and with no guard at all,
    /// a bare string and one inside an object, at every length around both
    /// lines (the guard's line at `cap − VALUE_COST`, the object's element
    /// line at `cap − 2 · VALUE_COST − 1`).
    #[test]
    fn guard_cut_changes_no_element_outcome() {
        let cap = 72 << 10;
        assert!(cap - bound::VALUE_COST > SCALAR_WEIGHT_MAX as usize);
        assert_eq!(guard_max(cap), cap - bound::VALUE_COST);
        let outcome = |doc: &[u8], max: usize| {
            let (_, rx) = mpsc::channel(1);
            let reader = ChunkReader {
                cur: Bytes::copy_from_slice(doc),
                rx,
                read: 0,
                guard: Guard::new(max),
            };
            let p = parse_reader(
                io::BufReader::new(reader),
                (ListSlot::<Value>::new("items", cap),),
                usize::MAX,
            )
            .unwrap();
            let c = p.slots.0.found.unwrap();
            (c.items, c.refused)
        };
        let line = 2 * bound::VALUE_COST + 1;
        let lengths = (cap - line - 4..=cap - line + 4).chain(cap - 260..=cap + 2);
        let (mut kept, mut refused) = (0, 0);
        for len in lengths {
            let s = "x".repeat(len);
            for doc in [
                format!(r#"{{"items":["{s}"]}}"#),
                format!(r#"{{"items":[{{"a":"{s}"}}]}}"#),
            ] {
                let doc = doc.as_bytes();
                let whole = outcome(doc, usize::MAX);
                assert_eq!(outcome(doc, cap), whole, "{len}");
                assert_eq!(outcome(doc, guard_max(cap)), whole, "{len}");
                kept += whole.0.len();
                refused += whole.1;
            }
        }
        // Both outcomes occur on each side of the lines.
        assert!(kept > 0 && refused > 0, "{kept} {refused}");
    }

    fn element(v: &str, cap: u64) -> (Value, bool, Times) {
        let mut st = Weigh::new(cap);
        let mut times = Times::default();
        let mut de = serde_json::Deserializer::from_str(v);
        let out = ElementSeed {
            st: &mut st,
            times: &mut times,
        }
        .deserialize(&mut de)
        .unwrap();
        (out, st.over, times)
    }

    #[test]
    fn raw_times_are_taken_wherever_they_stand() {
        let big = "y".repeat(10_000);
        let text = format!(
            r#"{{"_id":"a","big":"{big}","ts":{{"$date":1000}},"_updatedAt":"2026-01-01T00:00:00.000Z"}}"#
        );
        let (v, over, t) = element(&text, 1 << 20);
        assert!(!over);
        assert_eq!(v["ts"], json!({"$date": 1000}));
        assert_eq!(t.ts.unwrap().timestamp_millis(), 1000);
        assert!(t.updated.is_some());
        // Past the cap the element is not kept, its times still are.
        let (v, over, t) = element(&text, 2_000);
        assert!(over);
        assert_eq!(v, Value::Null);
        assert_eq!(t.ts.unwrap().timestamp_millis(), 1000);
        assert_eq!(
            t.updated.unwrap().to_iso(),
            RcDate::parse_iso("2026-01-01T00:00:00.000Z")
                .unwrap()
                .to_iso()
        );
        // Over 255 bytes, or not a date: no raw time.
        let long = format!("2026-01-01T00:00:00.000Z{}", " ".repeat(240));
        let text = format!(r#"{{"ts":"{long}","_updatedAt":{{"$date":1,"pad":"{big}"}}}}"#);
        let (_, _, t) = element(&text, 1 << 20);
        assert!(t.ts.is_none() && t.updated.is_none());
        // The last key wins.
        let (_, _, t) = element(r#"{"ts":{"$date":5},"ts":{"$date":7}}"#, 1 << 20);
        assert_eq!(t.ts.unwrap().timestamp_millis(), 7);
    }

    /// A `lastMessage` is weighed apart, at any depth, by [`Build`], by an
    /// element of a list and by [`value_within`]: past what is left of the
    /// cap it is `null` (charged as one) and every later key is read; one
    /// that fits is kept and charged; the record's own content past the cap
    /// still refuses it; with the key twice the last one wins.
    #[test]
    fn a_last_message_is_weighed_apart() {
        let heavy = json!({"_id": "m", "msg": "x".repeat(5_000)});
        let light = json!({"_id": "m", "msg": "hi"});
        let room = |lm: &Value| json!({"_id": "r", "t": "c", "lastMessage": lm, "name": "after"});
        let cap = 4_800;
        let none = room(&Value::Null);
        let w_none = bound::read_weight(&none);
        let text = room(&heavy).to_string();
        let (out, st) = build(&room(&heavy), cap);
        assert_eq!((out, st.over, st.used), (none.clone(), false, w_none));
        let (out, over, _) = element(&text, cap);
        assert_eq!((out, over), (none.clone(), false));
        assert_eq!(
            value_within(&text, cap).unwrap(),
            (Some(none.clone()), w_none)
        );
        // Nested as in a DDP frame of `rooms-changed`.
        let frame = |lm: &Value| json!({"msg": "changed", "fields": {"args": ["updated", room(lm)]}, "z": 1});
        let (out, w) = value_within(&frame(&heavy).to_string(), cap).unwrap();
        assert_eq!(out, Some(frame(&Value::Null)));
        assert_eq!(w, bound::read_weight(&frame(&Value::Null)));

        // A last message that fits: kept and charged.
        let lit = room(&light);
        let w_lit = bound::read_weight(&lit);
        let (out, st) = build(&lit, cap);
        assert_eq!((out, st.over, st.used), (lit.clone(), false, w_lit));
        assert_eq!(
            element(&lit.to_string(), cap).0,
            lit.clone(),
            "an element of a list"
        );
        // One byte short (cap 2,594, reserve 81): the last message still fits
        // what is left minus the reserve and is kept, and the keys after it
        // (`name` and `t`, 523: heavier than the reserve at this cap) pass
        // the cap by one: the room's own part passes the reserve after a
        // kept part, so it is refused.
        let (out, st) = build(&lit, w_lit - 1);
        assert_eq!((out, st.over), (Value::Null, true));

        // The room's own content past the cap: refused, with or without a
        // last message.
        let mut own = room(&light);
        own["pad"] = json!("p".repeat(3_000));
        assert!(build(&own, cap).1.over);
        assert!(element(&own.to_string(), cap).1);
        assert_eq!(value_within(&own.to_string(), cap).unwrap().0, None);

        // Twice: the last one wins.
        let twice = |a: &Value, b: &Value| {
            format!(r#"{{"_id":"r","lastMessage":{a},"n":1,"lastMessage":{b}}}"#)
        };
        let (out, _) = value_within(&twice(&heavy, &light), cap).unwrap();
        assert_eq!(out, Some(json!({"_id": "r", "lastMessage": light, "n": 1})));
        let (out, _) = value_within(&twice(&light, &heavy), cap).unwrap();
        assert_eq!(out, Some(json!({"_id": "r", "lastMessage": null, "n": 1})));
        let (out, over, _) = element(&twice(&light, &heavy), cap);
        assert_eq!(out, json!({"_id": "r", "lastMessage": null, "n": 1}));
        assert!(!over);
        // Any other key past the cap refuses the value as before.
        let other = json!({"_id": "r", "lastMessages": heavy});
        assert_eq!(value_within(&other.to_string(), cap).unwrap().0, None);
    }

    /// `md` is weighed apart at any depth, and inside `attachments` every
    /// array or object under a key: a message heavy in its `md`, in a
    /// container of its attachment or in a quote's or pin notice's copied
    /// parts is kept without them; one heavy in a string of its attachment or
    /// in its own keys is refused; apart values nest, a dropped inner one is
    /// charged as one `Null` to the outer one, and a dropped outer one holds
    /// nothing of its inner ones.
    #[test]
    fn md_and_quoted_attachments_are_weighed_apart() {
        let cap = 6_000;
        let heavy = json!("x".repeat(8_000));
        let weigh = |v: &Value| value_within(&v.to_string(), cap).unwrap();
        // The message's own `md`.
        let msg = |md: &Value| json!({"_id": "m", "msg": "", "md": md, "n": 1});
        let (out, w) = weigh(&msg(&json!([heavy])));
        assert_eq!(out, Some(msg(&Value::Null)));
        assert_eq!(w, bound::read_weight(&msg(&Value::Null)));
        // A quote as the server builds it: the quoted message's `md` and
        // `attachments` copied; and a quote of a quote.
        let quote = |md: &Value, atts: &Value| {
            json!({"text": "t", "md": md, "message_link": "l", "author_name": "a",
                "attachments": atts, "ts": "2026-01-01T00:00:00.000Z"})
        };
        let quoting = |q: &Value| json!({"_id": "q", "msg": "see", "attachments": [q]});
        for q in [
            quote(&json!([heavy]), &json!([])),
            quote(&json!([]), &json!([{"x": heavy}])),
            quote(&json!([]), &json!([quote(&json!([heavy]), &json!([]))])),
        ] {
            let (out, _) = weigh(&quoting(&q));
            let out = out.expect("the quoting message is kept");
            let kept = &out["attachments"][0];
            assert_eq!(out["msg"], "see");
            assert_eq!(
                (&kept["text"], &kept["author_name"]),
                (&json!("t"), &json!("a"))
            );
            assert_eq!(kept["message_link"], "l");
            assert!(
                !serde_json::to_string(&out)
                    .unwrap()
                    .contains(&"x".repeat(100))
            );
        }
        // The heavy part one level down: the inner value is dropped, the
        // outer kept and charged with one `Null` in its place.
        let inner = quoting(&quote(
            &json!([]),
            &json!([quote(&json!([heavy]), &json!([]))]),
        ));
        let want = quoting(&quote(
            &json!([]),
            &json!([quote(&Value::Null, &json!([]))]),
        ));
        assert_eq!(
            weigh(&inner),
            (Some(want.clone()), bound::read_weight(&want))
        );
        // A quote of a quote of a message heavy in its own attachment: the
        // innermost quote's copied attachments dropped, both quotes kept.
        let file = |atts: Value| quote(&json!([]), &atts);
        let deep = quoting(&quote(&json!([]), &json!([file(json!([{"x": heavy}]))])));
        let want = quoting(&quote(&json!([]), &json!([file(Value::Null)])));
        assert_eq!(
            weigh(&deep),
            (Some(want.clone()), bound::read_weight(&want))
        );
        // A quote's attachments past the cap with a light `md` inside: the
        // outer dropped, nothing of the inner kept.
        let outer = quoting(&quote(
            &json!([]),
            &json!([{"md": ["light"], "pad": heavy}]),
        ));
        let want = quoting(&quote(&json!([]), &Value::Null));
        assert_eq!(weigh(&outer).0, Some(want));
        // An `md` within the cap but past what the keys before it left of
        // it: dropped, the message kept.
        let padded = json!({"_id": "p", "alias": "y".repeat(3_000), "md": ["z".repeat(3_000)]});
        let want = json!({"_id": "p", "alias": "y".repeat(3_000), "md": null});
        assert_eq!(
            weigh(&padded),
            (Some(want.clone()), bound::read_weight(&want))
        );
        // Inside `attachments` every array or object under a key is apart,
        // whatever its name; a scalar never is.
        let own = |att: Value| json!({"_id": "f", "msg": "", "attachments": [att]});
        // A container beside a caption: dropped, the caption kept.
        let (out, w) = weigh(&own(json!({"description": "d", "x": [heavy]})));
        let want = own(json!({"description": "d", "x": null}));
        assert_eq!((out, w), (Some(want.clone()), bound::read_weight(&want)));
        // A quote's copied `translations` (`createQuoteAttachment`) and a pin
        // notice's copied `content` (`pinMessage`).
        let quoted =
            |tr: Value| quoting(&json!({"text": "t", "translations": tr, "author_name": "a"}));
        let want = quoted(Value::Null);
        assert_eq!(
            weigh(&quoted(json!({"en": heavy}))),
            (Some(want.clone()), bound::read_weight(&want))
        );
        let pin = |content: Value| {
            json!({"_id": "p", "t": "message_pinned", "msg": "", "attachments": [
                {"text": "t", "author_name": "a", "content": content, "ts": "2026-01-01T00:00:00.000Z"}]})
        };
        let want = pin(Value::Null);
        let heavy_content = json!({"algorithm": "rc.v2.aes-sha2", "ciphertext": heavy});
        assert_eq!(
            weigh(&pin(heavy_content.clone())),
            (Some(want.clone()), bound::read_weight(&want))
        );
        // A string of an attachment past the cap refuses the element: it is
        // never read as `null`.
        let caption = own(json!({"description": heavy}));
        assert_eq!(weigh(&caption).0, None);
        assert!(element(&caption.to_string(), cap).1);
        let own_string = own(json!({"description": "d", "x": heavy}));
        assert_eq!(weigh(&own_string).0, None);
        // A message's own keys are never apart: heavy in its top-level
        // `content`, `translations` or an unknown key, it is refused whole.
        for key in ["content", "translations", "x"] {
            let mut top = json!({"_id": "f", "msg": "", "attachments": []});
            top[key] = json!({"k": [heavy]});
            assert_eq!(weigh(&top).0, None, "{key}");
            assert!(element(&top.to_string(), cap).1, "{key}");
        }
        // `attachments` outside any `attachments` is not apart, at any depth
        // of other keys.
        let deep = json!({"a": {"b": [{"attachments": [{"x": heavy}]}]}});
        assert_eq!(weigh(&deep).0, None);
        // A room whose last message is heavy in its own keys: no last
        // message; heavy in its `md`: the last message without it.
        let room = |lm: &Value| json!({"_id": "r", "lastMessage": lm, "name": "after"});
        assert_eq!(weigh(&room(&own_string)).0, Some(room(&Value::Null)));
        let md_heavy = msg(&json!([heavy]));
        assert_eq!(weigh(&room(&md_heavy)).0, Some(room(&msg(&Value::Null))));
    }

    /// The weight [`value_within`] counts for `text`, read whole.
    fn weight_of(text: &str) -> u64 {
        value_within(text, u64::MAX).unwrap().1
    }

    /// Heap bytes of a value, counted from its structure: `serde_json`'s map
    /// is a B-tree with 11 entries a leaf (at least 5 but for the only one).
    fn held(v: &Value) -> u64 {
        const NODE: usize = 11 * (size_of::<String>() + size_of::<Value>()) + 16;
        match v {
            Value::String(s) => s.capacity() as u64,
            Value::Array(a) => {
                (a.capacity() * size_of::<Value>()) as u64 + a.iter().map(held).sum::<u64>()
            }
            Value::Object(m) if !m.is_empty() => {
                ((m.len() / 5).max(1) * NODE) as u64
                    + m.iter()
                        .map(|(k, v)| k.capacity() as u64 + held(v))
                        .sum::<u64>()
            }
            _ => 0,
        }
    }

    /// Whatever 16 MiB of text say, the value built of them takes no more
    /// memory than the phones' cap says, also just below it, where all of it
    /// is kept; and an honest message fits it many times.
    #[test]
    fn a_16_mib_frame_stays_under_the_phone_cap() {
        let cap = bound::PHONE_ELEMENT_CAP as u64;
        for entry in [
            "0",
            "{}",
            "[]",
            "[0]",
            r#"{"":0}"#,
            r#"{"":{"":0}}"#,
            r#"{"a":0,"b":0}"#,
            r#""x""#,
        ] {
            let list = |n: usize| {
                let mut s = String::with_capacity(n * (entry.len() + 1) + 2);
                s.push('[');
                for i in 0..n {
                    s.push_str(if i > 0 { "," } else { "" });
                    s.push_str(entry);
                }
                s.push(']');
                s
            };
            let one = weight_of(&list(1)) - 256;
            let most = ((cap - 256) / one) as usize;
            let fits = list(most);
            assert!(fits.len() < 16 << 20, "{entry}");
            let (v, w) = value_within(&fits, cap).unwrap();
            assert!(w <= cap && w > cap - 2 * one, "{entry}: {w}");
            let bytes = held(&v.unwrap());
            assert!(bytes <= cap / 10 * 11, "{entry}: {bytes} bytes for {w}");
            let whole = list((16 << 20) / (entry.len() + 1) - 1);
            assert_eq!(value_within(&whole, cap).unwrap().0, None, "{entry}");
        }
        // 5,000 emoji, the most of a message's text at the server's default
        // limit, and its tree.
        let md: Vec<Value> = (0..5_000)
            .map(|_| json!({"type": "EMOJI", "value": {"type": "PLAIN_TEXT", "value": "smile"}, "shortCode": "smile"}))
            .collect();
        let m = json!({"_id": "m", "rid": "r", "msg": ":smile:".repeat(5_000),
            "md": [{"type": "PARAGRAPH", "value": md}]});
        let (v, w) = value_within(&m.to_string(), cap).unwrap();
        assert_eq!(v, Some(m));
        assert!(w * 4 < cap, "{w}");
    }

    /// `n` times `open`, `inner`, then `n` times `close`.
    fn chain(n: usize, open: &str, inner: &str, close: &str) -> String {
        format!("{}{inner}{}", open.repeat(n), close.repeat(n))
    }

    /// A record is charged at least what the values it keeps raw take,
    /// whatever their shape, by a list and by the event queue alike.
    #[test]
    fn kept_raw_values_are_charged_what_they_hold() {
        use crate::session::decode_weighed;
        for entry in [
            chain(12, r#"{"a":"#, "0", "}"),
            r#"{"":0}"#.to_owned(),
            r#"{"a":0,"b":0}"#.to_owned(),
            r#"{"a":{}}"#.to_owned(),
            r#""x""#.to_owned(),
        ] {
            let n = (40 << 10) / (entry.len() + 1);
            let list = format!("[{}]", vec![entry.as_str(); n].join(","));
            let list: Value = serde_json::from_str(&list).unwrap();
            let kept = |bytes: u64, cost: u64, what: &str| {
                assert!(bytes > 100_000, "{what} of {entry}: only {bytes} bytes");
                assert!(
                    bytes <= cost / 10 * 11,
                    "{what} of {entry}: {bytes} bytes for {cost}"
                );
            };

            let v = json!({"_id": "r", "t": "p", "customFields": {"a": list}});
            let Element::Kept(room, Some(cost)) = Room::from_element(v) else {
                panic!("room of {entry}");
            };
            let fields = held(room.custom_fields.as_ref().unwrap());
            kept(fields, cost.parts[Part::CustomFields as usize], "fields");

            let v = json!({"_id": "m", "rid": "r", "msg": "", "blocks": list});
            let Element::Kept(m, Some(cost)) = Message::from_element(v.clone()) else {
                panic!("message of {entry}");
            };
            let Some(blocks) = m.blocks.as_ref().map(held) else {
                panic!("no blocks of {entry}");
            };
            kept(blocks, cost.own, "blocks");
            let frame = |collection: &str, event: &str, args: Value| meteor_ddp::DataMessage {
                kind: meteor_ddp::DataKind::Changed,
                collection: collection.into(),
                id: "id".into(),
                fields: json!({"eventName": event, "args": args})
                    .as_object()
                    .cloned(),
                cleared: Vec::new(),
                before: None,
            };
            let args = json!([v, {"roomType": "c"}]);
            let d = frame("stream-room-messages", "__my_messages__", args);
            let (_, cost) = decode_weighed(&d).unwrap();
            kept(blocks, cost, "message event");
            let d = frame("stream-notify-all", "no-such-event", json!([list]));
            let (_, cost) = decode_weighed(&d).unwrap();
            kept(held(&list), cost, "other event");
        }
    }

    /// A message is charged at least what its mentions and channels take, with
    /// every string in an allocation of its own, by a list and by the event
    /// queue alike.
    #[test]
    fn kept_mentions_and_channels_are_charged_what_they_hold() {
        // An allocation of a 64-bit allocator: 8 bytes beside the text, in
        // steps of 16, at least 32.
        let alloc = |s: &String| match s.capacity() {
            0 => 0,
            n => (n + 8).next_multiple_of(16).max(32),
        };
        let some = |s: &Option<String>| s.as_ref().map_or(0, alloc);
        let message = |more: Value| {
            let mut v = json!({"_id": "m", "rid": "r", "msg": ""});
            v.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            let Element::Kept(m, Some(cost)) = Message::from_element(v.clone()) else {
                panic!("a message that is not kept");
            };
            let (_, event) = bound::from_ref_held::<Message>(&v, &bound::MESSAGE).unwrap();
            assert_eq!(event, cost.own);
            (m, cost.own)
        };
        let bare = message(json!({})).1;
        for entry in [
            json!({"_id": "aBcDeFgHiJkLmNoPq", "username": "some.user", "name": "Some User", "type": "user"}),
            json!({"_id": "a", "username": "b", "name": "c", "fname": "d", "type": "e"}),
        ] {
            let (m, cost) = message(json!({"mentions": vec![&entry; 1_000]}));
            let kept = m.mentions.unwrap();
            assert_eq!(kept.len(), 1_000);
            let bytes = size_of_val(kept.as_slice())
                + kept
                    .iter()
                    .map(|m| {
                        alloc(&m.id)
                            + some(&m.kind)
                            + some(&m.username)
                            + some(&m.name)
                            + some(&m.fname)
                    })
                    .sum::<usize>();
            let cost = cost - bare;
            assert!(bytes as u64 <= cost, "mentions: {bytes} bytes for {cost}");

            let (m, cost) = message(json!({"channels": vec![&entry; 1_000]}));
            let kept = m.channels.unwrap();
            assert_eq!(kept.len(), 1_000);
            let bytes = size_of_val(kept.as_slice())
                + kept
                    .iter()
                    .map(|c| alloc(&c.id) + some(&c.name) + some(&c.fname))
                    .sum::<usize>();
            let cost = cost - bare;
            assert!(bytes as u64 <= cost, "channels: {bytes} bytes for {cost}");
        }
    }

    /// A list charged its records' parts holds, once it dropped some of them,
    /// exactly what the same list sent without those parts is charged:
    /// whatever the parts are, dropped the heaviest first, all, or as they
    /// come.
    #[test]
    fn a_dropped_part_gives_back_what_it_was_charged() {
        let nested = |chains: usize| {
            let list = vec![chain(12, r#"{"a":"#, "0", "}"); chains].join(",");
            parsed(&format!(r#"{{"a":[{list}],"b":{{}},"":"x"}}"#))
        };
        let mentions = |n: usize| -> Vec<Value> {
            (0..n)
                .map(|i| json!({"_id": format!("u{i}"), "username": format!("user{i}"), "name": "N", "type": "user"}))
                .collect()
        };
        let last = |more: Value| {
            let mut m = json!({"_id": "m", "rid": "r", "msg": "hi", "ts": {"$date": 1},
                "u": {"_id": "x", "username": "x"}});
            m.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            m
        };
        let parts: [Vec<Value>; Part::COUNT] = [
            vec![
                last(json!({})),
                last(json!({"content": nested(20)})),
                last(json!({"mentions": mentions(300)})),
                last(
                    json!({"md": [{"type": "PARAGRAPH", "value": [{"type": "PLAIN_TEXT", "value": "hi"}]}],
                    "attachments": [{"text": "t", "title": "t", "image_url": "/i", "attachments": [{"text": "q"}]}],
                    "files": [{"_id": "f", "name": "n", "type": "image/png"}],
                    "reactions": {":x:": {"usernames": ["a", "b"]}}}),
                ),
                last(json!({"msg": "long ".repeat(2_000)})),
                // Not kept by the models: nothing is charged for them.
                last(json!({"msg": 7, "mentions": mentions(50)})),
                last(json!({"_id": "i".repeat(300)})),
                Value::Null,
            ],
            vec![
                nested(30),
                json!({"k": "light"}),
                json!({}),
                json!(["", [], {"a": {"b": {}}}]),
                json!("text"),
                json!(0),
                // Past the gate's own bound, and none.
                json!("x".repeat(300 << 10)),
                Value::Null,
            ],
        ];
        // Records with every pair of parts.
        let records: Vec<Value> = (0..parts[0].len() * parts[1].len())
            .map(|i| {
                json!({"_id": format!("r{i}"), "rid": format!("r{i}"), "t": "c", "name": "n",
                    "u": {"_id": "x"},
                    "lastMessage": parts[0][i % parts[0].len()],
                    "customFields": parts[1][i / parts[0].len()]})
            })
            .collect();
        fn list<T: Record>(kept: &mut Kept, records: &[Value]) -> Vec<T> {
            let mut items = Vec::new();
            for v in records {
                let Element::Kept(t, Some(cost)) = T::from_element(v.clone()) else {
                    panic!("a record that is not kept");
                };
                assert!(kept.keep(&mut items, t, cost));
            }
            items
        }
        fn check<T: Record>(records: &[Value]) {
            let has = |t: &T, part| t.has_part(part) == Some(true);
            // The charge of `records` without the parts `items` do not have.
            let sent_so = |items: &[T]| {
                let mut sent = records.to_vec();
                for (v, t) in sent.iter_mut().zip(items) {
                    for part in Part::ALL {
                        if !has(t, part) {
                            v.as_object_mut().unwrap().remove(Part::KEYS[part as usize]);
                        }
                    }
                }
                let mut bare = Kept::new(usize::MAX);
                list::<T>(&mut bare, &sent);
                (bare.used, bare.fields)
            };
            let mut whole = Kept::new(usize::MAX);
            let items = list::<T>(&mut whole, records);
            assert_eq!(
                (whole.used, whole.fields),
                sent_so(&items),
                "nothing dropped"
            );
            for part in Part::ALL {
                let held = items.iter().filter(|t| has(t, part)).count();
                let sum: u64 = whole.parts[part as usize].iter().map(|(c, _)| c).sum();
                assert_eq!(whole.parts[part as usize].len(), held, "{part:?}");
                // Down to each of these shares of what the part costs.
                for keep in [sum / 10 * 9, sum / 2, sum / 10, 0] {
                    let mut k = Kept::new(usize::MAX);
                    let mut items = list::<T>(&mut k, records);
                    let target = whole.used - (sum - keep);
                    k.lighten(&mut items, part, |k| k.used <= target);
                    assert!(k.used <= target, "{part:?} {keep}");
                    assert_eq!((k.used, k.fields), sent_so(&items), "{part:?} {keep}");
                    let left = items.iter().filter(|t| has(t, part)).count();
                    assert_eq!(left == 0, keep == 0 || held == 0, "{part:?} {keep}");
                }
            }
            // Every part dropped, then a list whose records come without.
            let mut k = Kept::new(usize::MAX);
            let mut items = list::<T>(&mut k, records);
            for part in Part::ALL {
                k.lighten(&mut items, part, |_| false);
            }
            assert_eq!((k.used, k.fields), sent_so(&items));
            assert_eq!(k.fields, 0);
            let before = k.used;
            let more = list::<T>(&mut k, records);
            assert!(more.iter().all(|t| Part::ALL.iter().all(|p| !has(t, *p))));
            assert_eq!((k.used - before, k.fields), sent_so(&more));
            // Under a cap that the list passes, dropped while it is read.
            let bare = sent_so(&more).0;
            let cap = bare + (whole.used - bare) / 2;
            let mut k = Kept::new(cap as usize);
            let items = list::<T>(&mut k, records);
            assert!(k.used <= cap);
            assert_eq!((k.used, k.fields), sent_so(&items), "under a cap");
        }
        check::<Room>(&records);
        check::<Subscription>(&records);

        // A last message is charged at least what its mentions take.
        let v = json!({"_id": "r", "t": "c", "lastMessage": last(json!({"mentions": mentions(1_000)}))});
        let Element::Kept(room, Some(cost)) = Room::from_element(v) else {
            panic!("a room that is not kept");
        };
        let kept = room.last_message.unwrap().mentions.unwrap();
        assert_eq!(kept.len(), 1_000);
        let bytes: usize = kept
            .iter()
            .map(|m| {
                size_of_val(m) + m.id.capacity() + m.username.as_ref().map_or(0, String::capacity)
            })
            .sum();
        assert!(bytes as u64 <= cost.parts[Part::LastMessage as usize]);
    }

    /// An `md` has a limit of its own, whatever is left of the cap: the
    /// heaviest tree the models take is read whole, also inside a quote, and
    /// one past the limit costs next to nothing and is lost to the models
    /// with the same mark as any tree outside their limits.
    #[test]
    fn an_md_has_a_limit_of_its_own() {
        use crate::models::md::{MAX_MD_NODES, MAX_MD_TEXT_BYTES};
        let cap = bound::ELEMENT_HARD_CAP as u64;
        let most = bound::MAX_MD_WEIGHT;
        // `pairs` one-entry objects with an empty object in each, in a list,
        // and one string.
        let md = |pairs: usize, text: usize| {
            format!(
                r#"["{}"{}]"#,
                "x".repeat(text),
                r#",{"":{"":0}}"#.repeat(pairs)
            )
        };
        let pairs = (MAX_MD_NODES - 2) / 3;
        let light = md(pairs, MAX_MD_TEXT_BYTES);
        assert!(crate::models::md::within_limits(&parsed(&light)));
        assert!(weight_of(&light) <= most, "a tree the models take");
        let message = |md: &str| format!(r#"{{"_id":"m","rid":"r","msg":"hi","md":{md}}}"#);
        let quote = |md: &str| {
            format!(
                r#"{{"_id":"m","rid":"r","msg":"hi","attachments":[{{"text":"t","md":{md}}}]}}"#
            )
        };
        let heavy = md((most / (640 * 2 + 256)) as usize + 1, 0);
        assert!(value_within(&heavy, cap).unwrap().1 > most);
        for shape in [&message as &dyn Fn(&str) -> String, &quote] {
            assert_eq!(
                value_within(&shape(&light), cap).unwrap().0,
                Some(parsed(&shape(&light)))
            );
            let (out, w) = value_within(&shape(&heavy), cap).unwrap();
            assert!(w < 20_000, "{w}");
            let m: Message = bound::from_value(out.unwrap(), &bound::MESSAGE).unwrap();
            assert_eq!(m.msg, "hi");
            assert!(m.md.is_none());
        }
        let (out, _) = value_within(&message(&heavy), cap).unwrap();
        let m: Message = bound::from_value(out.unwrap(), &bound::MESSAGE).unwrap();
        assert!(m.bounded.md_dropped);
        // Where less than the limit is left, it is absent as before.
        let small = most / 2;
        assert_eq!(
            value_within(&message(&heavy), small).unwrap().0,
            Some(parsed(&message("null")))
        );
    }

    // Decision A4: a value weighed apart is built against what is left minus
    // the element's reserve (cap / 32), so a copied part sized to what is left
    // no longer makes the record around it fail by itself (G1), at every
    // apart level; the record still fails when its own part after the kept
    // part passes the reserve (decision A5: accepted).

    /// The cap of the brim tests below and its reserve.
    const BRIM_CAP: u64 = 49_152;
    const BRIM_R: u64 = BRIM_CAP / 32;
    const T: &str = "2026-01-01T00:00:00.000Z";

    fn parsed(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    /// A room as `rooms-changed` sends it: `lm` and more keys after its
    /// `lastMessage` (`Rooms.ts` sets both in one `$set`).
    fn brim_room(lm: &str) -> String {
        format!(
            r#"{{"_id":"r","t":"c","name":"general","lastMessage":{lm},"lm":{{"$date":1765700000000}},"usersCount":3}}"#
        )
    }

    /// The weight of `brim_room`'s keys after its `lastMessage`.
    fn brim_room_tail() -> u64 {
        bound::read_weight(&json!({"lm": {"$date": 1_765_700_000_000_u64}, "usersCount": 3}))
            - 256
            - bound::MAP_NODE_COST
    }

    /// A last message of weight `w` (at least 775).
    fn plain_message(w: u64) -> String {
        let base = weight_of(r#"{"_id":"m","msg":""}"#);
        json!({"_id": "m", "msg": "x".repeat((w - base) as usize)}).to_string()
    }

    /// G1's input: the quote shape at cap 6,768 with an `md` of 17, 16, 15
    /// and 14 nulls. R = 211; 2,332 before the `md` value (4,436 left, 4,225
    /// for the `md`), 537 after it (`message_link`, `author_name`); an `md`
    /// of n nulls weighs 256 × (n + 1). The same shape at a cap whose
    /// reserve passes its tail is never refused.
    #[test]
    fn a_quote_sized_to_what_is_left_is_kept_without_its_md() {
        let quoting = |n: usize| {
            let md = serde_json::to_string(&vec![Value::Null; n]).unwrap();
            format!(
                r#"{{"_id":"q","msg":"see","attachments":[{{"text":"t","md":{md},"message_link":"l","author_name":"a"}}]}}"#
            )
        };
        let without_md = json!({"_id": "q", "msg": "see", "attachments": [
            {"text": "t", "md": null, "message_link": "l", "author_name": "a"}]});
        let w_without = bound::read_weight(&without_md);
        assert_eq!(w_without, 3_125);
        let at = |n: usize, cap: u64| value_within(&quoting(n), cap).unwrap();
        // 16 (4,352): fits what is left but not what is left minus R:
        // dropped, the message kept (at c038bff: kept, then
        // refused at `message_link`).
        assert_eq!(at(16, 6_768), (Some(without_md.clone()), w_without));
        assert!(!element(&quoting(16), 6_768).1);
        // 17 (4,608): past what is left, dropped (as at c038bff).
        assert_eq!(at(17, 6_768), (Some(without_md.clone()), w_without));
        // 15 (4,096): fits with R to spare (340 left after it), so it is
        // kept; the message's own 537 after it pass R and the cap (6,965):
        // refused, as at c038bff. A4's own limit: at this cap R (211) is
        // less than what this shape carries after its `md`.
        assert_eq!(at(15, 6_768).0, None);
        // 14 (3,840): the whole message fits (6,709): read as serde_json.
        assert_eq!(at(14, 6_768), (Some(parsed(&quoting(14))), 6_709));
        // At cap 19,968 (R 624, more than the 537 after the `md`): 17,012
        // for the `md`, kept whole up to 65 nulls (16,896; 19,765 in all),
        // dropped from 66 on (66 and 67 refused at c038bff).
        for n in 0..=80 {
            let (out, w) = at(n, 19_968);
            if n <= 65 {
                assert_eq!(out, Some(parsed(&quoting(n))), "{n}");
                assert_eq!(w, bound::read_weight(&parsed(&quoting(n))));
            } else {
                assert_eq!((out, w), (Some(without_md.clone()), w_without), "{n}");
            }
        }
    }

    /// A pin notice (`pinMessage.ts`) whose copied `content` is sized to
    /// the brim of what is left: kept without it (at c038bff the keys after
    /// it passed the cap: refused). With exactly R to spare it is read
    /// whole; one more and it is dropped.
    #[test]
    fn a_pin_notice_sized_to_the_brim_is_kept() {
        let (cap, r) = (BRIM_CAP, BRIM_R);
        let pin = |content: &str| {
            format!(
                r#"{{"_id":"p","t":"message_pinned","msg":"","u":{{"_id":"u1","username":"pinner"}},"attachments":[{{"text":"hello","author_name":"mallory","author_icon":"/avatar/mallory","content":{content},"ts":"{T}"}}],"_updatedAt":"{T}"}}"#
            )
        };
        let content = |w: u64| {
            let base = weight_of(r#"{"algorithm":"rc.v2.aes-sha2","ciphertext":""}"#);
            json!({"algorithm": "rc.v2.aes-sha2", "ciphertext": "x".repeat((w - base) as usize)})
                .to_string()
        };
        let tail =
            bound::read_weight(&json!({"ts": T, "_updatedAt": T})) - 256 - bound::MAP_NODE_COST;
        let w_null = weight_of(&pin("null"));
        let left = cap - (w_null - 256 - tail);
        let want = parsed(&pin("null"));
        let brim = pin(&content(left));
        assert_eq!(
            value_within(&brim, cap).unwrap(),
            (Some(want.clone()), w_null)
        );
        let (out, over, _) = element(&brim, cap);
        assert_eq!((out, over), (want.clone(), false));
        let spare = pin(&content(left - r));
        assert_eq!(value_within(&spare, cap).unwrap().0, Some(parsed(&spare)));
        let over = pin(&content(left - r + 1));
        assert_eq!(value_within(&over, cap).unwrap().0, Some(want));
    }

    /// A room whose `lastMessage` is sized to the brim: kept with `lm` and
    /// its other fields, without the last message (at c038bff `lm` after it
    /// passed the cap: refused); as an element of a list and inside a
    /// `rooms-changed` frame.
    #[test]
    fn a_room_sized_to_the_brim_keeps_lm() {
        let cap = BRIM_CAP;
        let frame = |lm: &str| {
            format!(
                r#"{{"msg":"changed","collection":"stream-notify-user","id":"id","fields":{{"eventName":"uid/rooms-changed","args":["updated",{}]}}}}"#,
                brim_room(lm)
            )
        };
        let sized = |text: &dyn Fn(&str) -> String| {
            let before = weight_of(&text("null")) - 256 - brim_room_tail();
            text(&plain_message(cap - before))
        };
        for text in [&brim_room as &dyn Fn(&str) -> String, &frame] {
            let got = value_within(&sized(text), cap).unwrap();
            assert_eq!(got, (Some(parsed(&text("null"))), weight_of(&text("null"))));
        }
        let (out, over, _) = element(&sized(&brim_room), cap);
        assert!(!over);
        assert_eq!(out, parsed(&brim_room("null")));
        assert_eq!(out["lm"], json!({"$date": 1_765_700_000_000_u64}));
        assert_eq!(
            (&out["name"], &out["usersCount"]),
            (&json!("general"), &json!(3))
        );
    }

    /// The reserve at the inner level: a last message quoting a message
    /// whose copied `md` is sized to the brim of the `lastMessage` weigher,
    /// and to that brim less the weigher's cap / 32 (what a reserve taken
    /// from the nested weigher's cap would keep): the last message is kept
    /// without that `md`. With R to spare at both levels the room is read
    /// whole.
    #[test]
    fn the_reserve_holds_inside_a_last_message() {
        let (cap, r) = (BRIM_CAP, BRIM_R);
        let lm = |md: &str| {
            format!(
                r#"{{"_id":"m","msg":"see","attachments":[{{"text":"t","md":{md},"message_link":"l","author_name":"a"}}],"ts":"{T}"}}"#
            )
        };
        let md = |w: u64| json!(["y".repeat((w - 512) as usize)]).to_string();
        // The `lastMessage` weigher's cap, and its weight before the `md`.
        let c1 = cap - (weight_of(&brim_room("null")) - 256 - brim_room_tail()) - r;
        let l_tail = bound::read_weight(&json!({"message_link": "l", "author_name": "a", "ts": T}))
            - 256
            - bound::MAP_NODE_COST;
        let u1 = weight_of(&lm("null")) - 256 - l_tail;
        let want = parsed(&brim_room(&lm("null")));
        for w in [c1 - u1, c1 - u1 - c1 / 32, c1 - u1 - r + 1] {
            let text = brim_room(&lm(&md(w)));
            assert_eq!(
                value_within(&text, cap).unwrap().0,
                Some(want.clone()),
                "{w}"
            );
            assert_eq!(element(&text, cap).0, want, "{w}");
        }
        let text = brim_room(&lm(&md(c1 - u1 - r)));
        assert_eq!(value_within(&text, cap).unwrap().0, Some(parsed(&text)));
    }

    /// An element whose own part passes the cap is still refused, also with
    /// its last message dropped; and one whose own part after a kept last
    /// message passes R.
    #[test]
    fn an_element_heavy_in_its_own_part_is_refused() {
        let (cap, r) = (BRIM_CAP, BRIM_R);
        let own = brim_room(&plain_message(100_000)).replace("general", &"g".repeat(cap as usize));
        assert_eq!(value_within(&own, cap).unwrap().0, None);
        assert!(element(&own, cap).1);
        let before = weight_of(&brim_room("null")) - 256 - brim_room_tail();
        let kept = brim_room(&plain_message(cap - before - r));
        // The last message fits with R to spare, the rest is read whole.
        assert_eq!(value_within(&kept, cap).unwrap().0, Some(parsed(&kept)));
        let heavy_tail = kept.replace(
            r#""usersCount":3"#,
            &format!(r#""topic":"{}""#, "z".repeat(r as usize)),
        );
        assert_eq!(value_within(&heavy_tail, cap).unwrap().0, None);
        assert!(element(&heavy_tail, cap).1);
    }

    /// [`value_within`] at the frame cap against `serde_json::from_str` on
    /// generated texts: valid ones (numbers of every form, escapes and
    /// surrogate pairs, repeated keys, the keys weighed apart (`lastMessage`,
    /// `md`, escaped too, and keys inside nested `attachments`) that fit,
    /// white space, depth around the limit) give the same value, and cut or
    /// extended ones the same kind of error.
    #[test]
    fn value_within_equals_the_value_parse_on_generated_texts() {
        struct Gen(u64);
        impl Gen {
            fn next(&mut self, n: u64) -> u64 {
                self.0 = self
                    .0
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (self.0 >> 33) % n
            }
            fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
                xs[self.next(xs.len() as u64) as usize]
            }
            fn value(&mut self, depth: u32, out: &mut String) {
                let ws = [" ", "", "\n", "\t", ""];
                out.push_str(self.pick(&ws));
                match if depth == 0 {
                    self.next(3)
                } else {
                    self.next(6)
                } {
                    0 => out.push_str(self.pick(&[
                        "0",
                        "-0",
                        "-0.0",
                        "1e2",
                        "1E+2",
                        "2.5e-308",
                        "1.7976931348623157e308",
                        "18446744073709551615",
                        "18446744073709551616",
                        "-9223372036854775808",
                        "-9223372036854775809",
                        "123456789012345678901234567890",
                        "0.1",
                        "true",
                        "false",
                        "null",
                    ])),
                    1 | 2 => {
                        out.push('"');
                        for _ in 0..self.next(4) {
                            out.push_str(self.pick(&[
                                "a",
                                "é",
                                "😀",
                                r"\n",
                                r#"\""#,
                                r"\\",
                                r"\/",
                                r"é",
                                r"😀",
                                r"\u0000",
                                "lastMessage",
                            ]));
                        }
                        out.push('"');
                    }
                    3 | 4 => {
                        out.push('{');
                        for i in 0..self.next(4) {
                            if i > 0 {
                                out.push(',');
                            }
                            let key = self.pick(&[
                                "a",
                                "a",
                                "lastMessage",
                                "lastMessage",
                                "\\u0061",
                                "_id",
                                "md",
                                "\\u006dd",
                                "attachments",
                                "attachments",
                                "attachments",
                                "translations",
                                "content",
                            ]);
                            out.push_str(&format!("\"{key}\":"));
                            self.value(depth - 1, out);
                        }
                        out.push('}');
                    }
                    _ => {
                        out.push('[');
                        for i in 0..self.next(4) {
                            if i > 0 {
                                out.push(',');
                            }
                            self.value(depth - 1, out);
                        }
                        out.push(']');
                    }
                }
                out.push_str(self.pick(&ws));
            }
        }
        /// Whether `v` has an array or object under a key inside an
        /// `attachments` value (what is weighed apart there).
        fn apart_inside(v: &Value, inside: bool) -> bool {
            match v {
                Value::Object(m) => m.iter().any(|(k, v)| {
                    (inside && (v.is_array() || v.is_object()))
                        || apart_inside(v, inside || k == "attachments")
                }),
                Value::Array(a) => a.iter().any(|v| apart_inside(v, inside)),
                _ => false,
            }
        }
        /// Whether anything of `text` may be weighed apart (also in a value
        /// a repeated key replaced): a key that may be read as one of the
        /// names, or `attachments`.
        fn may_be_apart(text: &str) -> bool {
            ["lastMessage", "md", "u006d", "attachments"]
                .iter()
                .any(|k| text.contains(k))
        }
        // At any cap: never a value over it, no panic; with nothing weighed
        // apart the reserve plays no part, so it is `serde_json`'s value
        // exactly when the text's read weight (a key twice counted twice)
        // fits.
        let any_cap = |text: &str, plain: Option<&Value>| -> bool {
            let w = plain.map(|_| value_within(text, u64::MAX).unwrap().1);
            let caps = [0, 1, 255, 256, 600, 2_000, 10_000]
                .into_iter()
                .chain(w.into_iter().flat_map(|w| [w / 2, w.saturating_sub(1), w]));
            for cap in caps {
                if let Ok((v, used)) = value_within(text, cap) {
                    if let Some(v) = &v {
                        assert!(used <= cap, "{cap} {text}");
                        // More than the value's own weight only with a
                        // key twice (each copy is counted).
                        assert!(bound::read_weight(v) <= used, "{cap} {text}");
                    }
                    if let (Some(p), Some(w)) = (plain, w)
                        && !may_be_apart(text)
                    {
                        assert_eq!(v.as_ref(), (w <= cap).then_some(p), "{cap} {text}");
                    }
                }
            }
            plain.is_some() && !may_be_apart(text)
        };
        // At the frame cap the reserve (16 MiB) cannot bite: every text is
        // under 64 KiB (asserted) with at most six apart levels, so each
        // apart value ends with far more than the reserve to spare
        // (512 MiB × (1 − 7/32) is more than any of them weighs).
        let (mut ok, mut err, mut inside, mut capped) = (0, 0, 0, 0);
        let mut same = |text: &str| {
            assert!(text.len() < 64 << 10);
            let plain = serde_json::from_str::<Value>(text);
            capped += usize::from(any_cap(text, plain.as_ref().ok()));
            match (value_within(text, bound::ELEMENT_HARD_CAP as u64), plain) {
                (Ok((Some(v), _)), Ok(p)) => {
                    assert_eq!(v, p, "{text}");
                    ok += 1;
                    inside += usize::from(apart_inside(&p, false));
                }
                (Err(a), Err(b)) => {
                    assert_eq!(a.classify(), b.classify(), "{text}");
                    err += 1;
                }
                (a, b) => panic!("{a:?} against {b:?} for {text}"),
            }
        };
        let mut g = Gen(7);
        for _ in 0..4_000 {
            let mut text = String::new();
            g.value(5, &mut text);
            same(&text);
            // Cut and extended.
            let cut = g.next(text.len() as u64 + 1) as usize;
            if text.is_char_boundary(cut) {
                same(&text[..cut]);
            }
            same(&format!(
                "{text}{}",
                g.pick(&["x", "}", "]", ",", " ", "{}"])
            ));
        }
        same("");
        same(r#""\ud800""#);
        same("1e400");
        // Depth around the limit. The `lastMessage` chains are invalid texts
        // (no innermost value): from the 32nd level on they are skipped by
        // `serde_json`'s `ignore_value`, which has no depth check, so they
        // fail as a syntax error there and no longer reach the depth limit
        // through `Apart` (the `[` chains do, through `Build`). The exception
        // of `value_within`'s doc: a valid text over 128 deep under 32 apart
        // levels would be `Ok` here and an error for `from_str`; none is
        // generated.
        for k in [126, 127, 128, 129] {
            same(&format!("{}{}", "[".repeat(k), "]".repeat(k)));
            same(&format!(
                "{}{}",
                "{\"lastMessage\":".repeat(k),
                "}".repeat(k)
            ));
        }
        // Where the reserve bites by depth alone: the value of the 32nd
        // nested `lastMessage` has nothing left once 32 reserves are taken
        // (cap × (1 − 32/32)), so it is `null`; up to 31 levels the value
        // is read whole.
        let chain = |k: usize, inner: &str| {
            format!("{}{inner}{}", "{\"lastMessage\":".repeat(k), "}".repeat(k))
        };
        let cap = bound::ELEMENT_HARD_CAP as u64;
        for k in [30, 31] {
            let want = serde_json::from_str::<Value>(&chain(k, "0")).unwrap();
            assert_eq!(value_within(&chain(k, "0"), cap).unwrap().0, Some(want));
        }
        let cut = serde_json::from_str::<Value>(&chain(32, "null")).unwrap();
        for k in [32, 33, 40] {
            assert_eq!(
                value_within(&chain(k, "0"), cap).unwrap().0,
                Some(cut.clone())
            );
        }
        println!("valid {ok}, invalid {err}, apart inside {inside}, every cap {capped}");
        assert!(
            ok > 2_000 && err > 2_000 && inside > 100 && capped > 500,
            "{ok} {err} {inside} {capped}"
        );
    }

    #[test]
    fn envelope_scalars_and_repeated_lists() {
        let body = br#"{"count":1,"messages":[{"_id":"a"}],"x":{"deep":[1,2]},"messages":[{"_id":"b"},{"_id":"c"}],"total":3,"count":2}"#;
        let p = parse_slice(
            body,
            (ListSlot::<Removed>::new("messages", 1 << 20),),
            usize::MAX,
        )
        .unwrap();
        let c = p.slots.0.found.unwrap();
        let ids: Vec<_> = c.items.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["b", "c"]);
        assert_eq!(c.raw_len, 2);
        assert_eq!(p.scalars.u64("count"), Some(2));
        assert_eq!(p.scalars.u64("total"), Some(3));
        assert!(p.scalars.object && !p.scalars.failed());
    }

    /// A list whose key comes again, shorter: what is dropped to stay within
    /// the answer's bound is dropped from the records of the second list.
    #[test]
    fn a_repeated_shorter_list_loses_parts_of_its_own_records() {
        let room = |i: usize| {
            json!({"_id": format!("r{i}"), "t": "c",
                "lastMessage": {"_id": "m", "rid": "r", "msg": "", "content": {"a": vec![0; 100]}}})
        };
        let Element::Kept(r, Some(cost)) = Room::from_element(room(0)) else {
            panic!("a room that is not kept");
        };
        let last = cost.parts[Part::LastMessage as usize];
        let bare = 2 * size_of_val(&r) as u64 + cost.own;
        assert!(last > 2 * bare, "{last} {bare}");
        // Between five and six rooms: the second of the second list passes it.
        let cap = usize::try_from((last + bare) * 11 / 2).unwrap();
        let rooms = |ids: std::ops::Range<usize>| Value::Array(ids.map(room).collect());
        let body = format!(r#"{{"update":{},"update":{}}}"#, rooms(0..4), rooms(4..6));
        let slots = (ListSlot::<Room>::new("update", 1 << 30),);
        let p = parse_slice(body.as_bytes(), slots, cap).unwrap();
        let c = p.slots.0.found.unwrap();
        let ids: Vec<_> = c.items.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["r4", "r5"]);
        assert_eq!((c.raw_len, c.refused, c.dropped), (2, 0, 0));
        // The first list's charge stays, so both give their last message.
        assert!(c.items.iter().all(|r| r.last_message.is_none()));
    }

    /// Per list, the first five refused or dropped elements get a warn line
    /// each and the rest one summary line with the counts.
    #[test]
    fn drops_are_logged_five_times_then_summed() {
        // A message whose `msg` is not a string fails its model (a
        // `Removed` with a non-string `rid` is refused, and takes no line).
        let items: Vec<String> = (0..20)
            .map(|i| format!(r#"{{"_id":"bad{i}","rid":"r","msg":7}}"#))
            .chain((0..3).map(|i| format!(r#"{{"_id":"ok{i}"}}"#)))
            .collect();
        let body = format!(r#"{{"messages":[{}]}}"#, items.join(","));
        let mut c = None;
        let out = crate::json_error::captured_logs(|| {
            let p = parse_slice(
                body.as_bytes(),
                (ListSlot::<Message>::new("messages", 1 << 20),),
                usize::MAX,
            )
            .unwrap();
            c = p.slots.0.found;
        });
        let c = c.unwrap();
        assert_eq!((c.items.len(), c.dropped), (3, 20));
        let warn: Vec<&str> = out.lines().filter(|l| l.starts_with("WARN")).collect();
        assert_eq!(warn.len(), 6, "{warn:?}");
        assert!(warn[4].contains("bad4"), "{}", warn[4]);
        assert!(warn[5].contains("dropped=20"), "{}", warn[5]);
        assert!(!warn[5].contains("bad"), "{}", warn[5]);
    }
}
