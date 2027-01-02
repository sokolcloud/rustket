//! The changes of a message and "mark unread" as Rocket.Chat 8.9.1 does them:
//! `chat.react`, `chat.update`, `chat.delete`, `chat.pinMessage`,
//! `chat.unPinMessage`, `chat.starMessage`, `chat.unStarMessage` and
//! `subscriptions.unread` (`api/v1/chat.ts`, `api/v1/subscriptions.ts`,
//! `lib/messaging/reactions/setReaction.ts`,
//! `meteor-methods/messages/updateMessage.ts`, `lib/messages/updateMessage.ts`,
//! `lib/messages/deleteMessage.ts`, `lib/authorization/canDeleteMessage.ts`,
//! `lib/messaging/pins/pinMessage.ts`, `lib/messaging/stars/starMessage.ts`,
//! `lib/messaging/unread/unreadMessages.ts`), and the list of what came in.
//!
//! An emoji that the server knows is here one of [`USUAL`], the workspace's
//! own [`OWN_EMOJI`] (or its alias) or one that the message carries already.
//! Left out: `fileId` and `asUser` of `chat.delete`, and the history of edits
//! (`Message_KeepHistory`). `chat.followMessage` and `chat.unfollowMessage`
//! are of the same kind; what they do stands in `threads`.

use std::sync::MutexGuard;

use super::messages::{place, readable, refused, thrown};
use super::sending::{AHEAD, came, whole};
use super::threads::without_thread;
use super::*;
use crate::answers::failure;

/// The workspace's own emoji and its alias.
pub const OWN_EMOJI: [&str; 2] = ["tea_time", "teatime"];

/// The names of the emoji that the apps' small picker offers
/// (`mobile/android/…/app/Actions.kt`), with their other names.
const USUAL: &str = "grinning grinning_face smiley smile grin laughing satisfied sweat_smile joy \
    rofl rolling_on_the_floor_laughing blush innocent slight_smile slightly_smiling_face wink \
    winking_face heart_eyes smiling_face_with_3_hearts kissing_heart yum sunglasses star_struck \
    thinking thinking_face face_with_raised_eyebrow neutral_face expressionless no_mouth \
    rolling_eyes face_with_rolling_eyes smirk smirking_face grimacing relieved relieved_face \
    pensive pensive_face sleeping sleeping_face mask exploding_head confused confused_face \
    worried worried_face open_mouth astonished flushed flushed_face pleading_face cry \
    crying_face sob scream triumph rage pouting_face thumbsup +1 thumbup thumbs_up thumbsdown -1 \
    thumbdown thumbs_down ok_hand v victory_hand fingers_crossed \
    hand_with_index_and_middle_finger_crossed clap raised_hands raising_hands pray folded_hands \
    muscle flexed_biceps wave waving_hand handshake shaking_hands eyes dog dog_face cat cat_face \
    fox fox_face bear panda_face panda monkey_face penguin unicorn unicorn_face bee honeybee \
    cherry_blossom rose sunflower four_leaf_clover fire flame star rainbow sunny sun snowflake \
    apple red_apple pizza hamburger fries french_fries cake shortcake birthday birthday_cake \
    chocolate_bar popcorn coffee hot_beverage beer beer_mug wine_glass champagne_glass \
    clinking_glass tada party_popper confetti_ball gift wrapped_gift trophy soccer soccer_ball \
    video_game musical_note dart direct_hit rocket airplane red_car automobile house bulb \
    light_bulb pushpin paperclip computer mobile_phone alarm_clock bell lock locked heart \
    red_heart broken_heart 100 white_check_mark x cross_mark question question_mark exclamation \
    warning sparkles zzz";

/// `Message_QuoteChainLimit`.
const QUOTES: usize = 2;

/// What the sockets hear of a change, in the server's order.
pub(super) enum News {
    /// This message, as it is by then.
    Message(Value),
    Deleted(Value),
    Subscription,
    /// The user's subscription as it was after one change of several.
    Saved(Value),
    /// The message in another room that stands for this discussion.
    Parent(Value),
    Room,
    /// The user's subscription to a room that is new, or new to them, then
    /// the room: a socket listens to a room from its subscription on.
    Made,
    /// The same of a room that was there.
    Joined,
    /// The arguments of a `roles-change`.
    Role(Value),
    Left(Box<Left>),
    /// The room was deleted: the user's subscription as it was. The server
    /// tells of no room that is there no more.
    Gone(Value),
    /// The same as [`News::Room`] of another room.
    Elsewhere(String),
}

/// The user left; told in this order, the first two still as to a member.
pub(super) struct Left {
    /// With the line counted and the user too.
    pub(super) room: Value,
    pub(super) line: Value,
    /// As of [`News::Parent`].
    pub(super) parent: Option<Value>,
    /// The subscription that went.
    pub(super) sub: Value,
}

/// A request that the server took.
pub(super) struct Taken {
    /// The answer beside `success`.
    pub(super) answer: Value,
    pub(super) rid: String,
    /// Nothing: the server had nothing to change.
    pub(super) news: Vec<News>,
}

