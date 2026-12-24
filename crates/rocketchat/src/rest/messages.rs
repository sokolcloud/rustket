//! Messages, threads, reactions, pins, stars, search.

use std::collections::HashSet;

use serde_json::{Value, json};

use reqwest::Method;

use super::record::{self, HistoryFound, HistoryResult, ListSlot, NestedSlot};
use super::{Query, RestClient};
use crate::RcDate;
use crate::error::Result;
use crate::models::{
    History, Message, OutgoingMessage, Paginated, ReadReceipt, SearchProvider, SyncMessages,
};

/// Options of [`RestClient::load_history_with`].
#[derive(Debug, Clone)]
pub struct HistoryOptions {
    /// Load messages with `ts <= before` (`None` = newest). Inclusive, so pass the
    /// oldest loaded `ts` and drop already-known `_id`s from the result.
    pub before: Option<RcDate>,
    pub limit: u32,
    /// The subscription's `ls`, so the server reports `firstUnread`/`unreadNotLoaded`.
    pub last_seen: Option<RcDate>,
    /// Include thread replies that were not also sent to the room (`tshow`).
    /// Default `false`, like the web client's main timeline (user preference
    /// `showThreadsInMainChannel`, default off); replies carry `tmid`.
    pub show_thread_messages: bool,
}

impl Default for HistoryOptions {
    fn default() -> Self {
        Self {
            before: None,
            limit: 50,
            last_seen: None,
            show_thread_messages: false,
        }
    }
}

impl RestClient {
    /// Room history, newest first, with unread info. Works for every room type.
    /// `before` is inclusive: dedup the boundary message(s) by `_id`.
    pub async fn load_history(
        &self,
        rid: &str,
        before: Option<RcDate>,
        limit: u32,
        last_seen: Option<RcDate>,
    ) -> Result<History> {
        self.load_history_with(
            rid,
            &HistoryOptions {
                before,
                limit,
                last_seen,
                ..Default::default()
            },
        )
        .await
    }

    /// Uses `GET rooms.history` (8.9+); servers without it get the `loadHistory`
    /// method, which 9.0 removed.
    pub async fn load_history_with(&self, rid: &str, opts: &HistoryOptions) -> Result<History> {
        // Both bounds are exclusive on the server; +1 ms makes `before` inclusive so
        // messages sharing the boundary timestamp are not skipped.
        let end = opts
            .before
            .and_then(|d| RcDate::from_millis(d.timestamp_millis() + 1));
        let q = Query::new()
            .push("roomId", rid)
            .push("count", opts.limit.max(1))
            .push("showThreadMessages", opts.show_thread_messages)
            .opt("previous", end.map(|d| d.timestamp_millis()))
            .opt("lastSeen", opts.last_seen.map(|d| d.to_iso()));
        let url = self.server().api(&q.apply("rooms.history"));
        let rb = self.request(Method::GET, &url, None);
        match self
            .records(rb, record::history_slots(self.element_cap()))
            .await
        {
            // `History` came from an object only (`null` or a string was an
            // invalid type), never an empty page.
            Ok(p) if !p.scalars.object => return Err(record::not_an_object()),
            Ok(p) => return Ok(record::history_from(p.slots, &p.scalars)),
            // A missing route is a plain-text 404; a missing room is a JSON API error.
            Err(crate::Error::Status { status: 404, .. }) => {}
            Err(e) => return Err(e),
        }
        let params = json!([
            rid,
            end.map(|d| d.ddp()),
            opts.limit,
            opts.last_seen.map(|d| d.ddp()),
            opts.show_thread_messages,
        ]);
        let result = HistoryResult::new(self.element_cap());
        let result = self
            .method_call_into(
                "loadHistory",
                params,
                false,
                record::METHOD_BODY_MAX,
                self.config().answer_kept_cap,
                result,
            )
            .await?;
        match result.found {
            HistoryFound::Null => Ok(History::default()),
            // `false`: room not found or no access.
            HistoryFound::False => Err(crate::Error::Api {
                status: 200,
                error: Some("loadHistory returned false".into()),
                error_type: Some("error-not-allowed".into()),
                message: Some("room not found or not allowed".into()),
                details: None,
            }),
            HistoryFound::Object(h) => Ok(h),
            HistoryFound::Other => Err(record::not_an_object()),
        }
    }

