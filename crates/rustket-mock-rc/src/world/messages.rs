//! The messages of the rooms: the pages of `rooms.history` and the other
//! requests about one room or message (`lib/messages/loadRoomHistory.ts`,
//! `api/v1/chat.ts`, `api/v1/rooms.ts`, `api/v1/subscriptions.ts`), and the
//! controls that edit, delete or react to one, mark a room unread from one on
//! or say who is typing.

use super::changes::{News, drop_quotes, knows_emoji, reacted, texts};
use super::sending::came;
use super::*;
use crate::answers::failure;

/// `API_Upper_Count_Limit`.
pub(super) const MOST: usize = 100;

/// The time and id of a message; the id breaks a tie.
pub(super) fn place(m: &Value) -> Option<(DateTime<Utc>, &str)> {
    Some((m["ts"].as_str().and_then(time)?, m["_id"].as_str()?))
}

/// A parameter; an empty one counts as none, as on the server.
pub(super) fn param(r: &Request, name: &str) -> Option<String> {
    r.query_param(name).filter(|v| !v.is_empty())
}

/// A refusal of the server's that names a kind.
pub(super) fn refused(kind: &str, text: &str) -> Reply {
    let error = format!("{text} [{kind}]");
    Reply::json(
        400,
        json!({"success": false, "error": error, "errorType": kind}),
    )
}

/// The same with the details that the server gives.
pub(super) fn thrown(kind: &str, text: &str, details: Value) -> Reply {
    let error = format!("{text} [{kind}]");
    Reply::json(
        400,
        json!({"success": false, "error": error, "errorType": kind, "details": details}),
    )
}

fn not_allowed() -> Reply {
    refused("error-not-allowed", "Not allowed")
}

/// Whether the user may read the room: a member, or it is a channel.
pub(super) fn readable(row: &Row) -> bool {
    row.sub.is_some() || row.room["t"] == "c"
}

/// The requests.
impl State {
    pub(super) fn room(&self, rid: &str) -> Option<&Row> {
        self.rows.iter().find(|row| row.rid() == rid)
    }

    /// One page, the newest first.
    pub(super) fn rooms_history(&self, r: &Request) -> Reply {
        let invalid = |what: &str| refused("invalid-params", what);
        let Some(rid) = param(r, "roomId") else {
            return invalid("must have required property 'roomId'");
        };
        let count = param(r, "count").map_or(Ok(20), |c| c.parse::<usize>());
        let Some(count) = count.ok().filter(|c| *c > 0) else {
            return invalid("must be a count of messages");
        };
        let last_seen = param(r, "lastSeen").map(|at| time(&at));
        if last_seen == Some(None) {
            return invalid("must match format \"iso-date-time\"");
        }
        let around = param(r, "aroundId").is_some();
        let (next, previous) = (param(r, "next"), param(r, "previous"));
        let cursors = [around, next.is_some(), previous.is_some()];
        if cursors.iter().filter(|there| **there).count() > 1 {
            let text = "Only one of \"next\", \"previous\" and \"aroundId\" can be provided";
            return refused("error-cursor-conflict", text);
        }
        let Some(row) = self.room(&rid) else {
            return failure(404, "Resource not found");
        };
        if !readable(row) {
            return failure(403, "unauthorized");
        }
        if around {
            return failure(400, "this mock has no aroundId");
        }
        let forward = next.is_some();
        let decode = |cursor: &String| {
            let digits = cursor.bytes().all(|b| b.is_ascii_digit());
            let ms = cursor.parse().ok().filter(|_| digits)?;
            DateTime::from_timestamp_millis(ms)
        };
        let bound = match next.as_ref().or(previous.as_ref()).map(decode) {
            Some(None) => return refused("error-invalid-cursor", "Invalid pagination cursor"),
            Some(bound) => bound,
            None => None,
        };

        let threads = param(r, "showThreadMessages").as_deref() != Some("false");
        let hidden = row.room["sysMes"].as_array();
        let shown = row.messages.iter().filter(|m| {
            let of_type = |types: &Vec<Value>| types.contains(&m["t"]);
            (threads || m["tmid"].is_null() || m["tshow"] == true) && !hidden.is_some_and(of_type)
        });
        let mut all: Vec<_> = shown.filter_map(|m| Some((place(m)?, m))).collect();
        all.sort_by_key(|(place, _)| *place);
        let in_reach = |(at, _): &(DateTime<Utc>, &str)| {
            bound.is_none_or(|bound| if forward { *at > bound } else { *at < bound })
        };
        let there: Vec<_> = all.iter().filter(|(p, _)| in_reach(p)).collect();
        let count = count.min(MOST);
        let more = there.len() > count;
        let page = if forward {
            &there[..there.len().min(count)]
        } else {
            &there[there.len().saturating_sub(count)..]
        };

        let cursor = |end: Option<&&((DateTime<Utc>, &str), &Value)>, more: bool| {
            end.filter(|_| more)
                .map(|((at, _), _)| at.timestamp_millis().to_string())
        };
        let newer = if forward { more } else { previous.is_some() };
        let mut answer = json!({
            "messages": page.iter().rev().map(|(_, m)| m).collect::<Vec<_>>(),
            "cursor": {"next": cursor(page.last(), newer),
                       "previous": cursor(page.first(), forward || more)},
            "unreadNotLoaded": 0,
            "success": true,
        });
        if let (Some(Some(seen)), Some(((oldest, _), _))) = (last_seen, page.first()) {
            let mut unread = all
                .iter()
                .filter(|((at, _), _)| *at > seen && at < oldest)
                .peekable();
            if let Some((_, first)) = unread.peek() {
                answer["firstUnread"] = json!(first);
                answer["unreadNotLoaded"] = json!(unread.count());
            }
        }
        Reply::json(200, answer)
    }

