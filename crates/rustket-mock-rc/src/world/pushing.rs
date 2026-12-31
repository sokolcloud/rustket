//! `POST /__mock/push`: something happens in a room, and the notification
//! that the push gateway makes of it for the user's iPhone (`push`). The
//! person and the room are named as the server names them
//! (`lib/notifications/message/mobile.js`, `push-config/lib/PushNotification.ts`).

use super::threads::Said;
use super::*;
use crate::push::{self, Kind, Subject};

impl World {
    pub fn push(&self, r: &Request) -> Result<Value, Refused> {
        let param = |name| r.query_param(name).filter(|v| !v.trim().is_empty());
        let kind = match param("kind").as_deref() {
            Some("message") => Kind::Message,
            Some("thread") => Kind::Thread,
            Some("encrypted") => Kind::Encrypted,
            Some("idOnly") => match param("by").as_deref() {
                None | Some("server") => Kind::IdOnly(false),
                Some("gateway") => Kind::IdOnly(true),
                Some(_) => return Err("by must be server or gateway"),
            },
            Some("call") => Kind::Call,
            // Of no room and nobody.
            Some("test") => {
                let mut state = self.lock();
                let sent = state.now();
                return Ok(push::test_push(&state.people[0].user, sent));
            }
            _ => return Err("kind must be message, thread, encrypted, idOnly, call or test"),
        };
        let mut state = self.lock();
        let rid = param("room").unwrap_or_default();
        let row = state
            .rows
            .iter()
            .position(|row| row.rid() == rid && row.sub.is_some())
            .ok_or("room must be a room of the user's list")?;
        let from = state.author(row, param("from"))?;
        let me = state.people[0].user.clone();
        if from.id == me.id {
            return Err("from must be somebody else: nobody is told of an own message");
        }
        let room = &state.rows[row].room;
        let t = room["t"].as_str().unwrap_or_default().to_owned();
        let uids = room["uids"].as_array().map_or(0, Vec::len);
        if t == "d" && uids > 2 {
            return Err("room must be a channel, a group or a direct message of two");
        }
        let text = || param("text").ok_or("text must be the message's text");
        let (text, tmid) = match kind {
            Kind::Message | Kind::IdOnly(_) => (text()?, None),
            Kind::Thread if t == "d" => return Err("a thread's room must be a channel or a group"),
            Kind::Thread if param("tmid").is_some() => (text()?, param("tmid")),
            Kind::Thread => {
                let mut all = state.rows[row].messages.iter().rev();
                // A reply cannot be a parent, nor can a system row.
                let parent = all.find(|m| m["tmid"].is_null() && m["t"].is_null());
                let parent = parent.and_then(|m| m["_id"].as_str());
                let parent = parent.ok_or("the room has no message to reply to")?;
                (text()?, Some(parent.to_owned()))
            }
            Kind::Encrypted => (String::new(), None),
            Kind::Call if t != "d" => return Err("only a direct message rings"),
            Kind::Call => (String::new(), None),
        };
        let id = match (&tmid, kind) {
            // The row of a call is not kept: the phone rings, and that is all.
            (_, Kind::Call) => format!("call-{}", state.next()),
            // The server tells nobody who does not follow the thread.
            (Some(tmid), _) => {
                let said = Said {
                    text: &text,
                    who: None,
                    tmid,
                    shown: false,
                    follows: true,
                    key: None,
                };
                state.reply(row, &from, &said)?
            }
            (None, Kind::Encrypted) => state.post(row, &from, &What::Encrypted, (None, None), None),
            (None, _) => state.message(row, &from, &text, None, None),
        };
        // The thread of a reply that `tmid` named.
        let tmid = state.find(&id).and_then(|(_, m)| m["tmid"].as_str());
        let tmid = tmid.map(str::to_owned);
        // The message is saved, then the push is made.
        let sent = state.now();
        let room = &state.rows[row].room;
        let id_of = |name: &str| state.mock.setting(name);
        let real_names = id_of("UI_Use_Real_Name") == Some(json!(true));
        let shown = if real_names {
            from.shown()
        } else {
            &from.username
        };
        let name = room["name"].as_str().unwrap_or_default();
        // `roomName` in `roomTypes/public.ts` and `private.ts`.
        let title = match room["fname"].as_str() {
            Some(fname) if state.special_names || room["prid"].is_string() => fname,
            _ => name,
        };
        let server_id = id_of("uniqueID");
        Ok(push::notification(
            kind,
            &Subject {
                host: state.mock.url(),
                server_id: server_id
                    .and_then(|id| Some(id.as_str()?.to_owned()))
                    .unwrap_or_default(),
                me: &me,
                from: &from,
                shown,
                rid: &rid,
                t: &t,
                room: name,
                title,
                text: &text,
                id: &id,
                tmid: tmid.as_deref().unwrap_or_default(),
                sent,
            },
        ))
    }
}