pub(super) type Outcome = Result<Taken, Box<Reply>>;
type Change = fn(&mut State, &Value) -> Outcome;
/// The requests of one kind that came in, each with its arrival.
pub(super) type Noted = Vec<(Instant, Value)>;

const CHANGES: [(&str, Change); 10] = [
    ("chat.react", State::react),
    ("chat.update", State::update),
    ("chat.delete", State::erase),
    ("chat.pinMessage", State::pin),
    ("chat.unPinMessage", State::unpin),
    ("chat.starMessage", |state, sent| state.star(sent, true)),
    ("chat.unStarMessage", |state, sent| state.star(sent, false)),
    ("subscriptions.unread", State::mark_unread),
    ("chat.followMessage", |state, sent| state.follow(sent, true)),
    ("chat.unfollowMessage", |state, sent| {
        state.follow(sent, false)
    }),
];

/// A `Meteor.Error` with the method that threw it.
pub(super) fn no(kind: &str, text: &str, method: &str) -> Box<Reply> {
    thrown(kind, text, json!({"method": method})).into()
}

/// The same with an action.
pub(super) fn not(kind: &str, text: &str, method: &str, action: &str) -> Box<Reply> {
    thrown(kind, text, json!({"method": method, "action": action})).into()
}

fn not_authorized(method: &str) -> Box<Reply> {
    no("not-authorized", "Not Authorized", method)
}

/// What a schema says of a request. The server's text does not end with the
/// kind, which for a query is another: [`unfit`] has it right.
pub(super) fn invalid(what: &str) -> Box<Reply> {
    refused("invalid-params", what).into()
}

/// What a schema says, in the server's words. `kind`: `invalid-params` of a
/// body, `error-invalid-params` of a query.
pub(super) fn unfit(kind: &str, what: &str) -> Box<Reply> {
    let refusal = json!({"success": false, "errorType": kind, "error": what});
    Reply::json(400, refusal).into()
}

/// A type of the server's schemas.
#[derive(Clone, Copy)]
pub(super) enum Kind {
    Text,
    Flag,
    Number,
    Integer,
}

/// `value` as the schemas turn one type into another (`coerceTypes`), or what
/// they say of it.
pub(super) fn coerced(value: &Value, kind: Kind) -> Result<Value, &'static str> {
    let number = || match value {
        Value::Null => Some(0.0),
        Value::Bool(on) => Some(f64::from(u8::from(*on))),
        Value::String(text) => text.trim().parse().ok().filter(|n: &f64| n.is_finite()),
        value => value.as_f64(),
    };
    let whole = |n: f64| n.fract() == 0.0 && n.abs() < 1e15;
    let (fits, what) = match kind {
        Kind::Text => {
            let text = match value {
                Value::Null => Some(json!("")),
                Value::Bool(on) => Some(json!(on.to_string())),
                Value::Number(n) => Some(json!(n.to_string())),
                Value::String(_) => Some(value.clone()),
                _ => None,
            };
            (text, "must be string")
        }
        Kind::Flag => {
            let flag = match value {
                Value::Bool(on) => Some(*on),
                Value::Null => Some(false),
                Value::String(text) => text.parse().ok(),
                value => match value.as_f64() {
                    Some(0.0) => Some(false),
                    Some(1.0) => Some(true),
                    _ => None,
                },
            };
            (flag.map(|on| json!(on)), "must be boolean")
        }
        Kind::Number if value.is_number() => (Some(value.clone()), "must be number"),
        Kind::Number => {
            let of = |n| if whole(n) { json!(n as i64) } else { json!(n) };
            (number().map(of), "must be number")
        }
        Kind::Integer => {
            let n = number().filter(|n| whole(*n));
            (n.map(|n| json!(n as i64)), "must be integer")
        }
    };
    fits.ok_or(what)
}

/// The string `name` of a body that the server's schema asks for.
pub(super) fn asked<'a>(sent: &'a Value, name: &str) -> Result<&'a str, Box<Reply>> {
    let missing = || invalid(&format!("must have required property '{name}'"));
    sent[name].as_str().ok_or_else(missing)
}

/// FNV-1a of the UTF-8 bytes, 64 bits.
fn digest(text: &str) -> String {
    let step = |hash: u64, byte: u8| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325, step);
    format!("{hash:016x}")
}

fn is_quote(a: &Value) -> bool {
    a["message_link"].is_string()
}

/// `recursiveRemove` of `pinMessage.ts`: it gives a quote back, with the
/// quotes in it, and nothing for any other attachment.
fn pinned_part(a: &Value, deep: usize) -> Option<Value> {
    let mut a = a.clone();
    let part = a
        .as_object_mut()
        .filter(|a| a.contains_key("message_link"))?;
    match part.remove("attachments") {
        Some(Value::Array(inner)) if deep <= QUOTES => {
            let inner = inner.iter().filter_map(|a| pinned_part(a, deep + 1));
            part.insert("attachments".into(), inner.collect());
        }
        _ => {}
    }
    Some(a)
}

/// A message: the place of its room and its own in the room.
pub(super) type Place = (usize, usize);