    pub(super) fn subscriptions_read(&mut self, r: &Request) -> Reply {
        let sent = r.json();
        let rid = sent["rid"].as_str().or_else(|| sent["roomId"].as_str());
        let rid = rid.unwrap_or_default().to_owned();
        let threads = sent["readThreads"] == true;
        let row = self.rows.iter().position(|row| row.rid() == rid);
        let messages = row.map(|row| &self.rows[row].messages);
        let newest = messages.into_iter().flatten().filter_map(place).max();
        self.reads.push(
            json!({"rid": rid, "readThreads": threads, "newest": newest.map(|(_, id)| id),
                   "atMs": came(r).timestamp_millis()}),
        );
        match row.filter(|row| self.rows[*row].sub.is_some()) {
            Some(row) => {
                self.read(row, threads);
                Reply::json(200, json!({"success": true}))
            }
            None => failure(400, "error-invalid-subscription"),
        }
    }

    /// What changed in the room, of any type, the newest first.
    pub(super) fn sync_messages(&self, r: &Request) -> Reply {
        let Some(rid) = param(r, "roomId") else {
            let text = "The required \"roomId\" query param is missing";
            return refused("error-param-required", text);
        };
        let Some(since) = param(r, "lastUpdate") else {
            let text = "The \"type\" or \"lastUpdate\" parameters must be provided";
            return refused("error-param-required", text);
        };
        let Some(since) = time(&since) else {
            return bad_since("error-lastUpdate-param-invalid", "lastUpdate");
        };
        let Some(row) = self.room(&rid).filter(|row| readable(row)) else {
            return not_allowed();
        };
        let updated = row.messages.iter().filter(|m| newer(m, Some(since)));
        let mut updated: Vec<_> = updated.collect();
        updated.sort_by_key(|m| std::cmp::Reverse(place(m)));
        let deleted = self.deleted.iter();
        let deleted = deleted.filter(|(room, _, at)| *room == rid && *at > since);
        let deleted: Vec<_> = deleted
            .map(|(_, id, at)| json!({"_id": id, "_deletedAt": iso(*at)}))
            .collect();
        Reply::json(
            200,
            json!({"result": {"updated": updated, "deleted": deleted}, "success": true}),
        )
    }

    pub(super) fn get_message(&self, r: &Request) -> Reply {
        let Some(id) = param(r, "msgId") else {
            return failure(400, "The \"msgId\" query parameter must be provided.");
        };
        let of = |row: &Row| row.messages.iter().find(|m| m["_id"] == id).cloned();
        let Some((row, m)) = self.rows.iter().find_map(|row| Some((row, of(row)?))) else {
            return Reply::json(400, json!({"success": false}));
        };
        if !readable(row) {
            return not_allowed();
        }
        Reply::json(200, json!({"message": m, "success": true}))
    }

    pub(super) fn rooms_info(&self, r: &Request) -> Reply {
        let row = match (param(r, "roomId"), param(r, "roomName")) {
            (Some(rid), _) => self.room(&rid),
            (_, Some(name)) => self.rows.iter().find(|row| row.room["name"] == name),
            _ => {
                let kind = "error-roomid-param-not-provided";
                return refused(kind, "The parameter \"roomId\" or \"roomName\" is required");
            }
        };
        let Some(row) = row else {
            return Reply::raw(400, "application/json", fixture("error_invalid_room.json"));
        };
        if !readable(row) {
            // The server's own order: the text is in the kind's place.
            let error =
                json!({"success": false, "error": "not-allowed", "errorType": "Not Allowed"});
            return Reply::json(400, error);
        }
        let mut answer = json!({"room": row.room, "success": true});
        if let Some(parent) = row.room["prid"].as_str().and_then(|prid| self.room(prid)) {
            let mut about = json!({});
            for key in ["_id", "name", "fname", "t", "prid", "u"] {
                if let Some(v) = parent.room.get(key) {
                    about[key] = v.clone();
                }
            }
            answer["parent"] = about;
        }
        Reply::json(200, answer)
    }

