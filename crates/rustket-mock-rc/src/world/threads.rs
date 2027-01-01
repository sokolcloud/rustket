//! Threads as Rocket.Chat 8.9.1 has them: `chat.getThreadMessages`,
//! `chat.getThreadsList`, `chat.readThread`, `chat.followMessage` and
//! `chat.unfollowMessage` (`api/v1/chat.ts`,
//! `meteor-methods/messages/followMessage.ts`, `…/unfollowMessage.ts`,
//! `lib/messaging/threads/functions.ts`), what a reply does to its parent and
//! to the user's subscription (`hooks/messages/processThreads.ts`,
//! `hooks/messages/notifyUsersOnMessage.ts`), and the controls of a reply by
//! somebody else and of the user's preference.
//!
//! Left out: `aroundId`, `chat.syncThreadMessages`, `chat.syncThreadsList` and
//! the method `readThreads`, which the core does not ask for, a sort by
//! anything but `ts` and `tlm`, and highlighted words. The server tells of a
//! subscription twice for one reply, here it is told once with both changes.

use std::cmp::Reverse;

use super::changes::{News, Outcome, asked, invalid, no};
use super::messages::{MOST, param, place, readable, refused};
use super::sending::came;
use super::*;
use crate::answers::failure;

/// `API_Default_Count`.
pub(super) const PAGE: usize = 50;

/// The lists of unread threads in a subscription.
const UNREAD: [&str; 3] = ["tunread", "tunreadUser", "tunreadGroup"];

const OFF: &str = "threads are switched off on this server";

/// A reply that a control makes.
pub(super) struct Said<'a> {
    pub(super) text: &'a str,
    pub(super) who: Option<Mention>,
    /// The parent, or another reply of the thread.
    pub(super) tmid: &'a str,
    /// The room shows it too.
    pub(super) shown: bool,
    /// The user follows the thread from now on.
    pub(super) follows: bool,
    /// The text is sealed with it.
    pub(super) key: Option<&'a RoomKey>,
}