impl World {
    /// The server knows these permissions too, each with the roles that have
    /// it, and tells the app of all it knows.
    pub fn allow(&self, more: &[(&str, &[&str])]) {
        let mut state = self.lock();
        let more = more.iter().map(
            |(id, roles)| json!({"_id": id, "roles": roles, "_updatedAt": "2026-12-01T08:00:00.000Z"}),
        );
        state.permissions.extend(more);
        let all = json!({"update": state.permissions, "remove": [], "success": true});
        let path = "/api/v1/permissions.listAll";
        state.mock.route("GET", path, Reply::json(200, all));
    }

    pub(super) fn route_changes(&self, mock: &MockRc) {
        for (name, change) in CHANGES {
            let world = self.clone();
            mock.route_fn("POST", &format!("/api/v1/{name}"), move |r| {
                world.change(
                    r,
                    |state| &mut state.changes,
                    |state| change(state, &r.json()),
                )
            });
        }
    }

    /// `GET /__mock/changes`: every request of [`CHANGES`] that came in, in
    /// order.
    pub fn changes(&self) -> Value {
        let state = self.lock();
        let all = state.changes.iter().map(|(_, entry)| entry);
        json!({"changes": all.collect::<Vec<_>>()})
    }

    /// Notes a request of [`CHANGES`] before anything answers it. One whose
    /// body did not come whole is left out.
    pub fn change_came(&self, r: &Request) {
        if !whole(r) {
            return;
        }
        let sent = r.json();
        let mut state = self.lock();
        let ids = [
            &sent["msgId"],
            &sent["messageId"],
            &sent["mid"],
            &sent["firstUnreadMessage"]["_id"],
        ];
        let id = ids.into_iter().find(|id| id.is_string());
        let id = id.cloned().unwrap_or_default();
        let mut rid = sent["roomId"].clone();
        if let Some((row, _)) = id.as_str().and_then(|id| state.find(id))
            && rid.is_null()
        {
            rid = json!(row.rid());
        }
        let what = r.path.rsplit(['.', '/']).next();
        let mut entry = json!({"what": what, "rid": rid, "id": id, "done": false,
                               "atMs": came(r).timestamp_millis()});
        if let Some(on) = sent["shouldReact"].as_bool() {
            entry["on"] = json!(on);
        }
        if let Some(text) = sent["text"].as_str() {
            entry["length"] = json!(text.encode_utf16().count());
            entry["digest"] = json!(digest(text));
        }
        if what == Some("update") {
            let said = state.judge_edit(&sent);
            merge(&mut entry, &said);
            if let Some(text) = said["text"].as_str() {
                entry["length"] = json!(text.encode_utf16().count());
                entry["digest"] = json!(digest(text));
            }
        }
        state.changes.push((r.at, entry));
    }

    /// Does what `r` asks for; its entry in `noted` says so.
    pub(super) fn change(
        &self,
        r: &Request,
        noted: fn(&mut State) -> &mut Noted,
        change: impl FnOnce(&mut State) -> Outcome,
    ) -> Reply {
        let mut state = self.lock();
        let Taken {
            mut answer,
            rid,
            news,
        } = match change(&mut state) {
            Ok(taken) => taken,
            Err(reply) => return *reply,
        };
        answer["success"] = json!(true);
        let reply = Reply::json(200, answer);
        if news.is_empty() {
            return reply;
        }
        let entry = noted(&mut state).iter_mut().find(|(at, _)| *at == r.at);
        if let Some((_, entry)) = entry {
            entry["done"] = json!(true);
            if entry["rid"].is_null() {
                entry["rid"] = json!(rid);
            }
            if entry["made"].is_boolean() {
                entry["made"] = json!(news.iter().any(|news| matches!(news, News::Made)));
            }
        }
        self.echoed(&state, reply, move |state| state.tell_news(&rid, &news))
    }

    /// `reply`, with `tell` run when the sockets hear ([`Echo`]).
    pub(super) fn echoed(
        &self,
        state: &MutexGuard<'_, State>,
        reply: Reply,
        tell: impl Fn(&State) + Send + Sync + 'static,
    ) -> Reply {
        match state.echo {
            Echo::Before => {
                tell(state);
                reply.no_sooner(Instant::now() + AHEAD)
            }
            Echo::After => {
                let world = self.clone();
                reply.then(move || tell(&world.lock()))
            }
            Echo::Never => reply,
        }
    }
}

