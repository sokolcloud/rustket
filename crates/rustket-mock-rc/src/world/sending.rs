//! `chat.sendMessage` as Rocket.Chat 8.9.1 does it (`api/v1/chat.ts`,
//! `meteor-methods/messages/sendMessage.ts`, `authorization/canSendMessage.ts`,
//! `lib/messages/sendMessage.ts`, `hooks/BeforeSaveJumpToMessage.ts`), when
//! the sockets hear of it, and the control that opens a room for writing or
//! closes it.

use std::time::Duration;

use super::messages::readable;
use super::*;
use crate::answers::failure;
use crate::rows::{self, NOBODYS_KEY, mention_before};

/// `Message_MaxAllowedSize` where a server does not set it.
const MOST: u64 = 5_000;
/// How long the answer comes after the sockets when these hear first.
pub(super) const AHEAD: Duration = Duration::from_millis(300);

/// When the sockets hear of a sent message.
#[derive(Clone, Copy, Default)]
pub enum Echo {
    /// Once the answer is written or broken off.
    #[default]
    After,
    /// As soon as it is kept.
    Before,
    Never,
}

/// Why a message is not taken.
pub(super) struct No {
    /// The error as the answer has it.
    pub(super) error: &'static str,
    /// The text of the private notice in the room.
    notice: &'static str,
    /// Its code, which `error` then ends with.
    code: Option<&'static str>,
}

fn no(error: &'static str, notice: &'static str) -> No {
    No {
        error,
        notice,
        code: None,
    }
}

/// A `Meteor.Error` of the method.
fn coded(error: &str, code: &str) -> Reply {
    Reply::json(
        400,
        json!({"success": false, "error": error, "errorType": code,
               "details": {"method": "sendMessage"}}),
    )
}

/// Whether the body of `r` came whole.
pub(super) fn whole(r: &Request) -> bool {
    let length = r.header("content-length").and_then(|l| l.parse().ok());
    length.is_none_or(|l: usize| l <= r.raw.len())
}

/// When `r` came, by the machine's clock.
pub(super) fn came(r: &Request) -> DateTime<Utc> {
    Utc::now() - r.at.elapsed()
}

impl World {
    /// `POST /__mock/echo`.
    pub fn set_echo(&self, r: &Request) -> Result<Value, Refused> {
        self.lock().echo = match r.query_param("how").as_deref() {
            Some("after") => Echo::After,
            Some("before") => Echo::Before,
            Some("never") => Echo::Never,
            _ => return Err("how must be after, before or never"),
        };
        Ok(json!({}))
    }

    /// `GET /__mock/sent`: every `chat.sendMessage` that came in, in order.
    pub fn sent(&self) -> Value {
        let state = self.lock();
        let all = state.sent.iter().map(|(_, entry)| entry);
        json!({"sent": all.collect::<Vec<_>>()})
    }

    /// Notes a `chat.sendMessage` before anything answers it. One whose body
    /// did not come whole is left out.
    pub fn send_came(&self, r: &Request) {
        if !whole(r) {
            return;
        }
        let m = &r.json()["message"];
        let entry = json!({"rid": m["rid"], "id": m["_id"], "text": m["msg"], "stored": false,
                           "atMs": came(r).timestamp_millis()});
        self.lock().sent.push((r.at, entry));
    }

    pub(super) fn send(&self, r: &Request) -> Reply {
        let mut state = self.lock();
        let m = match state.take(r) {
            Ok(m) => m,
            Err(reply) => return *reply,
        };
        let entry = state.sent.iter_mut().find(|(at, _)| *at == r.at);
        if let Some((_, entry)) = entry {
            entry["stored"] = json!(true);
        }
        let reply = Reply::json(200, json!({"message": m, "success": true}));
        self.echoed(&state, reply, move |state| state.tell_sent(&m))
    }
}

