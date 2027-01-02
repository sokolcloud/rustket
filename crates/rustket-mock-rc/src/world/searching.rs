//! Messages found as Rocket.Chat 8.9.1 finds them: `chat.search`
//! (`api/v1/chat.ts`), the methods `rocketchatSearch.getProvider` and
//! `rocketchatSearch.search` of the default provider (`lib/search`), both by
//! `meteor-methods/messages/messageSearch.ts` and
//! `lib/parseMessageSearchQuery.ts`, and the list of these. Compared with an
//! 8.9.4.
//!
//! A text is read for its operators in the server's order: `from:`,
//! `mention:`, `has:star`, `has:url` and `has:link`, `is:pinned` and
//! `has:pin`, `has:location` and `has:map`, `label:`, `file-desc:`,
//! `file-title:`, `before:`, `after:`, `on:`, `order:` and `sort:`. What is
//! left is a pattern `/…/imxs` or words for the database's text index:
//! whole words of `msg`, any of several, in letters of any size and without
//! their accents, `"a phrase"`, `-without` (up to the next white space); words
//! like "the" are in no index.
//! Replies and system lines are found as others, a removed message never.
//!
//! As there, whatever a phone may expect: neither the name nor the
//! description of a file is found by its words, only by `file-title:` and
//! `file-desc:` (the one of a picture by none); `order:ascending` leaves
//! "ending" among the words; a provider's search of a room that the user may
//! not read, or with a pattern that the database cannot run, is never
//! answered.
//!
//! Left out: the stems of words (there "lantern" finds "lanterns"); a pattern
//! that is more than letters, `.` and `[ab]`, each also with `?`, `*` or `+`, and
//! `(…)` around some of them (the crate has no engine for the rest: such a text
//! is refused, unless the server would not run it either); letters beyond the
//! first plane with an accent, and the joined ones of Hebrew and of Indian
//! scripts, whose signs count for nothing only where they stand by themselves.

use super::lists::{needed, only, paged};
use super::messages::{readable, refused};
use super::query::{BEYOND, Query, Unread};
use super::sending::{came, whole};
use super::*;
use crate::answers::failure;
use crate::mock_rc::method_path;

const PROVIDER: &str = "rocketchatSearch.getProvider";
const SEARCH: &str = "rocketchatSearch.search";
const ROOM: &str = "/api/v1/chat.search";

/// `Search.defaultProvider.PageSize`.
const PAGE_SIZE: usize = 10;

/// The two settings of the search that no client is told of.
#[derive(Clone, Copy, Default)]
pub(super) struct Settings {
    /// `Search.defaultProvider.GlobalSearchEnabled`.
    global: bool,
    /// `Message_AlwaysSearchRegExp`.
    always_pattern: bool,
}

/// The room, if any, that a provider's search asks for.
pub fn searched_room(r: &Request) -> Option<String> {
    let params = &r.method_frame()["params"];
    if params[2]["searchAll"] == true {
        return None;
    }
    let rid = params[1]["rid"].as_str().filter(|rid| !rid.is_empty());
    rid.map(str::to_owned)
}

impl World {
    pub(super) fn route_searching(&self, mock: &MockRc) {
        let world = self.clone();
        mock.route_fn("GET", ROOM, move |r| {
            let mut state = world.lock();
            match state.chat_search(r) {
                Ok(reply) => {
                    state.searched(r);
                    reply
                }
                Err(refusal) => *refusal,
            }
        });
        let world = self.clone();
        mock.route_fn("POST", &method_path(PROVIDER), move |_| {
            Reply::method_result(world.lock().provider())
        });
        let world = self.clone();
        mock.route_fn("POST", &method_path(SEARCH), move |r| {
            let mut state = world.lock();
            let reply = state.provider_search(r);
            if let Some(reply) = reply {
                state.searched(r);
                return reply;
            }
            Reply::hang()
        });
    }

    /// One of the two settings that no client hears of.
    pub fn set_search(&self, key: &str, on: bool) {
        let search = &mut self.lock().search;
        if key == "Message_AlwaysSearchRegExp" {
            search.always_pattern = on;
        } else {
            search.global = on;
        }
    }

    /// `GET /__mock/searches`: every search that came in, in order.
    pub fn searches(&self) -> Value {
        let state = self.lock();
        let all = state.searches.iter().map(|(_, entry)| entry);
        json!({"searches": all.collect::<Vec<_>>()})
    }

    /// Notes one before anything answers it, never its text. One whose body did
    /// not come whole is left out.
    pub fn search_came(&self, r: &Request) {
        if !whole(r) {
            return;
        }
        let asked = |name| r.query_param(name);
        let (what, rid, offset, text) = if r.path == ROOM {
            let offset = asked("offset").and_then(|n| n.parse::<i64>().ok());
            ("chat.search", asked("roomId"), offset, asked("searchText"))
        } else {
            let text = r.method_frame()["params"][0].as_str().map(str::to_owned);
            ("provider", searched_room(r), None, text)
        };
        let length = text.unwrap_or_default().chars().count();
        let entry = json!({"what": what, "rid": rid, "offset": offset.unwrap_or(0),
                           "length": length, "done": false,
                           "atMs": came(r).timestamp_millis()});
        self.lock().searches.push((r.at, entry));
    }
}