/// The requests, each with the server's checks in the server's order.
impl State {
    fn react(&mut self, sent: &Value) -> Outcome {
        const METHOD: &str = "setReaction";
        let emoji = match asked(sent, "emoji") {
            Ok(emoji) => emoji,
            Err(missing) => sent["reaction"].as_str().ok_or(missing)?,
        };
        let at = self.message_named(sent)?;
        if emoji.is_empty() {
            let text = "The required \"emoji\" param is missing.";
            return Err(refused("error-emoji-param-not-provided", text).into());
        }
        let key = format!(":{}:", emoji.replace(':', ""));
        let m = self.at(at);
        if !knows_emoji(&key, m) {
            return Err(no("error-not-allowed", "Invalid emoji provided.", METHOD));
        }
        let me = self.people[0].user.clone();
        let has = reacted(m, &key, &me);
        let on = sent["shouldReact"].as_bool().unwrap_or(!has);
        if on == has {
            return Ok(self.taken(at, json!({}), vec![]));
        }
        let row = &self.rows[at.0];
        if !readable(row) {
            return Err(not_authorized(METHOD));
        }
        let lists = |key: &str| {
            let all = row.room[key].as_array();
            all.is_some_and(|all| all.contains(&json!(me.username)))
        };
        if lists("muted") {
            let text = "You have been muted and cannot speak in this room";
            return Err(thrown("error-not-allowed", text, json!({"rid": row.rid()})).into());
        }
        let closed = row.room["ro"] == true && row.room["reactWhenReadOnly"] != true;
        if closed && !self.may("post-readonly", at.0) && !lists("unmuted") {
            let error = "You can't send messages because the room is readonly.";
            return Err(failure(400, error).into());
        }
        let news = self.set_reaction(at, &me, &key, on);
        Ok(self.taken(at, json!({}), news))
    }

    fn update(&mut self, sent: &Value) -> Outcome {
        const METHOD: &str = "updateMessage";
        let (rid, id) = (asked(sent, "roomId")?, asked(sent, "msgId")?);
        let content = Some(&sent["content"]).filter(|content| content.is_object());
        // The schema has a sealed edit and a readable one, never both.
        let mut readable = ["text", "previewUrls", "customFields"].into_iter();
        if self.keys.is_some() && content.is_some() && readable.any(|key| sent.get(key).is_some()) {
            return Err(invalid("must match exactly one schema in oneOf"));
        }
        let text = match content {
            Some(_) => None,
            None => Some(asked(sent, "text")?),
        };
        let at = self.message_in(rid, id)?;
        let m = self.at(at);
        if content.is_some() && m["t"] != "e2e" {
            let error = "Only encrypted messages can have content updated.";
            return Err(failure(400, error).into());
        }
        let caption = m["attachments"][0]["description"].as_str();
        let before = caption.or(m["msg"].as_str()).unwrap_or_default();
        let always = !sent["previewUrls"].is_null() || !sent["customFields"].is_null();
        if text == Some(before) && !always {
            return Ok(self.taken(at, json!({"message": m}), vec![]));
        }
        let me = self.people[0].user.clone();
        let own = m["u"]["_id"] == *me.id && self.is_on("Message_AllowEditing");
        if !own && !self.may("edit-message", at.0) {
            let text = "Message editing not allowed";
            return Err(not(
                "error-action-not-allowed",
                text,
                METHOD,
                "Message_editing",
            ));
        }
        // Whole minutes, as `moment.diff` counts them.
        let (most, age) = self.age("Message_AllowEditing_BlockEditInMinutes", at);
        if most != 0 && age.num_minutes() >= most {
            let text = "Message editing is blocked";
            return Err(no("error-message-editing-blocked", text, METHOD));
        }
        // Whether a plain text may go into an encrypted room is asked of a new
        // message only.
        self.writable(rid, true)
            .map_err(|no| failure(400, no.error))?;

        let mut m = self.at(at).clone();
        if let Some(content) = content {
            m["content"] = content.clone();
            if sent["e2eMentions"].is_object() {
                m["e2eMentions"] = sent["e2eMentions"].clone();
            }
        } else if let Some(text) = text {
            if caption_of(&m) {
                m["attachments"][0]["description"] = json!(text);
                m["attachments"][0]["descriptionMd"] = paragraphs(text);
            } else {
                self.write(&mut m, text);
            }
        }
        let news = self.rewrite(at, m, &me.json());
        Ok(self.taken(at, json!({"message": self.at(at)}), news))
    }

    fn erase(&mut self, sent: &Value) -> Outcome {
        let (rid, id) = (asked(sent, "roomId")?, asked(sent, "msgId")?);
        let at = self.message_in(rid, id)?;
        self.may_erase(at)?;
        let m = self.at(at);
        let about = json!({"_id": m["_id"], "rid": m["rid"], "u": m["u"]});
        // A parent keeps its place.
        let keeps = m["tcount"].as_u64().is_some_and(|n| n > 0);
        let shown = keeps || self.mock.setting("Message_ShowDeletedStatus") == Some(json!(true));
        let mut news = self.leave_thread(at);
        let me = self.people[0].user.json();
        news.extend(self.take_out(at, shown, &me));
        let ts = self.now().timestamp_millis().to_string();
        let answer = json!({"_id": about["_id"], "ts": ts, "message": about});
        Ok(self.taken(at, answer, news))
    }

