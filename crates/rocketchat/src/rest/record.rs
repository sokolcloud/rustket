//! Record responses, read one record at a time (design §3.2.1), and the
//! capped body reads every JSON answer of the client goes through.
//!
//! A response that holds records (messages, rooms, …) is not parsed into one
//! `Value`. An envelope visitor keeps the small scalars ([`Scalars`]), skips
//! every other unknown key without building it, and hands the keys that hold
//! records to their slots: a list ([`ListSlot`]), a single record
//! ([`OneSlot`]) or an object of more slots ([`NestedSlot`]). Each element is
//! built as a `Value` while its weight (`bound::value_weight`, §3.3.3) is
//! counted; once the weight passes the cap the element stops being built,
//! the rest of it is skipped and it is refused. Its raw `ts` and `_updatedAt`
//! are taken whatever its fate. Its type's [`Record::from_element`] then
//! makes the model. Each element a list keeps is charged against the
//! answer's bound of kept bytes ([`super::RestConfig::answer_kept_cap`]):
//! past it the answer is [`Error::BodyTooLarge`].
//!
//! A body of at most [`PARSE_IN_PLACE_MAX`] bytes is parsed from the collected
//! bytes. A longer one is parsed on a blocking thread that reads the bytes
//! collected so far and then the rest of the response through a bounded
//! channel of chunks; a cancelled caller drops the response and the channel,
//! and the parse ends on the closed channel.

use std::fmt;
use std::io::{self, Read};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::{Buf, Bytes};
use reqwest::{Method, RequestBuilder};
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
    UserInRole, UserReportsRow,
};
use crate::models::lenient::{Counted, DropLog, LoggedId, raw_time};
use crate::models::{
    Contact, ContactChannel, DirectoryEntry, History, Inquiry, JoinableCall, LivechatAgent,
    Message, Paginated, ReadReceipt, Removed, Room, RoomParent, RoomSummary, Subscription,
    SyncMessages, Team, TeamAutocompleteItem, TeamListItem, TeamMember, TeamRoomOfUser,
    UpdatedSince, User, UserSummary, UserTeam, VideoConference,
};

/// A record response of at most this many bytes is parsed from the collected
/// bytes; past it the parse moves to a blocking thread.
pub(crate) const PARSE_IN_PLACE_MAX: usize = 8 << 20;
/// Every other JSON body: past this, [`Error::BodyTooLarge`].
pub(crate) const JSON_BODY_MAX: usize = 64 << 20;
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
    /// The model, and the gate's weight of the record when a gate made it
    /// (otherwise the list charges the weight it read).
    Kept(T, Option<u32>),
    /// Kept out by the client's bounds; nothing to reset for it.
    Refused,
    /// Failed to parse (counted as `dropped`, with today's consequences).
    Invalid(serde_json::Error),
}

/// A record type read by [`ListSlot`] and [`OneSlot`]. `from_element` is the
/// one place that decides how an element's owned `Value` becomes the model.
pub(crate) trait Record: Sized + Send + 'static {
    fn from_element(v: Value) -> Element<Self>;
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