impl State {
    /// Keeps the message of `r`, or says why not.
    fn take(&mut self, r: &Request) -> Result<Value, Box<Reply>> {
        let sent = r.json()["message"].clone();
        let text = sent["msg"].as_str().unwrap_or_default();
        let most = self.mock.setting("Message_MaxAllowedSize");
        let most = most.and_then(|v| v.as_u64()).unwrap_or(MOST);
        if text.encode_utf16().count() as u64 > most {
            let code = "error-message-size-exceeded";
            let error = format!("Message size exceeds Message_MaxAllowedSize [{code}]");
            return Err(coded(&error, code).into());
        }
        // A reply goes to its parent's room, one to a reply to that one's
        // parent.
        let parent = sent["tmid"].as_str().and_then(|id| self.find(id));
        let rid = parent.map_or(&sent["rid"], |(_, m)| &m["rid"]);
        let rid = rid.as_str().unwrap_or_default().to_owned();
        let tmid = parent.map_or(&sent["tmid"], |(_, m)| {
            m.get("tmid").unwrap_or(&sent["tmid"])
        });
        let tmid = tmid.as_str().map(str::to_owned);
        let row = match self.writable(&rid, sent["t"] == "e2e") {
            Ok(row) => row,
            Err(no) => {
                self.notice(&rid, no.notice);
                let reply = match no.code {
                    Some(code) => coded(no.error, code),
                    None => failure(400, no.error),
                };
                return Err(reply.into());
            }
        };
        if sent["_id"]
            .as_str()
            .is_some_and(|id| self.find(id).is_some())
        {
            let error = "Cannot read properties of undefined (reading 'starred')";
            return Err(failure(400, error).into());
        }

        let me = self.people[0].user.clone();
        let now = self.now();
        let ts = if self.shift.is_some() {
            iso(now)
        } else {
            // A second apart: the app orders messages of one time by their
            // random ids.
            let n = self.kept;
            format!("2026-12-21T10:{:02}:{:02}.000Z", n / 60 % 60, n % 60)
        };
        self.kept += 1;
        let made = format!("{rid}-m{}", self.next());
        let mut m = message(&made, &rid, &me, &ts, &What::Text(text));
        merge(&mut m, &sent);
        merge(
            &mut m,
            &json!({"rid": rid, "ts": ts, "_updatedAt": iso(now)}),
        );
        self.marks(&mut m, text);

        let alone = tmid.is_some() && sent["tshow"] != true;
        if let Some(tmid) = &tmid {
            m["tmid"] = json!(tmid);
            self.count_reply(row, tmid, &me, &ts);
        }
        if alone {
            let now = iso(self.now());
            let r = &mut self.rows[row];
            let msgs = r.room["msgs"].as_u64().unwrap_or(0) + 1;
            merge(&mut r.room, &json!({"msgs": msgs, "_updatedAt": now}));
            r.messages.push(m.clone());
        } else {
            // A reply that the room shows too leaves the room unread, as on
            // the server (`updateUsersSubscriptions`).
            if tmid.is_none() && self.rows[row].sub.is_some() {
                let now = self.now();
                self.update_sub(row, &as_read(now));
            }
            self.keep(row, m.clone());
        }
        Ok(m)
    }

    pub(super) fn find(&self, id: &str) -> Option<(&Row, &Value)> {
        let mut all = self.rows.iter();
        all.find_map(|row| Some((row, row.messages.iter().find(|m| m["_id"] == id)?)))
    }