    /// Messages updated/deleted since `last_update` (delta sync after reconnect).
    pub async fn chat_sync_messages(&self, rid: &str, last_update: RcDate) -> Result<SyncMessages> {
        let q = Query::new()
            .push("roomId", rid)
            .push("lastUpdate", last_update.to_iso());
        let url = self.server().api(&q.apply("chat.syncMessages"));
        let rb = self.request(Method::GET, &url, None);
        let p = self
            .records(rb, record::sync_slots(self.element_cap()))
            .await?;
        record::sync_from(p.slots)
    }

    /// `chat.sendMessage`; set `message.id` to match the realtime echo.
    pub async fn send_message(&self, message: &OutgoingMessage) -> Result<Message> {
        self.post_one(
            "chat.sendMessage",
            &json!({ "message": message }),
            "message",
        )
        .await
    }

    pub async fn update_message(&self, rid: &str, msg_id: &str, text: &str) -> Result<Message> {
        self.post_one(
            "chat.update",
            &json!({ "roomId": rid, "msgId": msg_id, "text": text }),
            "message",
        )
        .await
    }

    pub async fn delete_message(&self, rid: &str, msg_id: &str) -> Result<()> {
        self.post_ok("chat.delete", &json!({ "roomId": rid, "msgId": msg_id }))
            .await
    }

    /// Toggle (`should_react = None`) or set a reaction; `emoji` like `:thumbsup:`.
    pub async fn react(&self, msg_id: &str, emoji: &str, should_react: Option<bool>) -> Result<()> {
        let mut body = json!({ "messageId": msg_id, "emoji": emoji });
        if let Some(s) = should_react {
            body["shouldReact"] = Value::Bool(s);
        }
        self.post_ok("chat.react", &body).await
    }

    /// Pin a message; returns the `message_pinned` system message.
    pub async fn pin_message(&self, msg_id: &str) -> Result<Message> {
        self.post_one(
            "chat.pinMessage",
            &json!({ "messageId": msg_id }),
            "message",
        )
        .await
    }

    pub async fn unpin_message(&self, msg_id: &str) -> Result<()> {
        self.post_ok("chat.unPinMessage", &json!({ "messageId": msg_id }))
            .await
    }

    pub async fn star_message(&self, msg_id: &str) -> Result<()> {
        self.post_ok("chat.starMessage", &json!({ "messageId": msg_id }))
            .await
    }

    pub async fn unstar_message(&self, msg_id: &str) -> Result<()> {
        self.post_ok("chat.unStarMessage", &json!({ "messageId": msg_id }))
            .await
    }

    pub async fn get_message(&self, msg_id: &str) -> Result<Message> {
        self.get_one(
            "chat.getMessage",
            &Query::new().push("msgId", msg_id),
            "message",
        )
        .await
    }

    /// A page of `count` messages under `key` of `endpoint`, whose answer
    /// tells the list's `total`. An answer that would keep too much is asked
    /// again with half the count, down to 1, as [`HistoryCursor::next_page`]
    /// does: a page may be shorter than asked, and [`Paginated::has_more`]
    /// says whether more follow it.
    async fn message_page(
        &self,
        endpoint: &str,
        key: &'static str,
        offset: u64,
        mut count: u64,
        query: impl Fn(Query) -> Query,
    ) -> Result<Paginated<Message>> {
        loop {
            let q = query(Query::new())
                .push("offset", offset)
                .push("count", count);
            match self.get_list(endpoint, &q, key).await {
                Err(crate::Error::BodyTooLarge) if count > 1 => count /= 2,
                r => return r,
            }
        }
    }

