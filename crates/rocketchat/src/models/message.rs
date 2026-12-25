use std::collections::BTreeMap;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::md::Root;
use super::{UserRef, lenient, null_default};
use crate::RcDate;
use crate::bound::{self, Bounded, Marks as _, MessageMarks};

/// IMessage.
///
/// Every `Message` built from JSON passes the gate (`bound::MESSAGE`, design
/// §3.3): `Deserialize` walks the value under the profile, so nested and
/// generic contexts are bounded too; the transport and the pump call
/// [`bound::from_value`] / [`bound::from_ref`] directly. The derived code is
/// kept through `remote = "Self"`: the inherent `Message::deserialize` and
/// `Message::serialize` are that derived code, without the gate. Never call
/// `Message::deserialize` on network or cached data; use `serde_json` or
/// `bound::from_value` / `from_ref` / `from_cache`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(remote = "Self", default, rename_all = "camelCase")]
pub struct Message {
    #[serde(rename = "_id")]
    pub id: String,
    pub rid: String,
    #[serde(deserialize_with = "null_default")]
    pub msg: String,
    #[serde(deserialize_with = "lenient::opt")]
    pub ts: Option<RcDate>,
    #[serde(deserialize_with = "lenient::or_default")]
    pub u: UserRef,
    /// System message type (`uj`, `ul`, `r`, `room_changed_topic`, `discussion-created`, …).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::md::opt_root"
    )]
    pub md: Option<Root>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt_vec"
    )]
    pub attachments: Option<Vec<MessageAttachment>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub file: Option<FileInfo>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt_vec"
    )]
    pub files: Option<Vec<FileInfo>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt_map"
    )]
    pub reactions: Option<BTreeMap<String, Reaction>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt_vec"
    )]
    pub mentions: Option<Vec<Mention>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt_vec"
    )]
    pub channels: Option<Vec<ChannelRef>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt_vec"
    )]
    pub urls: Option<Vec<MessageUrl>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tmid: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub tshow: Option<bool>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub tcount: Option<u64>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub tlm: Option<RcDate>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt_vec"
    )]
    pub replies: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drid: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub dcount: Option<u64>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub dlm: Option<RcDate>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub pinned: Option<bool>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub pinned_at: Option<RcDate>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub pinned_by: Option<UserRef>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt_vec"
    )]
    pub starred: Option<Vec<IdRef>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub edited_at: Option<RcDate>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub edited_by: Option<UserRef>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub groupable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot: Option<Value>,
    /// UIKit blocks (rendered in a later phase).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocks: Option<Value>,
    /// `pending` / `done` for encrypted messages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub e2e: Option<String>,
    /// Encrypted payload (`{algorithm, ciphertext, iv?, kid?}`); see
    /// [`Message::encrypted_content`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Value>,
    /// Plaintext mentions of an encrypted message (sent by the client).
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub e2e_mentions: Option<crate::e2e::E2eMentions>,
    #[serde(rename = "_hidden", skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(
        rename = "_updatedAt",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub updated_at: Option<RcDate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_fields: Option<Value>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub unread: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temp: Option<bool>,
    // Omnichannel (docs/omnichannel.md §18).
    /// Visitor token: present on messages sent by an omnichannel visitor.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub token: Option<String>,
    /// `livechat_transfer_history`.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub transfer_data: Option<super::TransferData>,
    /// `omnichannel_placed_chat_on_hold` / `omnichannel_on_hold_chat_resumed`.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub comment: Option<String>,
    /// `livechat-close`.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub transcript_requested: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority_data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sla_data: Option<Value>,
    /// `livechat_navigation_history`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub navigation: Option<Value>,
    /// `livechat_transcript_history`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_data: Option<Value>,
    /// What the gate cut (design §3.3.7). Stored under `_rustketBounded` in
    /// the cache only when not empty, so an ordinary message's JSON does not
    /// change; never read by the derived code (the gate sets it, and only
    /// `bound::from_cache` reads stored marks back).
    #[serde(
        rename = "_rustketBounded",
        skip_serializing_if = "MessageMarks::is_empty",
        skip_deserializing
    )]
    pub bounded: MessageMarks,
    /// Weight of the walked record (design §3.3.3); set by the gate and
    /// recomputed on every parse, cache read-back included.
    #[serde(skip)]
    pub weight: u32,
}