    /// The room the user may write into.
    pub(super) fn writable(&self, rid: &str, encrypted: bool) -> Result<usize, No> {
        let row = self.rows.iter().position(|row| row.rid() == rid);
        let Some(i) = row else {
            return Err(no("error-invalid-room", "Invalid room"));
        };
        let Row { room, sub, .. } = &self.rows[i];
        if room["archived"] == true {
            return Err(no("room_is_archived", "This room is archived"));
        }
        if !readable(&self.rows[i]) {
            return Err(no("error-not-allowed", "Not allowed"));
        }
        let sub = sub.as_ref();
        if sub.is_some_and(|s| s["blocked"] == true || s["blocker"] == true) {
            return Err(no("room_is_blocked", "This room is blocked"));
        }
        let me = json!(self.people[0].user.username);
        let lists = |key: &str| room[key].as_array().is_some_and(|all| all.contains(&me));
        if room["ro"] == true && !self.may("post-readonly", i) && !lists("unmuted") {
            let error = "You can't send messages because the room is readonly.";
            return Err(no(error, error));
        }
        if lists("muted") {
            let notice = "You have been muted and cannot speak in this room";
            return Err(no("You_have_been_muted", notice));
        }
        let on = |id: &str| self.mock.setting(id) == Some(json!(true));
        let plain = !encrypted && room["encrypted"] == true;
        if plain && on("E2E_Enable") && !on("E2E_Allow_Unencrypted_Messages") {
            return Err(No {
                error: "Not allowed to send un-encrypted messages in an encrypted room \
                        [error-not-allowed]",
                notice: "Not allowed",
                code: Some("error-not-allowed"),
            });
        }
        Ok(i)
    }