    /// Replies of a thread (oldest first). Its offsets do not pair with
    /// `rustket-core`'s `begin_load_thread`, which counts from the newest
    /// reply: use [`Self::thread_messages_latest`] for that.
    pub async fn thread_messages(
        &self,
        tmid: &str,
        offset: u64,
        count: u64,
    ) -> Result<Paginated<Message>> {
        self.message_page("chat.getThreadMessages", "messages", offset, count, |q| {
            q.push("tmid", tmid).push("sort", r#"{"ts":1}"#)
        })
        .await
    }

    /// Replies of a thread, newest first (`offset` counts from the newest
    /// reply), like the web client's thread view.
    pub async fn thread_messages_latest(
        &self,
        tmid: &str,
        offset: u64,
        count: u64,
    ) -> Result<Paginated<Message>> {
        self.message_page("chat.getThreadMessages", "messages", offset, count, |q| {
            q.push("tmid", tmid).push("sort", r#"{"ts":-1}"#)
        })
        .await
    }

    /// Marks thread `tmid` read for the current user (the subscription's
    /// `tunread` loses it).
    pub async fn read_thread(&self, tmid: &str) -> Result<()> {
        self.post_ok("chat.readThread", &json!({ "tmid": tmid }))
            .await
    }

    /// Thread parents of a room; `kind` is `all`, `following` or `unread`.
    pub async fn threads_list(
        &self,
        rid: &str,
        kind: Option<&str>,
        text: Option<&str>,
        offset: u64,
        count: u64,
    ) -> Result<Paginated<Message>> {
        self.message_page("chat.getThreadsList", "threads", offset, count, |q| {
            q.push("rid", rid).opt("type", kind).opt("text", text)
        })
        .await
    }

    pub async fn follow_message(&self, msg_id: &str) -> Result<()> {
        self.post_ok("chat.followMessage", &json!({ "mid": msg_id }))
            .await
    }

    pub async fn unfollow_message(&self, msg_id: &str) -> Result<()> {
        self.post_ok("chat.unfollowMessage", &json!({ "mid": msg_id }))
            .await
    }

    /// Full-text search in a room. An invalid or refused message is left
    /// out; the others are returned.
    pub async fn search_messages(
        &self,
        rid: &str,
        text: &str,
        offset: u64,
        count: u64,
    ) -> Result<Vec<Message>> {
        Ok(self
            .search_messages_page(rid, text, offset, count)
            .await?
            .items)
    }

    /// [`Self::search_messages`] with the page's counts (`raw_len`,
    /// `refused`, `dropped`), for a caller that pages by offset.
    /// `chat.search` sends no `total`.
    pub async fn search_messages_page(
        &self,
        rid: &str,
        text: &str,
        offset: u64,
        count: u64,
    ) -> Result<Paginated<Message>> {
        let q = Query::new()
            .push("roomId", rid)
            .push("searchText", text)
            .push("offset", offset)
            .push("count", count);
        self.get_list("chat.search", &q, "messages").await
    }

    /// The active search provider (`rocketchatSearch.getProvider` over
    /// `method.call`); `None` when the server has none active.
    pub async fn search_provider(&self) -> Result<Option<SearchProvider>> {
        let v: Value = self
            .method_call("rocketchatSearch.getProvider", json!([]))
            .await?;
        if v.is_null() {
            return Ok(None);
        }
        Ok(Some(serde_json::from_value(v)?))
    }

    /// Search through the active provider (`rocketchatSearch.search`): in
    /// room `rid`, or (`rid: None`) in every room of the user, which the
    /// default provider only answers with `GlobalSearchEnabled` (else no
    /// docs). The default provider takes a `limit` and no offset; results
    /// are newest first. Rate limited like any DDP method (by default 10
    /// per 10 s per connection), unlike `chat.search`, which has the REST
    /// default of 10 a minute.
    pub async fn provider_search(
        &self,
        text: &str,
        rid: Option<&str>,
        limit: u32,
    ) -> Result<Vec<Message>> {
        let context = json!({ "rid": rid.unwrap_or_default() });
        let payload = json!({ "searchAll": rid.is_none(), "limit": limit.max(1) });
        // `result` is `{message: {docs: [...]}}` (`SearchResult`); a missing
        // `message` or one that is not an object has no docs.
        let docs = NestedSlot::new(
            "message",
            (ListSlot::<Message>::new("docs", self.element_cap()),),
        );
        let result = NestedSlot::new("result", (docs,));
        let result = self
            .method_call_into(
                "rocketchatSearch.search",
                json!([text, context, payload]),
                false,
                record::METHOD_BODY_MAX,
                self.config().answer_kept_cap,
                result,
            )
            .await?;
        if result.found != record::Found::Object {
            // `null`, a missing `result` or any other value: not a `SearchResult`.
            return Err(record::not_an_object());
        }
        let (message,) = result.inner;
        let (docs,) = message.inner;
        Ok(docs.or_empty().items)
    }

    async fn room_message_list(
        &self,
        endpoint: &str,
        rid: &str,
        offset: u64,
        count: u64,
    ) -> Result<Paginated<Message>> {
        self.message_page(endpoint, "messages", offset, count, |q| {
            q.push("roomId", rid)
        })
        .await
    }

    pub async fn get_pinned(
        &self,
        rid: &str,
        offset: u64,
        count: u64,
    ) -> Result<Paginated<Message>> {
        self.room_message_list("chat.getPinnedMessages", rid, offset, count)
            .await
    }

    pub async fn get_starred(
        &self,
        rid: &str,
        offset: u64,
        count: u64,
    ) -> Result<Paginated<Message>> {
        self.room_message_list("chat.getStarredMessages", rid, offset, count)
            .await
    }

    pub async fn get_mentioned(
        &self,
        rid: &str,
        offset: u64,
        count: u64,
    ) -> Result<Paginated<Message>> {
        self.room_message_list("chat.getMentionedMessages", rid, offset, count)
            .await
    }

    /// Readers of message `message_id` (`chat.getMessageReadReceipts`, licensed module
    /// `message-read-receipt`). Unsorted, not paged; invalid elements are skipped.
    pub async fn message_read_receipts(&self, message_id: &str) -> Result<Vec<ReadReceipt>> {
        // The server's schema rejects any parameter but `messageId`.
        let q = Query::new().push("messageId", message_id);
        Ok(self
            .get_list("chat.getMessageReadReceipts", &q, "receipts")
            .await?
            .items)
    }
}

/// Pages backwards through a room's history without skipping or repeating messages.
///
/// `loadHistory` takes a timestamp cursor, so messages sharing the boundary
/// millisecond need care: the cursor asks inclusively, drops known `_id`s, decides
/// the end on the raw page length (invalid messages are skipped by the parser), and
/// if a whole page shares one millisecond it doubles the limit (up to `max_limit`)
/// before stepping past that millisecond as a last resort. The next page starts at
/// the oldest `ts` the server sent ([`History::raw_oldest_ts`]), so a page of
/// messages the client refused still moves the cursor.
#[derive(Debug, Clone)]
pub struct HistoryCursor {
    rid: String,
    limit: u32,
    max_limit: u32,
    before: Option<RcDate>,
    seen: HashSet<String>,
    done: bool,
    show_thread_messages: bool,
    last_raw_newest_updated: Option<RcDate>,
}

/// The server's default page cap (`API_Upper_Count_Limit`), which every
/// `rooms.history` answer is clamped to.
const ROOMS_HISTORY_COUNT_MAX: usize = 100;

impl HistoryCursor {
    /// Starts at the newest message.
    pub fn new(rid: impl Into<String>, limit: u32) -> Self {
        let limit = limit.max(1);
        Self {
            rid: rid.into(),
            limit,
            max_limit: limit.saturating_mul(8).max(400),
            before: None,
            seen: HashSet::new(),
            done: false,
            show_thread_messages: false,
            last_raw_newest_updated: None,
        }
    }

    /// Also page through thread replies (see [`HistoryOptions::show_thread_messages`]).
    pub fn with_thread_messages(mut self, show: bool) -> Self {
        self.show_thread_messages = show;
        self
    }

    /// Continues below already loaded messages (`before` = oldest known `ts`).
    pub fn resume(
        rid: impl Into<String>,
        limit: u32,
        before: RcDate,
        known_ids: impl IntoIterator<Item = String>,
    ) -> Self {
        let mut c = Self::new(rid, limit);
        c.before = Some(before);
        c.seen.extend(known_ids);
        c
    }

    /// No older messages are left.
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// The newest `_updatedAt` of every message the last [`Self::next_page`]
    /// read, refused and dropped ones included.
    pub fn last_raw_newest_updated(&self) -> Option<RcDate> {
        self.last_raw_newest_updated
    }

    /// The next batch of older, not yet returned messages (newest first). An empty
    /// result means the start of the room was reached.
    pub async fn next_page(&mut self, rest: &RestClient) -> Result<Vec<Message>> {
        let mut limit = self.limit;
        // Lowered when a `loadHistory` answer is too large; doubling never
        // passes it again in this call.
        let mut ceiling = self.max_limit;
        self.last_raw_newest_updated = None;
        while !self.done {
            let page = rest
                .load_history_with(
                    &self.rid,
                    &HistoryOptions {
                        before: self.before,
                        limit,
                        last_seen: None,
                        show_thread_messages: self.show_thread_messages,
                    },
                )
                .await;
            let page = match page {
                // The answer kept too much (both paths) or its body was too
                // long (`loadHistory`): a smaller page fits (at 1 it always
                // does for a real server).
                Err(crate::Error::BodyTooLarge) if limit > 1 => {
                    limit /= 2;
                    ceiling = limit;
                    continue;
                }
                r => r?,
            };
            self.last_raw_newest_updated =
                self.last_raw_newest_updated.max(page.raw_newest_updated);
            // The server clamps every `rooms.history` page to its
            // `API_Upper_Count_Limit` (100 by default): a page of that many
            // is full too, or a doubled request would read as the start of
            // the room.
            let full = page.raw_len >= (limit as usize).min(ROOMS_HISTORY_COUNT_MAX);
            // The raw oldest covers every message sent; a kept `ts` it does
            // not cover (a bare number) still counts.
            let kept_oldest = page.messages.iter().filter_map(|m| m.ts).min();
            let oldest = match (page.raw_oldest_ts, kept_oldest) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let moved = oldest.is_some_and(|o| self.before.is_none_or(|b| o < b));
            let new: Vec<Message> = page
                .messages
                .into_iter()
                .filter(|m| self.seen.insert(m.id.clone()))
                .collect();
            if !full {
                self.done = true;
            }
            if !new.is_empty() {
                if oldest.is_some() {
                    self.before = oldest;
                }
                return Ok(new);
            }
            if self.done {
                break;
            }
            if moved {
                // Nothing new but older messages were sent (refused or
                // already known): go on below them.
                self.before = oldest;
                limit = self.limit.min(ceiling);
                continue;
            }
            if limit < ceiling {
                limit = limit.saturating_mul(2).min(ceiling);
                continue;
            }
            // More than `max_limit` messages in one millisecond: step past it.
            let Some(b) = self.before else {
                self.done = true;
                break;
            };
            tracing::warn!(rid = %self.rid, at = %b, "history: too many messages in one millisecond, skipping past it");
            self.before = RcDate::from_millis(b.timestamp_millis() - 1);
            limit = self.limit.min(ceiling);
        }
        Ok(Vec::new())
    }
}