    fn pin(&mut self, sent: &Value) -> Outcome {
        const METHOD: &str = "pinMessage";
        let at = self.message_named(sent)?;
        self.may_pin(at, METHOD)?;
        let m = self.at(at);
        if m["pinned"] == true {
            return Ok(self.taken(at, json!({"message": m}), vec![]));
        }
        self.set_pinned(at, true);

        let now = iso(self.now());
        let n = self.next();
        let id = format!("{}-m{n}", self.rows[at.0].rid());
        let m = self.at(at);
        let who = m["u"]["username"].as_str().unwrap_or_default();
        let parts = m["attachments"].as_array().into_iter().flatten();
        // Each at the depth of its place in the list, as on the server, whose
        // `map` gives the place where the depth is expected.
        let parts = parts.enumerate().map(|(i, a)| json!(pinned_part(a, i)));
        let mut about = json!({"text": m["msg"], "author_name": who,
                               "author_icon": format!("/avatar/{who}"), "ts": m["ts"],
                               "attachments": parts.collect::<Vec<_>>()});
        let mut t = "message_pinned";
        if m["t"] == "e2e" {
            t = "message_pinned_e2e";
            about["content"] = m["content"].clone();
        }
        let line = json!({"_id": id, "t": t, "rid": m["rid"], "ts": now, "msg": "",
                          "u": self.people[0].user.json(), "groupable": false,
                          "attachments": [about], "_updatedAt": now});
        let r = &mut self.rows[at.0];
        r.messages.push(line.clone());
        // Counted, but no last message.
        let msgs = r.room["msgs"].as_u64().unwrap_or(0) + 1;
        merge(&mut r.room, &json!({"msgs": msgs, "_updatedAt": now}));
        // The server tells of the line only, not of the pinned message.
        let news = vec![News::Message(line["_id"].clone()), News::Room];
        Ok(self.taken(at, json!({"message": line}), news))
    }

    fn unpin(&mut self, sent: &Value) -> Outcome {
        const METHOD: &str = "unpinMessage";
        let at = self.message_named(sent)?;
        if self.is_on("Message_AllowPinning") && self.rows[at.0].sub.is_none() {
            let text = "Message you are unpinning was not found";
            return Err(not(
                "error-invalid-message",
                text,
                METHOD,
                "Message_pinning",
            ));
        }
        self.may_pin(at, METHOD)?;
        let news = self.set_pinned(at, false);
        Ok(self.taken(at, json!({}), news))
    }

    fn star(&mut self, sent: &Value, on: bool) -> Outcome {
        let at = self.message_named(sent)?;
        if !self.is_on("Message_AllowStarring") {
            let text = "Message starring not allowed";
            let kind = "error-action-not-allowed";
            return Err(not(kind, text, "starMessage", "Message_starring"));
        }
        let mine = json!({"_id": self.people[0].user.id});
        let stars = self.at(at)["starred"].as_array();
        let has = stars.is_some_and(|all| all.contains(&mine));
        // Somebody who is not in the room is told that it is done.
        if self.rows[at.0].sub.is_none() || has == on {
            return Ok(self.taken(at, json!({}), vec![]));
        }
        let news = self.both(at, |m| {
            let mut all = m["starred"].as_array().cloned().unwrap_or_default();
            all.retain(|star| *star != mine);
            if on {
                all.push(mine.clone());
            }
            m["starred"] = json!(all);
        });
        Ok(self.taken(at, json!({}), news))
    }

    fn mark_unread(&mut self, sent: &Value) -> Outcome {
        const METHOD: &str = "unreadMessages";
        const ACTION: &str = "Unread_messages";
        let first = &sent["firstUnreadMessage"]["_id"];
        let alone = sent.as_object().is_some_and(|all| all.len() == 1);
        if let Some(rid) = sent["roomId"].as_str().filter(|_| alone) {
            let row = self.rows.iter().position(|row| row.rid() == rid);
            // Its newest of any kind, also one of the user's own.
            let newest = row.and_then(|row| {
                let all = self.rows[row].messages.iter();
                Some((row, all.filter_map(place).max()?.0))
            });
            let Some((row, ts)) = newest else {
                let text = "There are no messages to mark unread";
                return Err(not("error-no-message-for-unread", text, METHOD, ACTION));
            };
            let there = self.rows[row].sub.is_some();
            let news = there.then(|| self.unread_from(row, ts));
            return Ok(self.taken((row, 0), json!({}), news.into_iter().collect()));
        }
        let Some(id) = first.as_str().filter(|_| alone) else {
            return Err(invalid("must have required property 'roomId'"));
        };
        let me = &self.people[0].user.id;
        let at = self
            .where_is(id)
            .filter(|at| self.at(*at)["u"]["_id"] != **me);
        let Some(at) = at else {
            let kind = "error-action-not-allowed";
            return Err(not(kind, "Not allowed", METHOD, ACTION));
        };
        let date = |v: &Value| v.as_str().and_then(time);
        let sub = self.rows[at.0].sub.as_ref();
        let (Some(seen), Some(ts)) = (sub.and_then(|s| date(&s["ls"])), date(&self.at(at)["ts"]))
        else {
            let kind = "error-subscription-not-found";
            return Err(not(kind, "Subscription not found", METHOD, ACTION));
        };
        let news = (ts < seen).then(|| self.unread_from(at.0, ts));
        Ok(self.taken(at, json!({}), news.into_iter().collect()))
    }
}

/// Whether the text of `m` is the caption of its first attachment.
fn caption_of(m: &Value) -> bool {
    m["attachments"][0]["description"].is_string()
}