/// Field by field, without `weight`: it measures the JSON the message was
/// read from (a DDP `{"$date": …}` weighs more than the ISO string of the
/// same time), not the message. The destructuring names every field, so a
/// new one cannot be left out.
impl PartialEq for Message {
    fn eq(&self, o: &Self) -> bool {
        let Self {
            id,
            rid,
            msg,
            ts,
            u,
            t,
            md,
            attachments,
            file,
            files,
            reactions,
            mentions,
            channels,
            urls,
            tmid,
            tshow,
            tcount,
            tlm,
            replies,
            drid,
            dcount,
            dlm,
            pinned,
            pinned_at,
            pinned_by,
            starred,
            edited_at,
            edited_by,
            groupable,
            alias,
            avatar,
            emoji,
            bot,
            blocks,
            e2e,
            content,
            e2e_mentions,
            hidden,
            updated_at,
            role,
            custom_fields,
            unread,
            temp,
            token,
            transfer_data,
            comment,
            transcript_requested,
            priority_data,
            sla_data,
            navigation,
            request_data,
            bounded,
            weight: _,
        } = self;
        *id == o.id
            && *rid == o.rid
            && *msg == o.msg
            && *ts == o.ts
            && *u == o.u
            && *t == o.t
            && *md == o.md
            && *attachments == o.attachments
            && *file == o.file
            && *files == o.files
            && *reactions == o.reactions
            && *mentions == o.mentions
            && *channels == o.channels
            && *urls == o.urls
            && *tmid == o.tmid
            && *tshow == o.tshow
            && *tcount == o.tcount
            && *tlm == o.tlm
            && *replies == o.replies
            && *drid == o.drid
            && *dcount == o.dcount
            && *dlm == o.dlm
            && *pinned == o.pinned
            && *pinned_at == o.pinned_at
            && *pinned_by == o.pinned_by
            && *starred == o.starred
            && *edited_at == o.edited_at
            && *edited_by == o.edited_by
            && *groupable == o.groupable
            && *alias == o.alias
            && *avatar == o.avatar
            && *emoji == o.emoji
            && *bot == o.bot
            && *blocks == o.blocks
            && *e2e == o.e2e
            && *content == o.content
            && *e2e_mentions == o.e2e_mentions
            && *hidden == o.hidden
            && *updated_at == o.updated_at
            && *role == o.role
            && *custom_fields == o.custom_fields
            && *unread == o.unread
            && *temp == o.temp
            && *token == o.token
            && *transfer_data == o.transfer_data
            && *comment == o.comment
            && *transcript_requested == o.transcript_requested
            && *priority_data == o.priority_data
            && *sla_data == o.sla_data
            && *navigation == o.navigation
            && *request_data == o.request_data
            && *bounded == o.bounded
    }
}

impl Message {
    /// What a kept copy of this message is charged in a collection measured
    /// in bytes: the struct and its gate weight, which approximates the
    /// model's heap (a message built in code weighs 0 and is charged one
    /// value). The weight is not recomputed when a stored copy is changed in
    /// place (a decrypted text is at most the ciphertext it replaces).
    pub fn held_bytes(&self) -> u64 {
        std::mem::size_of::<Self>() as u64 + u64::from(self.weight).max(bound::VALUE_COST as u64)
    }
}

impl Bounded for Message {
    type Marks = MessageMarks;