    pub(super) fn subscription(&self, r: &Request) -> Reply {
        let Some(rid) = param(r, "roomId") else {
            return failure(400, "The 'roomId' param is required");
        };
        let sub = self.room(&rid).and_then(|row| row.sub.as_ref());
        Reply::json(200, json!({"subscription": sub, "success": true}))
    }
}

/// The controls.
impl State {
    fn message_of(&self, row: usize, id: &str) -> Result<usize, Refused> {
        let mut all = self.rows[row].messages.iter();
        all.position(|m| m["_id"] == id)
            .ok_or("the second id must be a message of the room")
    }

    /// Its author gives a message another text; `readable`: also a sealed one,
    /// whose old content then stays beside it.
    pub(super) fn edit(
        &mut self,
        row: usize,
        id: &str,
        text: &str,
        readable: bool,
    ) -> Result<(), Refused> {
        let i = self.message_of(row, id)?;
        let mut m = self.rows[row].messages[i].clone();
        let key = self.key_of(row).filter(|_| m["t"] == "e2e");
        if m.get("t").is_some() && key.is_none() {
            return Err("the second id must be a message with a text to edit");
        }
        match key.filter(|_| !readable) {
            Some(key) => {
                let known = self.known(self.rows[row].rid());
                keys::reseal(&mut m, known, &key, text);
            }
            None => {
                merge(&mut m, &texts(text));
                drop_quotes(&mut m);
            }
        }
        let by = m["u"].clone();
        let news = self.rewrite((row, i), m, &by);
        self.tell_all(row, &news);
        Ok(())
    }

    /// Somebody else gives a message a reaction or takes it back; what is so
    /// already stays.
    pub(super) fn react_as(
        &mut self,
        row: usize,
        id: &str,
        from: &User,
        emoji: &str,
        on: bool,
    ) -> Result<(), Refused> {
        let i = self.message_of(row, id)?;
        let m = &self.rows[row].messages[i];
        let key = format!(":{}:", emoji.replace(':', ""));
        if !knows_emoji(&key, m) {
            return Err("emoji must be the name of an emoji that the server knows");
        }
        if reacted(m, &key, from) != on {
            let news = self.set_reaction((row, i), from, &key, on);
            self.tell_all(row, &news);
        }
        Ok(())
    }

    /// Its author deletes a message. One with replies keeps its place, and a
    /// reply goes from its parent's count. The server tells only who deletes
    /// that the thread is unread no more.
    pub(super) fn delete(&mut self, row: usize, id: &str) -> Result<(), Refused> {
        let i = self.message_of(row, id)?;
        let m = &self.rows[row].messages[i];
        if m["t"] == "rm" {
            return Err("the message is deleted already");
        }
        let keeps = m["tcount"].as_u64().is_some_and(|n| n > 0);
        let by = m["u"].clone();
        let mut news = self.leave_thread((row, i));
        if by["_id"] != *self.people[0].user.id {
            news.retain(|news| !matches!(news, News::Subscription));
        }
        news.extend(self.take_out((row, i), keeps, &by));
        self.tell_all(row, &news);
        Ok(())
    }

    /// The user marks the room unread from this message on, in another client.
    /// The server takes none of the user's own; from one that is unread
    /// already it changes nothing.
    pub(super) fn unread(&mut self, row: usize, id: &str) -> Result<(), Refused> {
        let i = self.message_of(row, id)?;
        let r = &self.rows[row];
        let m = &r.messages[i];
        if m["u"]["_id"] == *self.people[0].user.id {
            return Err("the second id must be a message of somebody else");
        }
        let at = |v: &Value| v.as_str().and_then(time);
        let seen = r.sub.as_ref().and_then(|sub| at(&sub["ls"]));
        let (Some(seen), Some(sent)) = (seen, at(&m["ts"])) else {
            return Err("the room was never read");
        };
        if sent >= seen {
            return Ok(());
        }
        let news = self.unread_from(row, sent);
        self.tell_all(row, &[news]);
        Ok(())
    }

    fn tell_all(&self, row: usize, news: &[News]) {
        self.tell_news(self.rows[row].rid(), news);
    }

    /// `UI_Use_Real_Name` is on, so the event has the real name.
    pub(super) fn typing(&self, row: usize, from: &User, on: bool) {
        let event = format!("{}/user-activity", self.rows[row].rid());
        let what = if on {
            json!(["user-typing"])
        } else {
            json!([])
        };
        let args = json!([from.shown(), what, {}]);
        self.mock.stream("stream-notify-room", &event, args);
    }
}