/// Whether the server knows the emoji of `key`.
pub(super) fn knows_emoji(key: &str, m: &Value) -> bool {
    let name = key.trim_matches(':');
    USUAL.split_whitespace().any(|known| known == name)
        || OWN_EMOJI.contains(&name)
        || m["reactions"].get(key).is_some()
}

pub(super) fn reacted(m: &Value, key: &str, who: &User) -> bool {
    let all = m["reactions"][key]["usernames"].as_array();
    all.is_some_and(|all| all.contains(&json!(who.username)))
}

impl State {
    pub(super) fn taken(&self, (row, _): Place, answer: Value, news: Vec<News>) -> Taken {
        let rid = self.rows[row].rid().to_owned();
        Taken { answer, rid, news }
    }

    pub(super) fn at(&self, (row, i): Place) -> &Value {
        &self.rows[row].messages[i]
    }

    pub(super) fn where_is(&self, id: &str) -> Option<Place> {
        let mut all = self.rows.iter().enumerate();
        all.find_map(|(row, r)| Some((row, r.messages.iter().position(|m| m["_id"] == id)?)))
    }

    /// The message of a `messageId`.
    fn message_named(&self, sent: &Value) -> Result<Place, Box<Reply>> {
        let id = asked(sent, "messageId")?;
        if id.is_empty() {
            return Err(invalid("must NOT have fewer than 1 characters"));
        }
        let text = "The provided \"messageId\" does not match any existing message.";
        self.where_is(id)
            .ok_or_else(|| refused("error-message-not-found", text).into())
    }

    /// The message of a `msgId` and its `roomId`.
    fn message_in(&self, rid: &str, id: &str) -> Result<Place, Box<Reply>> {
        let Some(at) = self.where_is(id) else {
            let error = format!("No message found with the id of \"{id}\".");
            return Err(failure(400, &error).into());
        };
        if self.rows[at.0].rid() != rid {
            let error = "The room id provided does not match where the message is from.";
            return Err(failure(400, error).into());
        }
        Ok(at)
    }

    /// A setting that is on where a server does not set it.
    pub(super) fn is_on(&self, id: &str) -> bool {
        self.mock.setting(id) != Some(json!(false))
    }

    /// Whether the user has a permission in the room, by a role of their own
    /// or of their subscription.
    pub(super) fn may(&self, permission: &str, row: usize) -> bool {
        let sub = self.rows[row].sub.as_ref();
        self.may_as(permission, &self.record) || sub.is_some_and(|s| self.may_as(permission, s))
    }

    /// Whether one of the `roles` of `who` has the permission.
    pub(super) fn may_as(&self, permission: &str, who: &Value) -> bool {
        let of = self.permissions.iter().find(|p| p["_id"] == permission);
        let Some(allowed) = of.and_then(|p| p["roles"].as_array()) else {
            return false;
        };
        let roles = who["roles"].as_array();
        roles.is_some_and(|all| all.iter().any(|role| allowed.contains(role)))
    }

    /// The limit in minutes, 0 for none or for somebody it does not bind, and
    /// how old the message is by the scene's clock.
    fn age(&self, limit: &str, at: Place) -> (i64, TimeDelta) {
        let most = self.mock.setting(limit).and_then(|v| v.as_i64());
        let bound = !self.may("bypass-time-limit-edit-and-delete", at.0);
        let now = Utc::now() + self.shift.unwrap_or_default();
        let ts = self.at(at)["ts"].as_str().and_then(time);
        let most = most.filter(|_| bound).unwrap_or(0);
        (most, now - ts.unwrap_or(now))
    }

    /// `canDeleteMessageAsync`.
    fn may_erase(&self, at: Place) -> Result<(), Box<Reply>> {
        let row = &self.rows[at.0];
        let refusal = || Err(refused("error-action-not-allowed", "Not allowed").into());
        if !readable(row) {
            return refusal();
        }
        if self.may("force-delete-message", at.0) {
            return Ok(());
        }
        let me = &self.people[0].user;
        let own = self.at(at)["u"]["_id"] == *me.id && self.may("delete-own-message", at.0);
        let allowed = own || self.may("delete-message", at.0);
        if !allowed || !self.is_on("Message_AllowDeleting") {
            return refusal();
        }
        let (most, age) = self.age("Message_AllowDeleting_BlockDeleteInMinutes", at);
        if most != 0 {
            // `Math.round` of the minutes. Where there is a limit the server
            // does not look at a read-only room any more.
            let minutes = (age.num_milliseconds() + 30_000).div_euclid(60_000);
            return if minutes <= most { Ok(()) } else { refusal() };
        }
        let unmuted = row.room["unmuted"].as_array();
        let unmuted = unmuted.is_some_and(|all| all.contains(&json!(me.username)));
        if row.room["ro"] == true && !self.may("post-readonly", at.0) && !unmuted {
            let error = "You can't delete messages because the room is readonly.";
            return Err(failure(400, error).into());
        }
        Ok(())
    }