    /// The derived code on the walked value (`Self::deserialize` here is the
    /// inherent one of `remote = "Self"`), then the marks and the weight.
    fn from_walked(value: Value, marks: MessageMarks, weight: u32) -> serde_json::Result<Self> {
        let mut m = Self::deserialize(value)?;
        m.bounded = marks;
        m.weight = weight;
        Ok(m)
    }
}

/// The gate under `MESSAGE`, for nested and generic contexts. Its errors are
/// the fixed texts of [`bound::GateError::fixed_text`]: a refusal is told
/// apart by [`bound::is_refusal`].
impl<'de> Deserialize<'de> for Message {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        bound::from_value::<Self>(v, &bound::MESSAGE).map_err(|e| D::Error::custom(e.fixed_text()))
    }
}

/// The derived serializer (`_rustketBounded` only when there are marks).
impl Serialize for Message {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, s)
    }
}

impl Message {
    pub fn is_system(&self) -> bool {
        self.t
            .as_deref()
            .is_some_and(|t| !t.is_empty() && t != "e2e")
    }

    pub fn is_thread_reply(&self) -> bool {
        self.tmid.is_some()
    }

    pub fn is_edited(&self) -> bool {
        self.edited_at.is_some() && self.t.as_deref() != Some("rm")
    }

    pub fn is_encrypted(&self) -> bool {
        self.t.as_deref() == Some("e2e") || self.content.is_some()
    }

    /// The decoded encrypted part of an `e2e` message: `content`, else a legacy
    /// v1 ciphertext in `msg`. `None` for other messages and for an `e2e`
    /// message with neither (e.g. an upload confirmed without content).
    pub fn encrypted_content(&self) -> Option<crate::e2e::Result<crate::e2e::EncryptedContent>> {
        if self.t.as_deref() != Some("e2e") {
            return None;
        }
        crate::e2e::EncryptedContent::from_message(self.content.as_ref(), &self.msg)
    }

    pub fn is_starred_by(&self, user_id: &str) -> bool {
        self.starred
            .as_ref()
            .is_some_and(|s| s.iter().any(|r| r.id == user_id))
    }

    /// Text to show when the message has no usable `md`.
    pub fn plain_text(&self) -> String {
        match &self.md {
            Some(md) if !md.is_empty() => super::md::to_plain_text(md),
            _ => self.msg.clone(),
        }
    }

    /// The first `max_chars` characters of [`Message::plain_text`], read
    /// only as far as they go.
    pub fn plain_text_prefix(&self, max_chars: usize) -> String {
        match &self.md {
            Some(md) if !md.is_empty() => super::md::to_plain_text_prefix(md, max_chars),
            _ => match self.msg.char_indices().nth(max_chars) {
                Some((cut, _)) => self.msg[..cut].to_owned(),
                None => self.msg.clone(),
            },
        }
    }

    /// [`Message::plain_text_prefix`] without its quote links (`[ ](address
    /// of a message)`, see [`super::without_quote_links`]) and the white
    /// space character after each: what previews and titles are made of. It
    /// reads no further than that prefix.
    pub fn preview_text(&self, max_chars: usize) -> String {
        match &self.md {
            Some(md) if !md.is_empty() => super::md::to_preview_text(md, max_chars),
            _ => {
                let end = self.msg.char_indices().nth(max_chars);
                let read = end.map_or(self.msg.as_str(), |(cut, _)| &self.msg[..cut]);
                super::without_quote_links(read).into_owned()
            }
        }
    }