fn strings(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

fn add(all: &mut Vec<Value>, one: &Value) {
    if !all.contains(one) {
        all.push(one.clone());
    }
}

/// What takes thread `tmid` out of the unread ones of `sub`.
pub(super) fn without_thread(sub: &Value, tmid: &Value) -> Value {
    let mut change = json!({});
    for key in UNREAD {
        if let Some(all) = sub[key].as_array() {
            change[key] = all.iter().filter(|id| *id != tmid).cloned().collect();
        }
    }
    change
}

/// `offset` and `count` (`api/lib/getPaginationItems.ts`).
pub(super) fn page_of(r: &Request) -> Result<(usize, usize), Box<Reply>> {
    let number = |name: &str| {
        let wrong = || {
            let text = format!("{name} must be a number");
            Box::new(refused("invalid-params", &text))
        };
        let given = param(r, name).map(|v| v.parse::<usize>().map_err(|_| wrong()));
        given.transpose()
    };
    let count = number("count")?.filter(|n| *n > 0).unwrap_or(PAGE);
    Ok((number("offset")?.unwrap_or(0), count.min(MOST)))
}

/// The page of `all` that `r` asks for, under `key`. `by`: its order without
/// a `sort`, a time and whether the newest comes first.
fn page(r: &Request, key: &str, mut all: Vec<&Value>, by: (&str, bool)) -> Reply {
    let (offset, count) = match page_of(r) {
        Ok(page) => page,
        Err(refusal) => return *refusal,
    };
    let mut by = (by.0.to_owned(), by.1);
    if let Some(sort) = param(r, "sort") {
        let parsed: Option<serde_json::Map<String, Value>> = serde_json::from_str(&sort).ok();
        let whole = |v: &Value| matches!(v.as_i64(), Some(1 | -1));
        let Some(parsed) = parsed.filter(|all| all.values().all(whole)) else {
            let text = format!("Invalid sort parameter provided: \"{sort}\"");
            return refused("error-invalid-sort", &text);
        };
        let one = parsed.iter().next().filter(|_| parsed.len() == 1);
        let Some((name, way)) = one.filter(|(name, _)| matches!(name.as_str(), "ts" | "tlm"))
        else {
            return failure(400, "this mock sorts by ts or by tlm");
        };
        by = (name.clone(), *way == -1);
    }
    // The id breaks a tie.
    let place = |m: &&Value| {
        let at = m[&by.0].as_str().and_then(time);
        (at, m["_id"].as_str().unwrap_or_default().to_owned())
    };
    if by.1 {
        all.sort_by_key(|m| Reverse(place(m)));
    } else {
        all.sort_by_key(place);
    }
    let total = all.len();
    let page: Vec<_> = all.into_iter().skip(offset).take(count).collect();
    let mut answer = json!({"count": page.len(), "offset": offset, "total": total,
                            "success": true});
    answer[key] = json!(page);
    Reply::json(200, answer)
}

fn disabled() -> Reply {
    refused("error-not-allowed", "Threads Disabled")
}

fn not_allowed() -> Reply {
    refused("error-not-allowed", "Not Allowed")
}

impl World {
    /// `POST /__mock/preference`: what the user chose in another client.
    pub fn set_preference(&self, r: &Request) -> Result<Value, Refused> {
        const KEY: &str = "alsoSendThreadToChannel";
        if r.query_param("key").as_deref() != Some(KEY) {
            return Err("key must be alsoSendThreadToChannel");
        }
        let value = r.query_param("value").unwrap_or_default();
        if !matches!(value.as_str(), "default" | "always" | "never") {
            return Err("value must be default, always or never");
        }
        let mut state = self.lock();
        state.record["settings"]["preferences"][KEY] = json!(value);
        let mut diff = json!({});
        diff[format!("settings.preferences.{KEY}")] = json!(value);
        let id = &state.people[0].user.id;
        let change = json!({"type": "updated", "id": id, "diff": diff, "unset": {}});
        state.tell("userData", json!([change]));
        Ok(json!({}))
    }
}

/// The requests.
impl State {
    fn threads_are_on(&self) -> bool {
        self.is_on("Threads_enabled")
    }

    /// The room of thread `tmid`, which the user may read.
    fn room_of_thread(&self, tmid: &str) -> Result<usize, Box<Reply>> {
        if !self.threads_are_on() {
            return Err(disabled().into());
        }
        let Some((row, _)) = self.where_is(tmid) else {
            return Err(refused("error-invalid-message", "Invalid Message").into());
        };
        if readable(&self.rows[row]) {
            Ok(row)
        } else {
            Err(not_allowed().into())
        }
    }

    /// The replies without the parent, the oldest first unless asked
    /// otherwise.
    pub(super) fn thread_messages(&self, r: &Request) -> Reply {
        let Some(tmid) = param(r, "tmid") else {
            return refused("invalid-params", "must have required property 'tmid'");
        };
        if param(r, "aroundId").is_some() {
            return failure(400, "this mock has no aroundId");
        }
        let row = match self.room_of_thread(&tmid) {
            Ok(row) => row,
            Err(refusal) => return *refusal,
        };
        let all = self.rows[row].messages.iter();
        let all = all.filter(|m| m["tmid"] == *tmid).collect();
        page(r, "messages", all, ("ts", false))
    }

    /// The parents, the one with the newest reply first. One whose replies
    /// are all deleted stays among them, as on the server.
    pub(super) fn threads_list(&self, r: &Request) -> Reply {
        let Some(rid) = param(r, "rid") else {
            return refused("invalid-params", "must have required property 'rid'");
        };
        let kind = param(r, "type");
        if !matches!(kind.as_deref(), None | Some("following" | "unread")) {
            let text = "must be equal to one of the allowed values";
            return refused("invalid-params", text);
        }
        if !self.threads_are_on() {
            return disabled();
        }
        let Some(row) = self.room(&rid).filter(|row| readable(row)) else {
            return not_allowed();
        };
        let me = json!(self.people[0].user.id);
        let unread = row.sub.as_ref().map(|sub| strings(&sub["tunread"]));
        let unread = unread.unwrap_or_default();
        let text = param(r, "text").unwrap_or_default().to_lowercase();
        let of_kind = |m: &&Value| match kind.as_deref() {
            Some("following") => strings(&m["replies"]).contains(&me),
            Some(_) => unread.contains(&m["_id"]),
            None => true,
        };
        let says = |m: &&Value| {
            let msg = m["msg"].as_str().unwrap_or_default();
            msg.to_lowercase().contains(&text)
        };
        let all = row.messages.iter().filter(|m| m["tcount"].is_u64());
        let all = all.filter(of_kind).filter(says).collect();
        page(r, "threads", all, ("tlm", true))
    }

    pub(super) fn read_thread(&mut self, r: &Request) -> Reply {
        let sent = r.json();
        let tmid = match asked(&sent, "tmid") {
            Ok("") => return *invalid("must NOT have fewer than 1 characters"),
            Ok(tmid) => json!(tmid),
            Err(refusal) => return *refusal,
        };
        let row = match self.room_of_thread(tmid.as_str().unwrap_or_default()) {
            Ok(row) => row,
            Err(refusal) => return *refusal,
        };
        let replies = self.rows[row].messages.iter().filter(|m| m["tmid"] == tmid);
        let newest = replies.filter_map(place).max().map(|(_, id)| id);
        let entry = json!({"rid": self.rows[row].rid(), "tmid": tmid, "readThreads": false,
                           "newest": newest, "atMs": came(r).timestamp_millis()});
        self.reads.push(entry);
        if let Some(sub) = &self.rows[row].sub {
            let mut change = without_thread(sub, &tmid);
            // The last unread thread takes the mark of the room along, also
            // one that the room has for its own messages.
            if strings(&sub["tunread"]) == [tmid] {
                change["alert"] = json!(false);
            }
            let (_, sub) = self.update_sub(row, &change);
            self.tell_sub("updated", &sub);
        }
        Reply::json(200, json!({"success": true}))
    }

    /// `chat.followMessage` and `chat.unfollowMessage`, by the parent or a
    /// reply. The server tells of the thread also when nothing is new.
    pub(super) fn follow(&mut self, sent: &Value, on: bool) -> Outcome {
        let method = if on {
            "followMessage"
        } else {
            "unfollowMessage"
        };
        let mid = asked(sent, "mid")?;
        if mid.is_empty() {
            return Err(invalid("must NOT have fewer than 1 characters"));
        }
        if !self.threads_are_on() {
            return Err(no("error-not-allowed", "not-allowed", method));
        }
        let Some(at) = self.where_is(mid) else {
            return Err(no("error-invalid-message", "Invalid message", method));
        };
        if !readable(&self.rows[at.0]) {
            return Err(no("error-not-allowed", "not-allowed", method));
        }
        let m = self.at(at);
        let root = m.get("tmid").unwrap_or(&m["_id"]).clone();
        let mut news = vec![];
        if let Some(sub) = self.rows[at.0].sub.as_ref().filter(|_| !on) {
            let change = without_thread(sub, &root);
            self.update_sub(at.0, &change);
            news.push(News::Subscription);
        }
        let (me, now) = (json!(self.people[0].user.id), iso(self.now()));
        let mut all = self.rows[at.0].messages.iter_mut();
        if let Some(parent) = all.find(|m| m["_id"] == root) {
            let mut who = strings(&parent["replies"]);
            if on {
                add(&mut who, &me);
            } else {
                who.retain(|id| *id != me);
            }
            merge(parent, &json!({"replies": who, "_updatedAt": now}));
            news.push(News::Message(root));
        }
        Ok(self.taken(at, json!({}), news))
    }
}

/// The changes.
impl State {
    /// Why a send with this `tmid` and `tshow` is refused before all else.
    pub(super) fn no_thread(&self, sent: &Value) -> Option<Box<Reply>> {
        const METHOD: &str = "sendMessage";
        let reply = sent["tmid"].as_str().is_some_and(|id| !id.is_empty());
        if sent["tshow"] == true && !reply {
            let text = "tshow provided but missing tmid";
            return Some(no("invalid-params", text, METHOD));
        }
        let off = reply && !self.threads_are_on();
        off.then(|| no("error-not-allowed", "not-allowed", METHOD))
    }

    /// Puts the reply `m` into its room, whose last one it is only when the
    /// room shows it.
    pub(super) fn keep_reply(&mut self, row: usize, m: Value) {
        if m["tshow"] == true {
            return self.keep(row, m);
        }
        let now = iso(self.now());
        let r = &mut self.rows[row];
        let msgs = r.room["msgs"].as_u64().unwrap_or(0) + 1;
        merge(&mut r.room, &json!({"msgs": msgs, "_updatedAt": now}));
        r.messages.push(m);
    }

    /// What the new reply `m` does to its parent and to the user's
    /// subscription (`processThreads`); whether the latter changed.
    /// `follows`: the user counts as one who follows the thread already.
    pub(super) fn replied(&mut self, row: usize, m: &Value, follows: bool) -> bool {
        let (me, from) = (json!(self.people[0].user.id), &m["u"]["_id"]);
        let now = iso(self.now());
        let Row { room, messages, .. } = &mut self.rows[row];
        let Some(parent) = messages.iter_mut().find(|p| p["_id"] == m["tmid"]) else {
            return false;
        };

        let mentions = strings(&m["mentions"]);
        let everybody = |one: &Value| *one == "all" || *one == "here";
        let to_all = mentions.iter().any(|one| everybody(&one["_id"]));
        let of_user = |one: &&Value| one["type"].is_null() || one["type"] == "user";
        let named = mentions.iter().filter(of_user).map(|one| &one["_id"]);
        let named: Vec<_> = named
            .filter(|id| !everybody(id) && *id != from)
            .cloned()
            .collect();

        let begun = parent["tcount"].as_u64().is_some_and(|n| n > 0);
        let mut told = strings(&parent["replies"]);
        if !begun {
            told = vec![parent["u"]["_id"].clone()];
            if room["t"] == "d" {
                told.extend(strings(&room["uids"]));
            }
        }
        if follows {
            told.push(me.clone());
        }
        told.extend(named.iter().cloned());
        told.retain(|id| id != from);

        let mut who = strings(&parent["replies"]);
        let first = who.is_empty().then(|| parent["u"]["_id"].clone());
        for id in told.iter().chain(&first).chain([from]) {
            add(&mut who, id);
        }
        let count = parent["tcount"].as_u64().unwrap_or(0) + 1;
        merge(
            parent,
            &json!({"tcount": count, "tlm": m["ts"], "replies": who, "_updatedAt": now}),
        );

        let unread = *from != me && who.contains(&me);
        let Some(sub) = self.rows[row].sub.as_ref().filter(|_| who.contains(&me)) else {
            return false;
        };
        let mut change = json!({});
        if told.contains(&me) {
            change["alert"] = json!(true);
        }
        if told.contains(&me) || *from == me {
            merge(&mut change, &json!({"open": true, "lr": now}));
        }
        // Who is mentioned by name is not also one of all.
        let mine = named.contains(&me);
        for (key, on) in UNREAD.into_iter().zip([true, mine, to_all && !mine]) {
            if unread && on {
                let mut all = strings(&sub[key]);
                add(&mut all, &m["tmid"]);
                change[key] = json!(all);
            }
        }
        if change == json!({}) {
            return false;
        }
        self.update_sub(row, &change);
        true
    }

    /// `do=reply` and a notification of a thread: somebody replies.
    pub(super) fn reply(&mut self, row: usize, from: &User, of: &Said) -> Result<String, Refused> {
        if !self.threads_are_on() {
            return Err(OFF);
        }
        let mut all = self.rows[row].messages.iter();
        let hit = all.find(|m| m["_id"] == *of.tmid);
        let hit = hit.ok_or("tmid must be a message of the room")?;
        // A thread has no threads.
        let tmid = hit.get("tmid").unwrap_or(&hit["_id"]).clone();

        let (now, n) = (iso(self.now()), self.next());
        let id = format!("{}-m{n}", self.rows[row].rid());
        let mut m = message(&id, self.rows[row].rid(), from, &now, &What::Text(of.text));
        if let Some(who) = of.who {
            mention(&mut m, who, &self.people[0].user);
        }
        if let Some(key) = of.key {
            keys::seal_text(&mut m, key);
        }
        m["tmid"] = tmid.clone();
        if of.shown {
            m["tshow"] = json!(true);
        }
        self.keep_reply(row, m.clone());
        let changed = self.replied(row, &m, of.follows);

        let Row {
            room,
            sub,
            messages,
            ..
        } = &self.rows[row];
        if let Some(sub) = sub.as_ref().filter(|_| changed) {
            self.tell_sub("updated", sub);
        }
        self.tell_message(row, &m);
        if let Some(parent) = messages.iter().find(|m| m["_id"] == tmid) {
            self.tell_message(row, parent);
        }
        self.tell_room("updated", room);
        Ok(id)
    }
}
