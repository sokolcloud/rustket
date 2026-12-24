//! Moderation console (docs/admin.md §18).

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::RcDate;
use crate::bound::{self, Bounded, GateError, Marks, Refused, ReportMarks};
use crate::models::{Email, Message, lenient};

/// Room reference inside reports (`bound::REPORT_ROOM`, a part).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ReportRoom {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: Option<String>,
    pub fname: Option<String>,
    pub t: Option<String>,
    #[serde(deserialize_with = "lenient::opt")]
    pub federated: Option<bool>,
}

/// Row of `moderation.reportsByUsers` (tab "Messages"): one per reported
/// author, gated under `bound::REPORTED_MESSAGES_ROW`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", default, rename_all = "camelCase")]
pub struct ReportedMessagesRow {
    pub user_id: String,
    pub username: Option<String>,
    pub name: Option<String>,
    /// Text of the latest reported message.
    pub message: Option<String>,
    pub msg_id: Option<String>,
    #[serde(deserialize_with = "lenient::opt")]
    pub ts: Option<RcDate>,
    pub count: u64,
    #[serde(deserialize_with = "lenient::vec")]
    pub rooms: Vec<ReportRoom>,
    #[serde(deserialize_with = "lenient::vec")]
    pub room_ids: Vec<String>,
    #[serde(deserialize_with = "lenient::opt")]
    pub is_user_deleted: Option<bool>,
}

gated_model!(ReportedMessagesRow, crate::bound::REPORTED_MESSAGES_ROW);

/// A user reference with `emails`/`createdAt` as used in reports, gated
/// under `bound::REPORT_USER` (inside a report or a row its table is
/// `bound::REPORT_USER_ENTRY`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", default, rename_all = "camelCase")]
pub struct ReportUser {
    #[serde(rename = "_id")]
    pub id: String,
    pub username: Option<String>,
    pub name: Option<String>,
    #[serde(deserialize_with = "lenient::vec")]
    pub emails: Vec<Email>,
    #[serde(deserialize_with = "lenient::opt")]
    pub created_at: Option<RcDate>,
}

gated_model!(ReportUser, crate::bound::REPORT_USER);

/// Row of `moderation.userReports` (tab "Users"): gated under
/// `bound::USER_REPORTS_ROW` after [`UserReportsRow::gate`] checked
/// `reportedUser._id` (the row's actions use it). The inherent
/// `UserReportsRow::deserialize` is the derived code.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", default, rename_all = "camelCase")]
pub struct UserReportsRow {
    pub reported_user: ReportUser,
    pub count: u64,
    #[serde(deserialize_with = "lenient::opt")]
    pub ts: Option<RcDate>,
}

impl UserReportsRow {
    /// The gate of a row: refused when `reportedUser._id` is absent, not a
    /// string or over [`bound::MAX_ID`] bytes (the walk of a nested object
    /// would only drop the user and leave a row with an empty id), else
    /// walked under `bound::USER_REPORTS_ROW`.
    pub(crate) fn gate(v: Value) -> Result<Self, GateError> {
        let id = v.get("reportedUser").and_then(|u| u.get("_id"));
        let len = id.and_then(Value::as_str).map(str::len);
        if v.is_object() && !len.is_some_and(|n| n <= bound::MAX_ID) {
            tracing::debug!(len, "user reports row refused");
            return Err(GateError::Refused(Refused {
                field: "reportedUser._id",
                len,
            }));
        }
        bound::from_value(v, &bound::USER_REPORTS_ROW)
    }
}

impl Bounded for UserReportsRow {
    type Marks = ();

    fn from_walked(value: Value, _marks: (), _weight: u32) -> serde_json::Result<Self> {
        Self::deserialize(value)
    }
}

/// The gate ([`UserReportsRow::gate`]) as `Deserialize`.
impl<'de> Deserialize<'de> for UserReportsRow {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        Self::gate(v).map_err(|e| <D::Error as serde::de::Error>::custom(e.fixed_text()))
    }
}

impl Serialize for UserReportsRow {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, s)
    }
}

/// Entry of `moderation.user.reportedMessages`: `_id` is the report id.
/// Gated under `bound::REPORTED_MESSAGE`; the marks of its message reach
/// `message.bounded`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", default)]
pub struct ReportedMessage {
    #[serde(rename = "_id")]
    pub id: String,
    #[serde(deserialize_with = "lenient::opt")]
    pub message: Option<Message>,
    #[serde(deserialize_with = "lenient::opt")]
    pub room: Option<ReportRoom>,
    #[serde(deserialize_with = "lenient::opt")]
    pub ts: Option<RcDate>,
}

impl Bounded for ReportedMessage {
    type Marks = ReportMarks;

    /// The derived code on the walked value; the message's marks move into
    /// `message.bounded` (its own gate saw it already cut).
    fn from_walked(value: Value, marks: ReportMarks, _weight: u32) -> serde_json::Result<Self> {
        let mut r = Self::deserialize(value)?;
        if let Some(m) = r.message.as_mut() {
            m.bounded.merge(&marks.message);
        }
        Ok(r)
    }
}

gated_serde!(ReportedMessage, crate::bound::REPORTED_MESSAGE);

/// `moderation.user.reportedMessages`.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct UserReportedMessages {
    #[serde(deserialize_with = "lenient::opt")]
    pub user: Option<ReportUser>,
    #[serde(deserialize_with = "lenient::vec")]
    pub messages: Vec<ReportedMessage>,
    /// Messages of the answer this client did not keep.
    #[serde(skip)]
    pub refused: u64,
    /// Reports on this page: a message reported twice is listed once.
    pub count: u64,
    pub offset: u64,
    pub total: u64,
}

/// A report (`IModerationReport`): of a message (`message` set) or of a user
/// (`reportedUser` set). Gated under `bound::MODERATION_REPORT`; the marks
/// of its message reach `message.bounded`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", default, rename_all = "camelCase")]
pub struct ModerationReport {
    #[serde(rename = "_id")]
    pub id: String,
    pub description: Option<String>,
    #[serde(deserialize_with = "lenient::opt")]
    pub reported_by: Option<ReportUser>,
    #[serde(deserialize_with = "lenient::opt")]
    pub reported_user: Option<ReportUser>,
    #[serde(deserialize_with = "lenient::opt")]
    pub message: Option<Message>,
    #[serde(deserialize_with = "lenient::opt")]
    pub room: Option<ReportRoom>,
    #[serde(deserialize_with = "lenient::opt")]
    pub ts: Option<RcDate>,
    #[serde(rename = "_hidden", deserialize_with = "lenient::opt")]
    pub hidden: Option<bool>,
    pub moderation_info: Option<Value>,
}

impl Bounded for ModerationReport {
    type Marks = ReportMarks;

    /// As [`ReportedMessage`]'s.
    fn from_walked(value: Value, marks: ReportMarks, _weight: u32) -> serde_json::Result<Self> {
        let mut r = Self::deserialize(value)?;
        if let Some(m) = r.message.as_mut() {
            m.bounded.merge(&marks.message);
        }
        Ok(r)
    }
}

gated_serde!(ModerationReport, crate::bound::MODERATION_REPORT);

/// `moderation.user.reportsByUserId`.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default)]
pub struct UserReportsByUser {
    #[serde(deserialize_with = "lenient::opt")]
    pub user: Option<ReportUser>,
    #[serde(deserialize_with = "lenient::vec")]
    pub reports: Vec<ModerationReport>,
    pub count: u64,
    pub offset: u64,
    pub total: u64,
}