    /// What of `text` is markup here: the user's mention at the start, and
    /// quotes.
    pub(super) fn marks(&self, m: &mut Value, text: &str) {
        let me = &self.people[0].user;
        if let Some(rest) = text.strip_prefix(&format!("@{}", me.username))
            && !rest.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            mention_before(m, Mention::Me, me, rest);
        }
        self.quote(m, text);
    }

    /// Lines `[ ](<address of a message>)` at the start of `text` become
    /// quotes of the messages that the user can read.
    fn quote(&self, m: &mut Value, text: &str) {
        let here = format!("{}/", self.mock.url());
        let (mut md, mut quotes, mut urls) = (vec![], vec![], vec![]);
        let mut rest = Some(text);
        while let Some(line) = rest {
            let link = line.strip_prefix("[ ](").and_then(|l| l.split_once(')'));
            let Some((url, after)) = link.filter(|(url, _)| url.starts_with(&here)) else {
                break;
            };
            let parsed = url::Url::parse(url).ok();
            let id = parsed.and_then(|url| {
                let mut pairs = url.query_pairs();
                pairs.find(|(k, _)| k == "msg").map(|(_, v)| v.into_owned())
            });
            let mut entry = json!({"url": url, "meta": {}});
            if let Some((_, quoted)) = id
                .and_then(|id| self.find(&id))
                .filter(|(row, _)| readable(row))
            {
                quotes.push(rows::quote(quoted, url));
                entry["ignoreParse"] = json!(true);
            }
            urls.push(entry);
            let (same_line, others) = match after.split_once('\n') {
                Some((same_line, others)) => (same_line, Some(others)),
                None => (after, None),
            };
            md.push(rows::quote_line(url, same_line));
            rest = others;
        }
        if md.is_empty() {
            return;
        }
        if let Value::Array(others) = paragraphs(rest.unwrap_or_default()) {
            md.extend(others);
        }
        merge(m, &json!({"md": md, "urls": urls}));
        if !quotes.is_empty() {
            let mut all = m["attachments"].as_array().cloned().unwrap_or_default();
            all.extend(quotes);
            m["attachments"] = json!(all);
        }
    }

    /// The parent of a new reply has one more.
    pub(super) fn count_reply(&mut self, row: usize, tmid: &str, me: &User, ts: &str) {
        let now = iso(self.now());
        let mut all = self.rows[row].messages.iter_mut();
        let Some(parent) = all.find(|m| m["_id"] == tmid) else {
            return;
        };
        let mut replies = parent["replies"].as_array().cloned().unwrap_or_default();
        for id in [&parent["u"]["_id"], &json!(me.id)] {
            if !replies.contains(id) {
                replies.push(id.clone());
            }
        }
        let count = parent["tcount"].as_u64().unwrap_or(0) + 1;
        merge(
            parent,
            &json!({"tcount": count, "tlm": ts, "replies": replies, "_updatedAt": now}),
        );
    }

    /// Tells of a sent message with the records as they are now.
    fn tell_sent(&self, m: &Value) {
        let row = self.rows.iter().position(|row| m["rid"] == row.rid());
        let Some(row) = row.filter(|row| readable(&self.rows[*row])) else {
            return;
        };
        let Row {
            room,
            sub,
            messages,
        } = &self.rows[row];
        if let Some(sub) = sub.as_ref().filter(|_| !m["tmid"].is_string()) {
            self.tell_sub("updated", sub);
        }
        // One that was deleted meanwhile is not told.
        for id in [&m["_id"], &m["tmid"]] {
            if let Some(m) = messages.iter().find(|m| m["_id"] == *id) {
                self.tell_message(row, m);
            }
        }
        if sub.is_some() {
            self.tell_room("updated", room);
        }
    }

    /// A line in the room that only the user sees and nothing keeps.
    fn notice(&mut self, rid: &str, text: &str) {
        let now = iso(self.now());
        let id = format!("notice-{}", self.next());
        let m = json!({"_id": id, "rid": rid, "msg": text, "md": paragraphs(text), "ts": now,
                       "_updatedAt": now, "groupable": false, "private": true,
                       "u": {"_id": "rocket.cat", "username": "rocket.cat"}});
        self.tell("message", json!([in_event(&m)]));
    }

    /// `do=state`: who may write into the room.
    pub(super) fn set(&mut self, row: usize, r: &Request) -> Result<(), Refused> {
        const NAMES: [&str; 6] = ["ro", "archived", "muted", "blocked", "blocker", "encrypted"];
        const ONE: &str =
            "one of ro, archived, muted, blocked, blocker and encrypted must be given";
        let asked = form_urlencoded::parse(r.query.as_bytes());
        let mut asked = asked.filter(|(k, _)| NAMES.contains(&&**k));
        let (Some((what, value)), None) = (asked.next(), asked.next()) else {
            return Err(ONE);
        };
        let on = match &*value {
            "1" => true,
            "0" => false,
            _ => return Err("the state must be 1 or 0"),
        };
        let room = &self.rows[row].room;
        let direct = room["t"] == "d";
        let of_two = direct && room["uids"].as_array().is_some_and(|all| all.len() == 2);
        let (mut of_room, mut of_sub) = (json!({}), json!({}));
        match &*what {
            "archived" | "muted" if direct => {
                return Err("a direct message can be neither archived nor muted");
            }
            "blocked" | "blocker" if !of_two => {
                return Err("only a direct message of two can be blocked");
            }
            "archived" => {
                of_room = json!({"archived": on});
                // It leaves the room list (`Subscriptions.archiveByRoomId`).
                of_sub = json!({"archived": on, "open": !on, "alert": false});
            }
            "muted" => {
                let me = json!(self.people[0].user.username);
                let mut all = room["muted"].as_array().cloned().unwrap_or_default();
                all.retain(|name| *name != me);
                if on {
                    all.push(me);
                }
                of_room = json!({"muted": all});
            }
            "encrypted" => {
                of_room = json!({"encrypted": on});
                if on {
                    // A key nobody has: the app has none to make.
                    of_room["e2eKeyId"] = json!(NOBODYS_KEY);
                }
                of_sub = json!({"encrypted": on});
            }
            "ro" => of_room = json!({"ro": on}),
            what => of_sub = json!({what: on}),
        }
        if of_sub != json!({}) {
            let (_, sub) = self.update_sub(row, &of_sub);
            self.tell_sub("updated", &sub);
        }
        if of_room != json!({}) {
            of_room["_updatedAt"] = json!(iso(self.now()));
            merge(&mut self.rows[row].room, &of_room);
            self.tell_room("updated", &self.rows[row].room);
        }
        Ok(())
    }
}