    /// [`Message::plain_text_prefix`] without the links of the `md` tree
    /// that `skip` names (by target and label); a message without a usable
    /// tree is its `msg` as there. `names`: the tree's mentioned users as
    /// they are shown.
    pub fn plain_text_prefix_without(
        &self,
        max_chars: usize,
        skip: &super::md::SkipLink<'_>,
        names: Option<&super::md::MentionNames<'_>>,
    ) -> String {
        match &self.md {
            Some(md) if !md.is_empty() => {
                super::md::to_plain_text_prefix_without(md, max_chars, skip, names)
            }
            _ => self.plain_text_prefix(max_chars),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IdRef {
    #[serde(rename = "_id")]
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Reaction {
    pub usernames: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub names: Option<Vec<String>>,
}

/// Entry of `mentions`; `_id` is `all` / `here` for group mentions.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Mention {
    #[serde(rename = "_id")]
    pub id: String,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fname: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelRef {
    #[serde(rename = "_id")]
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fname: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MessageUrl {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// OpenGraph/oEmbed metadata (`pageTitle`, `ogImage`, `description`, …).
    #[serde(deserialize_with = "null_default")]
    pub meta: BTreeMap<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<UrlHeaders>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parsed_url: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignore_parse: Option<bool>,
}

impl MessageUrl {
    pub fn meta_str(&self, key: &str) -> Option<&str> {
        self.meta.get(key).and_then(Value::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UrlHeaders {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_length: Option<String>,
}

/// `file` / `files[]` of an upload message.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FileInfo {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: String,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_group: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Dimensions {
    pub width: u32,
    pub height: u32,
}

/// MessageAttachment: file attachments, quotes (`message_link`), pins, link
/// attachments of integrations, removed files. All fields optional.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MessageAttachment {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// `file`, `removed-file`, … (absent for quotes and integrations).
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_link: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub title_link_download: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pretext: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(
        rename = "descriptionMd",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::md::opt_root"
    )]
    pub description_md: Option<Root>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::md::opt_root"
    )]
    pub md: Option<Root>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub image_dimensions: Option<Dimensions>,
    /// Base64 JPEG thumbnail.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_type: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub image_size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_alt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumb_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_type: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub audio_size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_type: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub video_size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author_icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author_link: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_link: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub ts: Option<RcDate>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt_vec"
    )]
    pub fields: Option<Vec<AttachmentField>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub collapsed: Option<bool>,
    /// Nested attachments (quotes of quotes).
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt_vec"
    )]
    pub attachments: Option<Vec<MessageAttachment>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient::opt"
    )]
    pub size: Option<u64>,
    #[serde(rename = "fileId", skip_serializing_if = "Option::is_none")]
    pub file_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actions: Option<Value>,
    /// E2E file encryption parameters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encryption: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hashes: Option<Value>,
    /// Encrypted content of the pinned message (`message_pinned_e2e`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Value>,
}

impl MessageAttachment {
    pub fn is_quote(&self) -> bool {
        self.message_link.is_some()
    }

    pub fn is_image(&self) -> bool {
        self.image_url.is_some()
    }

    /// Typed `encryption` of a decrypted encrypted-file attachment.
    pub fn e2e_encryption(&self) -> Option<crate::e2e::AttachmentEncryption> {
        serde_json::from_value(self.encryption.clone()?).ok()
    }

    /// `hashes.sha256` of a decrypted encrypted-file attachment.
    pub fn e2e_sha256(&self) -> Option<&str> {
        self.hashes.as_ref()?.get("sha256")?.as_str()
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AttachmentField {
    pub title: String,
    /// String, number or bool.
    pub value: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short: Option<bool>,
}

/// Body of `chat.sendMessage`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingMessage {
    /// Client-generated id (see [`crate::ids::random_id`]) so the echo can be matched.
    #[serde(rename = "_id", skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub rid: String,
    pub msg: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tmid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tshow: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<MessageAttachment>>,
}

impl OutgoingMessage {
    pub fn new(rid: impl Into<String>, msg: impl Into<String>) -> Self {
        Self {
            id: Some(crate::ids::random_id()),
            rid: rid.into(),
            msg: msg.into(),
            ..Default::default()
        }
    }

    pub fn in_thread(mut self, tmid: impl Into<String>, also_send_to_channel: bool) -> Self {
        self.tmid = Some(tmid.into());
        self.tshow = also_send_to_channel.then_some(true);
        self
    }
}