    fn may_pin(&self, at: Place, method: &str) -> Result<(), Box<Reply>> {
        if !self.is_on("Message_AllowPinning") {
            let text = "Message pinning not allowed";
            return Err(not(
                "error-action-not-allowed",
                text,
                method,
                "Message_pinning",
            ));
        }
        if !self.may("pin-message", at.0) || !readable(&self.rows[at.0]) {
            return Err(not_authorized(method));
        }
        Ok(())
    }

    /// Changes the message, and its copy where it is the room's last one. The
    /// server tells of the room first.
    fn both(&mut self, (row, i): Place, change: impl Fn(&mut Value)) -> Vec<News> {
        let now = iso(self.now());
        let Row { room, messages, .. } = &mut self.rows[row];
        let m = &mut messages[i];
        change(m);
        m["_updatedAt"] = json!(now);
        let mut news = vec![News::Message(m["_id"].clone())];
        if room["lastMessage"]["_id"] == m["_id"] {
            change(&mut room["lastMessage"]);
            room["_updatedAt"] = json!(now);
            news.insert(0, News::Room);
        }
        news
    }

    /// `who` gives a reaction or takes it back.
    pub(super) fn set_reaction(&mut self, at: Place, who: &User, key: &str, on: bool) -> Vec<News> {
        let mut all = self.at(at)["reactions"].clone();
        if !all.is_object() {
            all = json!({});
        }
        let mut names = all[key]["usernames"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        names.retain(|name| *name != *who.username);
        if on {
            names.push(json!(who.username));
        }
        if names.is_empty() {
            all.as_object_mut().map(|all| all.remove(key));
        } else {
            all[key] = json!({"usernames": names});
            if self.mock.setting("UI_Use_Real_Name") == Some(json!(true)) {
                let real = |name: &Value| {
                    let person = name.as_str().and_then(|name| self.person(name));
                    person.map_or(name.clone(), |i| json!(self.people[i].user.shown()))
                };
                all[key]["names"] = names.iter().map(real).collect();
            }
        }
        let mut news = self.both(at, |m| {
            if all == json!({}) {
                m.as_object_mut().map(|m| m.remove("reactions"));
            } else {
                m["reactions"] = all.clone();
            }
        });
        // The room's copy changes without a word.
        news.retain(|news| matches!(news, News::Message(_)));
        news
    }

    fn set_pinned(&mut self, at: Place, on: bool) -> Vec<News> {
        let me = &self.people[0].user;
        let by = json!({"_id": me.id, "username": me.username});
        // Also a pin that is taken away has the time and who did it.
        let change = json!({"pinned": on, "pinnedAt": iso(self.now()), "pinnedBy": by});
        self.both(at, |m| merge(m, &change))
    }

    /// Gives `m` another text: a paragraph for each line, with the mention of
    /// the user and the quotes at its start.
    fn write(&self, m: &mut Value, text: &str) {
        merge(m, &texts(text));
        if text.is_empty() {
            m.as_object_mut().map(|m| m.remove("md"));
        }
        drop_quotes(m);
        self.marks(m, text);
    }

    /// Puts `m`, edited by `by`, in the message's place.
    pub(super) fn rewrite(&mut self, (row, i): Place, mut m: Value, by: &Value) -> Vec<News> {
        let now = iso(self.now());
        let by = json!({"_id": by["_id"], "username": by["username"]});
        merge(
            &mut m,
            &json!({"editedAt": now, "editedBy": by, "_updatedAt": now}),
        );
        let mut news = vec![News::Message(m["_id"].clone())];
        if m["tmid"].is_string() {
            news.push(News::Message(m["tmid"].clone()));
        }
        self.rows[row].messages[i] = m.clone();
        if self.rows[row].room["lastMessage"]["_id"] == m["_id"] {
            let now = iso(self.now());
            let room = &mut self.rows[row].room;
            merge(room, &json!({"lastMessage": m, "_updatedAt": now}));
            news.push(News::Room);
        }
        news
    }

    /// `deleteThreadMessage`: the parent of a reply has one less, and its
    /// thread is unread no more.
    pub(super) fn leave_thread(&mut self, at: Place) -> Vec<News> {
        let tmid = self.at(at)["tmid"].clone();
        if tmid.is_null() {
            return vec![];
        }
        let mut news = vec![];
        let sub = self.rows[at.0].sub.clone().unwrap_or_default();
        let unread = sub["tunread"].as_array();
        if unread.is_some_and(|all| all.contains(&tmid)) {
            self.update_sub(at.0, &without_thread(&sub, &tmid));
            news.push(News::Subscription);
        }
        let now = iso(self.now());
        let mut all = self.rows[at.0].messages.iter_mut();
        if let Some(parent) = all.find(|m| m["_id"] == tmid) {
            let count = parent["tcount"].as_u64().unwrap_or(0).saturating_sub(1);
            merge(parent, &json!({"tcount": count, "_updatedAt": now}));
            if count == 0 {
                news.push(News::Message(tmid));
            }
        }
        news
    }

    /// The message goes, or stays as "message removed" by `by` (`shown`). The
    /// room has one less either way. Its files go too, but for those of a
    /// message with replies.
    pub(super) fn take_out(&mut self, (row, i): Place, shown: bool, by: &Value) -> Vec<News> {
        let now = self.now();
        let by = json!({"_id": by["_id"], "username": by["username"]});
        let m = self.at((row, i));
        if m["tcount"].as_u64().is_none_or(|n| n == 0) {
            let files = m["files"].as_array().into_iter().flatten();
            let files: Vec<_> = files.map(|f| f["_id"].clone()).collect();
            self.drop_files(&files);
        }
        let r = &mut self.rows[row];
        let id = r.messages[i]["_id"].clone();
        let mut news = vec![News::Room];
        if shown {
            let m = &mut r.messages[i];
            merge(
                m,
                &json!({"msg": "", "t": "rm", "urls": [], "mentions": [], "attachments": [],
                        "reactions": {}, "editedAt": iso(now), "editedBy": by,
                        "_updatedAt": iso(now)}),
            );
            for key in ["md", "blocks", "tshow"] {
                m.as_object_mut().map(|m| m.remove(key));
            }
            news.push(News::Message(id.clone()));
        } else {
            r.messages.remove(i);
            self.deleted.push((r.rid().to_owned(), id.clone(), now));
            news.insert(0, News::Deleted(id.clone()));
        }
        if r.room["lastMessage"]["_id"] == id {
            r.set_last();
        }
        let msgs = r.room["msgs"].as_u64().unwrap_or(0).saturating_sub(1);
        merge(&mut r.room, &json!({"msgs": msgs, "_updatedAt": iso(now)}));
        news
    }

    /// The room is unread from the message of the time `ts` on.
    pub(super) fn unread_from(&mut self, row: usize, ts: DateTime<Utc>) -> News {
        let before = iso(ts - TimeDelta::milliseconds(1));
        let change = json!({"alert": true, "open": true, "unread": 1, "ls": before});
        self.update_sub(row, &change);
        News::Subscription
    }

    /// Tells `news` of the room with the records as they are now.
    pub(super) fn tell_news(&self, rid: &str, news: &[News]) {
        let Some(row) = self.rows.iter().position(|row| row.rid() == rid) else {
            self.tell_gone(news);
            return;
        };
        if let [News::Left(went)] = news {
            self.tell_room("updated", &went.room);
            self.tell_message_to(row, &went.line, true);
            if let Some(m) = &went.parent {
                self.tell_parent(m);
            }
            self.tell_sub("removed", &went.sub);
            return;
        }
        if !readable(&self.rows[row]) {
            return;
        }
        let Row {
            room,
            sub,
            messages,
            ..
        } = &self.rows[row];
        for one in news {
            match one {
                // One that was deleted meanwhile is not told.
                News::Message(id) => {
                    if let Some(m) = messages.iter().find(|m| m["_id"] == *id) {
                        self.tell_message(row, m);
                    }
                }
                News::Deleted(id) => {
                    let event = format!("{rid}/deleteMessage");
                    let args = json!([{"_id": id}]);
                    self.mock.stream("stream-notify-room", &event, args);
                }
                News::Subscription => {
                    if let Some(sub) = sub {
                        self.tell_sub("updated", sub);
                    }
                }
                News::Saved(sub) => self.tell_sub("updated", sub),
                News::Parent(m) => self.tell_parent(m),
                News::Room if sub.is_some() => self.tell_room("updated", room),
                News::Elsewhere(rid) => self.tell_elsewhere(rid),
                News::Room | News::Left(_) | News::Gone(_) => {}
                News::Made | News::Joined => {
                    if let Some(sub) = sub {
                        self.tell_sub("inserted", sub);
                        self.tell_room("inserted", room);
                    }
                }
                News::Role(change) => {
                    let args = json!([change]);
                    self.mock
                        .stream("stream-notify-logged", "roles-change", args);
                }
            }
        }
    }

    /// Of `news` what there is to say of a room that was deleted.
    fn tell_gone(&self, news: &[News]) {
        for one in news {
            match one {
                News::Gone(sub) => self.tell_sub("removed", sub),
                News::Parent(m) => self.tell_parent(m),
                News::Elsewhere(rid) => self.tell_elsewhere(rid),
                _ => {}
            }
        }
    }

    fn tell_elsewhere(&self, rid: &str) {
        if let Some(row) = self.room(rid).filter(|row| row.sub.is_some()) {
            self.tell_room("updated", &row.room);
        }
    }

    /// Tells of `m` in the room that it stands in.
    fn tell_parent(&self, m: &Value) {
        let row = self.rows.iter().position(|row| m["rid"] == row.rid());
        if let Some(row) = row.filter(|row| readable(&self.rows[*row])) {
            self.tell_message(row, m);
        }
    }
}

/// The fields of a message with this text and no markup.
pub(super) fn texts(text: &str) -> Value {
    json!({"msg": text, "md": paragraphs(text), "mentions": [], "channels": [], "urls": []})
}

/// The quotes were links of the old text.
pub(super) fn drop_quotes(m: &mut Value) {
    if let Some(all) = m.get_mut("attachments").and_then(Value::as_array_mut) {
        all.retain(|a| !is_quote(a));
    }
}