impl State {
    fn searched(&mut self, r: &Request) {
        let entry = self.searches.iter_mut().find(|(at, _)| *at == r.at);
        if let Some((_, entry)) = entry {
            entry["done"] = json!(true);
        }
    }

    /// `messageSearch`, in one room or in all of the user's.
    fn messages_like(
        &self,
        text: &str,
        rid: Option<&str>,
        (offset, limit): (usize, usize),
    ) -> Result<Vec<Value>, Unread> {
        let me = &self.people[0].user;
        let hours = self.record["utcOffset"].as_f64().unwrap_or(0.0);
        let always = self.search.always_pattern;
        let query = match Query::new(text, (&me.username, hours), always) {
            Ok(Some(query)) => query,
            Ok(None) | Err(Unread::Broken) => return Ok(vec![]),
            Err(unread) => return Err(unread),
        };
        let rows = self.rows.iter().filter(|row| match rid {
            Some(rid) => row.rid() == rid,
            None => row.sub.is_some(),
        });
        let all = rows.flat_map(|row| &row.messages);
        let mut all: Vec<_> = all.filter_map(|m| query.finds(m, me)).collect();
        all.sort_by_key(|m| m["ts"].as_str().and_then(time));
        if !query.oldest_first {
            all.reverse();
        }
        Ok(all.into_iter().skip(offset).take(limit).collect())
    }

    fn chat_search(&self, r: &Request) -> Result<Reply, Box<Reply>> {
        let (rid, text) = (needed(r, "roomId")?, needed(r, "searchText")?);
        only(r, &["roomId", "searchText"])?;
        for (name, value) in [("roomId", &rid), ("searchText", &text)] {
            if value.is_empty() {
                let what = format!("The required \"{name}\" query param is missing.");
                return Err(refused(&format!("error-{name}-param-not-provided"), &what).into());
            }
        }
        if !self.room(&rid).is_some_and(readable) {
            return Err(Reply::json(400, json!({"success": false})).into());
        }
        let (offset, count) = paged(r);
        let failed = || Box::new(failure(400, "error-while-finding-messages"));
        // Nothing is asked of the database for a text that asks for nothing.
        let all = self.messages_like(&text, Some(&rid), (offset.max(0) as usize, count));
        let all = all.map_err(|unread| match unread {
            Unread::Beyond => failure(400, BEYOND).into(),
            _ => failed(),
        })?;
        if offset < 0 {
            return Err(failed());
        }
        Ok(Reply::json(200, json!({"messages": all, "success": true})))
    }

    fn provider(&self) -> Value {
        let key = self.mock.setting("Search.Provider");
        let key = key.and_then(|key| key.as_str().map(str::to_owned));
        match key.filter(|key| key != "defaultProvider") {
            // Of an older server: nobody asks it here for more than its name.
            Some(key) => json!({"key": key, "settings": {}}),
            None => json!({
                "key": "defaultProvider",
                "description": "You_can_search_using_RegExp_eg",
                "icon": "magnifier",
                "resultTemplate": "DefaultSearchResultTemplate",
                "supportsSuggestions": false,
                "suggestionItemTemplate": "DefaultSuggestionItemTemplate",
                "settings": {"GlobalSearchEnabled": self.search.global, "PageSize": PAGE_SIZE},
            }),
        }
    }

    /// `None`: the server never answers.
    fn provider_search(&self, r: &Request) -> Option<Reply> {
        let params = r.method_frame()["params"].clone();
        let text = params[0].as_str().unwrap_or_default();
        let limit = params[2]["limit"].as_u64().filter(|n| *n > 0);
        let limit = limit.map_or(PAGE_SIZE, |n| usize::try_from(n).unwrap_or(usize::MAX));
        let rid = searched_room(r);
        let found = match &rid {
            Some(rid) if !self.room(rid).is_some_and(readable) => return None,
            None if !self.search.global => Ok(vec![]),
            rid => self.messages_like(text, rid.as_deref(), (0, limit)),
        };
        let docs = match found {
            Ok(docs) => docs,
            Err(Unread::Beyond) => {
                let error = json!({"isClientSafe": true, "error": "mock", "reason": BEYOND,
                                   "errorType": "Meteor.Error"});
                return Some(Reply::method_error(error));
            }
            Err(_) => return None,
        };
        let docs: Vec<_> = docs.iter().map(|m| self.as_result(m)).collect();
        let result = json!({"message": {"docs": docs}});
        Some(Reply::method_result(result))
    }

    /// The message with what `SearchResultValidationService` adds.
    fn as_result(&self, m: &Value) -> Value {
        let mut doc = in_event(m);
        let room = self.room(m["rid"].as_str().unwrap_or_default());
        let about = room.map(|row| json!({"name": row.room["name"], "t": row.room["t"]}));
        merge(
            &mut doc,
            &json!({"user": m["u"]["_id"], "r": about, "username": m["u"]["username"],
                    "valid": true}),
        );
        doc
    }
}