/// The gate under `p`, in place on the element's own value.
fn gated<T: bound::Bounded>(v: Value, p: &bound::Profile) -> Element<T> {
    match bound::from_value_weighed::<T>(v, p) {
        Ok((t, w)) => Element::Kept(t, Some(w)),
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
}

impl Record for Subscription {
    fn from_element(v: Value) -> Element<Self> {
        gated(v, &bound::SUBSCRIPTION)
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

typed_records!(bool, TeamRoomOfUser);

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
}

impl Weigh {
    fn new(cap: u64) -> Self {
        Self {
            used: 0,
            cap,
            over: false,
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
}

impl Kept {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            used: 0,
            cap: cap as u64,
            over: false,
        }
    }

    /// Charges one kept element of type `T` whose weight is `weight`: the
    /// element and the growth of its list (whose capacity doubles), and its
    /// weight. `false` once the total has passed the cap.
    fn charge<T>(&mut self, weight: u64) -> bool {
        let size = 2 * std::mem::size_of::<T>() as u64;
        self.used = self.used.saturating_add(size).saturating_add(weight);
        self.over |= self.used > self.cap;
        !self.over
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
        while let Some(key) = map.next_key_seed(Key(&mut *st))? {
            let Some(key) = key else {
                drop(out);
                map.next_value::<IgnoredAny>()?;
                skip_map(map)?;
                return Ok(Value::Null);
            };
            let v = map.next_value_seed(Build(&mut *st))?;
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

/// One whole JSON text built by [`Build`] within `cap` of raw weight: the
/// value and its weight, or `None` once the cap was passed (what was built
/// is released and the rest of the text is only scanned). Up to the cap it
/// errors as `serde_json::from_str::<Value>` does, trailing characters
/// included; past it the rest is checked for syntax only (no depth limit,
/// no number range), so such a text is over the cap, not an error.
pub(crate) fn value_within(text: &str, cap: u64) -> serde_json::Result<(Option<Value>, u64)> {
    let mut weigh = Weigh::new(cap);
    let mut de = serde_json::Deserializer::from_str(text);
    let v = Build(&mut weigh).deserialize(&mut de)?;
    de.end()?;
    Ok(((!weigh.over).then_some(v), weigh.used))
}

/// An object key, counted; `None` (nothing allocated) once the cap is passed.
struct Key<'a>(&'a mut Weigh);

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
        Ok(self.0.add(raw_key_weight(s.len())).then(|| s.to_owned()))
    }

    fn visit_string<E: de::Error>(self, s: String) -> std::result::Result<Self::Value, E> {
        Ok(self.0.add(raw_key_weight(s.len())).then_some(s))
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

struct ElementKeySeed<'a>(&'a mut Weigh);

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
        let building = self.0.add(raw_key_weight(s.len()));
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
        while let Some(key) = map.next_key_seed(ElementKeySeed(&mut *st))? {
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
                    let mut local = Weigh::new(room);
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
                    let v = map.next_value_seed(Build(&mut *st))?;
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

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<(), A::Error> {
        skip_map(map)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<(), A::Error> {
        let mut log = DropLog::default();
        loop {
            let mut st = Weigh::new(self.cap);
            let mut times = Times::default();
            let seed = ElementSeed {
                st: &mut st,
                times: &mut times,
            };
            let Some(v) = seq.next_element_seed(seed)? else {
                log.finish::<T>(self.out.refused, self.out.dropped);
                return Ok(());
            };
            if !take_element(self.out, &mut log, v, &st, times, self.kept) {
                tracing::warn!(
                    ty = std::any::type_name::<T>(),
                    kept = self.out.items.len(),
                    "answer past its bound of kept bytes"
                );
                return Err(de::Error::custom(KEPT_OVER_TEXT));
            }
        }
    }
}

/// Counts one element read into `out` and keeps its model if it has one,
/// charged to `kept` (the gate's weight, else the weight read); a refused or
/// invalid element costs nothing. `false` when the charge passed the
/// answer's bound (the element is not kept). A refusal by the gate is logged
/// by the gate (debug, lengths only).
fn take_element<T: Record>(
    out: &mut Counted<T>,
    log: &mut DropLog,
    v: Value,
    st: &Weigh,
    times: Times,
    kept: &mut Kept,
) -> bool {
    out.raw_len += 1;
    out.note_times(times.ts, times.updated);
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
            if !kept.charge::<T>(w.map_or(st.used, u64::from)) {
                return false;
            }
            out.items.push(t);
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

/// The slots of one envelope (a tuple of [`Slot`]s).
pub(crate) trait Slots: Send + 'static {
    fn find(&self, key: &str) -> Option<usize>;
    fn reset(&mut self);
    fn read<'de, A: MapAccess<'de>>(
        &mut self,
        i: usize,
        map: &mut A,
        kept: &mut Kept,
    ) -> std::result::Result<(), A::Error>;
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
    pub(crate) found: Option<Counted<T>>,
}

impl<T: Record> ListSlot<T> {
    pub(crate) fn new(key: &'static str, cap: usize) -> Self {
        Self {
            key,
            cap: cap_of(cap),
            found: None,
        }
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
        ListSeed {
            cap: self.cap,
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

/// A whole `Value` under `key`, unbounded (bodies on the 64 MiB and
/// `method.call` paths). Never through [`RestClient::records`]: the streamed
/// path cuts strings past the element cap.
pub(crate) struct ValueSlot {
    key: &'static str,
    pub(crate) found: Option<Value>,
}

impl ValueSlot {
    pub(crate) fn new(key: &'static str) -> Self {
        Self { key, found: None }
    }
}

impl Slot for ValueSlot {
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
        self.found = Some(serde::Deserialize::deserialize(d)?);
        Ok(())
    }
}

/// A string under `key` (`None` for any other value, consumed unbuilt).
/// Never through [`RestClient::records`]: the streamed path cuts strings
/// past the element cap.
struct TextSlot {
    key: &'static str,
    found: Option<String>,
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

/// The slots of a parsed record response and its envelope's scalars.
pub(crate) struct Parsed<S> {
    pub(crate) slots: S,
    pub(crate) scalars: Scalars,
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
        Ok(()) => Ok(Parsed { slots, scalars }),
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
    let parsed = parse_slice(text, slots, kept_cap).map_err(|e| match e {
        ParseError::TooLarge => Error::BodyTooLarge,
        ParseError::Json(e) => invalid_json(&e, body.len(), looks_like_html(body)),
    })?;
    if parsed.scalars.failed() {
        return Err(Error::from_response(status, reset, body));
    }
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

/// Streamed parses of this process: `(started, still running)`. For tests
/// of cancellation only.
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
/// not checked). `max` is at least every weight cap of the reader, so the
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
/// takes no more (it ended) or reading fails. Returning drops the response
/// and the channel.
async fn pump(mut resp: reqwest::Response, tx: mpsc::Sender<Bytes>) -> reqwest::Result<()> {
    while let Some(chunk) = resp.chunk().await? {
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
/// time limit, which also bounds a parse slower than the network. `cap` is
/// the slots' element cap: the [`Guard`] cuts no string a cap would keep.
/// `kept_cap` is the answer's bound of kept bytes.
#[allow(clippy::too_many_arguments)]
async fn streamed<S: Slots>(
    resp: reqwest::Response,
    head: Vec<u8>,
    slots: S,
    status: u16,
    reset: Option<i64>,
    cap: usize,
    kept_cap: usize,
    deadline: tokio::time::Instant,
) -> Result<Parsed<S>> {
    let html = looks_like_html(&head);
    let (tx, rx) = mpsc::channel(STREAM_CHUNKS);
    let mut reader = ChunkReader {
        cur: Bytes::from(head),
        rx,
        read: 0,
        guard: Guard::new(cap.max(SCALAR_WEIGHT_MAX as usize)),
    };
    let mut parse = tokio::task::spawn_blocking(move || {
        let _running = Running::enter();
        let buffered = io::BufReader::with_capacity(STREAM_BUFFER, &mut reader);
        let parsed = parse_reader(buffered, slots, kept_cap);
        (parsed, reader.read)
    });
    let pump = pump(resp, tx);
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
    let parsed = parsed.map_err(|e| match e {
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
    Ok(parsed)
}

impl RestClient {
    /// The weight cap of one element ([`super::RestConfig::element_weight_cap`]).
    pub(crate) fn element_cap(&self) -> usize {
        self.config().element_weight_cap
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
        let deadline = tokio::time::Instant::now() + self.config().api_timeout.min(FAR_FUTURE);
        let kept_cap = self.config().answer_kept_cap;
        let (mut resp, status, reset) = self.respond(rb).await?;
        let mut head = Vec::new();
        while head.len() <= PARSE_IN_PLACE_MAX {
            match resp.chunk().await? {
                Some(chunk) => head.extend_from_slice(&chunk),
                None => return finish_in_place(&head, slots, status, reset, kept_cap),
            }
        }
        let cap = self.element_cap();
        streamed(resp, head, slots, status, reset, cap, kept_cap, deadline).await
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
    /// read to [`METHOD_BODY_MAX`] and its DDP frame (a JSON string inside
    /// the body) parsed once, its `result` into `result`. Errors as before:
    /// a frame's `error` is a method error; a body without a frame is the
    /// error its status and body make; lists of `result` that keep more than
    /// [`super::RestConfig::answer_kept_cap`] bytes are
    /// [`Error::BodyTooLarge`].
    pub(crate) async fn method_call_into<R: Slot>(
        &self,
        name: &str,
        params: Value,
        anonymous: bool,
        result: R,
    ) -> Result<R> {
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
        let url = self.server().api(&format!(
            "{endpoint}/{}",
            crate::server_url::encode_segment(name)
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
            read_capped(resp, METHOD_BODY_MAX).await?
        } else {
            error_body(resp).await?
        };
        // The DDP frame is stringified into `message`; a body without it is
        // an HTTP error. A 2xx frame that is not a JSON object is an invalid
        // answer whose error quotes nothing of it.
        let kept_cap = self.config().answer_kept_cap;
        let text = parse_slice(
            &bytes,
            (TextSlot {
                key: "message",
                found: None,
            },),
            kept_cap,
        )
        .ok()
        .and_then(|p| p.slots.0.found);
        let Some(text) = text else {
            return Err(Error::from_response(
                if ok_status { 500 } else { status },
                None,
                &bytes,
            ));
        };
        let parsed = parse_slice(text.as_bytes(), (ValueSlot::new("error"), result), kept_cap);
        let (error, result) = match parsed {
            Ok(p) if p.scalars.object => p.slots,
            Ok(_) if ok_status => return Err(not_an_object()),
            Err(ParseError::TooLarge) => return Err(Error::BodyTooLarge),
            Err(ParseError::Json(e)) if ok_status => {
                return Err(invalid_json(&e, text.len(), false));
            }
            _ => return Err(Error::from_response(status, None, &bytes)),
        };
        if let Some(err) = error.found {
            let me: MethodError = serde_json::from_value(err).unwrap_or_default();
            return Err(Error::from_method_error(me));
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

    /// The weight counted while reading is the weight of the built value.
    #[test]
    fn counted_weight_is_the_bound_weight() {
        let v = json!({
            "_id": "a", "n": [1, -2, 3.5, null, true, "xyz"],
            "o": {"k": {"deep": ["s", {"x": ""}]}}, "e": {}, "a": []
        });
        let (out, st) = build(&v, u64::MAX);
        assert_eq!(out, v);
        assert!(!st.over);
        assert_eq!(st.used, crate::bound::value_weight(&v));
    }

    #[test]
    fn past_the_cap_nothing_is_kept() {
        let v = json!({"a": "x".repeat(1000), "b": [1, 2, 3]});
        let w = crate::bound::value_weight(&v);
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
