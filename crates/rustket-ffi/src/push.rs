//! Push notifications, the app's side: the device's push token the host
//! hands in (`Rustket.set_push_token`, `clear_push_token`), which every
//! signed-in account registers with its server (`account::push`), and the
//! reading of an incoming push (`Rustket.push_note` for a data map,
//! `Rustket.push_note_apple` for a notification of Apple's push service, both
//! through [`read_note`], the one place that decides which account a push is
//! for).
//!
//! The token is treated as an auth token: kept in memory only, in a type
//! without `Debug`, never in a snapshot, an error text or a log line.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::oneshot;

use rocketchat::ServerUrl;
use rocketchat::models::without_quote_links;
use rustket_core::config::AppConfig;
use serde_json::Value;

use crate::account::Cmd;
use crate::account::push::PushCmd;
use crate::dto::push::{PushNote, PushNoteKind, PushTokenKind};
use crate::dto::rich::MAX_URL_LEN;
use crate::dto::room_list::RoomKind;
use crate::dto::text::{
    MAX_ID_LEN, MAX_LABEL, MAX_LINE, is_blank, label, line, shown_label, shown_name,
};
use crate::{FfiError, Rustket};

/// The longest token value taken, in bytes.
pub(crate) const MAX_TOKEN: usize = 4096;
/// The longest app name taken, in bytes.
pub(crate) const MAX_APP_NAME: usize = 256;
/// The largest push data read, in bytes (keys and values; Firebase allows
/// 4 KiB).
pub(crate) const MAX_DATA: usize = 8 * 1024;
/// The longest `notId` read, in bytes (an `i32` and its sign: 11).
const MAX_GROUP_LEN: usize = 16;

/// The device's push token as the host gave it. No `Debug`, no `Clone`:
/// shared as an `Arc`, compared with [`Self::same`].
pub(crate) struct DeviceToken {
    pub(crate) kind: PushTokenKind,
    pub(crate) value: String,
    pub(crate) app_name: String,
}

impl DeviceToken {
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.kind == other.kind && self.value == other.value && self.app_name == other.app_name
    }
}

/// The token the host holds now. Its mutex is a leaf: held only to read or
/// replace the `Arc`.
#[derive(Default)]
pub(crate) struct PushShared {
    token: Mutex<Option<Arc<DeviceToken>>>,
}

impl PushShared {
    pub(crate) fn token(&self) -> Option<Arc<DeviceToken>> {
        self.token
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replaces the token; the old one is dropped after the lock.
    fn replace(&self, token: Option<Arc<DeviceToken>>) {
        let old = std::mem::replace(
            &mut *self.token.lock().unwrap_or_else(PoisonError::into_inner),
            token,
        );
        drop(old);
    }
}

fn check_arg(value: &str, max: usize, what: &str) -> Result<(), FfiError> {
    if value.is_empty() {
        return Err(FfiError::invalid_argument(format!("the {what} is empty")));
    }
    if value.len() > max {
        return Err(FfiError::invalid_argument(format!(
            "the {what} is longer than {max} bytes"
        )));
    }
    Ok(())
}

impl Rustket {
    /// Every account's actor reads the app's token again; the receivers
    /// answer once each has published the state that shows it (an actor that
    /// is gone drops its sender).
    fn tell_accounts(&self) -> Vec<oneshot::Receiver<()>> {
        let mut waits = Vec::new();
        for a in self.shared.account_handles() {
            let (tx, rx) = oneshot::channel();
            if a.send(Cmd::Push(PushCmd::TokenChanged(Some(tx)))).is_ok() {
                waits.push(rx);
            }
        }
        waits
    }
}

/// Waits for the actors' answers; a cancelled caller stops only the wait.
async fn published(waits: Vec<oneshot::Receiver<()>>) {
    for rx in waits {
        let _ = rx.await;
    }
}

#[uniffi::export]
impl Rustket {
    /// The device's push token, from the platform's push service (`Fcm` on
    /// Android, `Apns` on iOS), and the app's name as the push gateway knows
    /// it. Kept in memory only: give it again at every start, and whenever the
    /// platform renews it. Every signed-in account registers it with its
    /// server, unless that one sends through Rocket.Chat's own gateway
    /// (`AccountSnapshot.push`): at once when it has a session, else at its
    /// next session start; again at every session start (at most once an hour
    /// for the same token and login). `InvalidArgument`, changing nothing, for
    /// an empty value or app name, a value longer than 4096 bytes or an app
    /// name longer than 256. The token is stored and the accounts are told
    /// before the call first waits; it returns once every account's state
    /// shows the token (`Waiting`, `Registered`, `Failed`, `ServerOff`,
    /// `OfficialGateway`), never waiting for a server. A cancelled call stops
    /// only that wait.
    pub async fn set_push_token(
        &self,
        kind: PushTokenKind,
        value: String,
        app_name: String,
    ) -> Result<(), FfiError> {
        check_arg(&value, MAX_TOKEN, "push token")?;
        check_arg(&app_name, MAX_APP_NAME, "app name")?;
        let token = DeviceToken {
            kind,
            value,
            app_name,
        };
        if !self.shared.push.token().is_some_and(|t| t.same(&token)) {
            self.shared.push.replace(Some(Arc::new(token)));
        }
        published(self.tell_accounts()).await;
        Ok(())
    }

    /// Forgets the device's push token (the user turned pushes off, or the
    /// platform withdrew the token): each signed-in account removes it from
    /// its server, at once with a session, else in its next one; a removal
    /// that failed is tried again in the next session. Only this process
    /// remembers that (the token is never written to the disk), so a host
    /// also deletes the token at the platform. The server forgets it anyway
    /// when the login ends. Every account's `push.status` becomes `NoToken`
    /// at once. As `set_push_token`, it returns once every account's state
    /// shows it.
    pub async fn clear_push_token(&self) {
        if self.shared.push.token().is_some() {
            self.shared.push.replace(None);
        }
        published(self.tell_accounts()).await;
    }

    /// Reads the data of an incoming push (the platform's data map, every
    /// value a string) into what to show and which account it is for.
    /// Synchronous: no network, no session started; works while suspended,
    /// before the accounts are restored and before `start` (also when that
    /// failed): while the config is not loaded, the configured servers come
    /// from the one early read of its file that `app_settings` makes (a file
    /// it cannot read has none), by the same rules. The account is the one
    /// whose address is the push's `host` and whose user its `userId`; when
    /// there is none, the only one here with that user, if `host` is the
    /// address its server named as its own at the account's last sync and
    /// no other server's here. `None` when the data is not
    /// a push of ours to show: more than 8 KiB in all; an `ejson` that is
    /// not a JSON object or whose `host` is no server address; no such
    /// account (a signed-out account, whose config
    /// entry has no user, gets none, nor does one being removed; one waiting
    /// for a new sign-in after its stored token was missing keeps its user
    /// and does); no `userId` (an
    /// empty one counts as absent) unless exactly one account with a user is
    /// configured here, on any server, and `host` is one of its two addresses; a map
    /// without `ejson` that has neither a title nor a text; a video call's
    /// push (`notificationType` `videoconf`) that says the ringing is over (a
    /// `status` other than 0: somebody joined, or it was given up), or a voice
    /// call's (`voip`) that is not its ringing (`type` `incoming_call`): no
    /// news to show. A call that rings is an ordinary `Message` note. The
    /// note is untrusted input even when it names an account: whoever holds the
    /// device token can send one.
    pub fn push_note(&self, data: HashMap<String, String>) -> Option<PushNote> {
        read_note(&data, || self.push_accounts())
    }

    /// Reads a notification of Apple's push service: its `userInfo` as JSON,
    /// at most 8 KiB. Taken are `aps.alert` (a dictionary with `title` and
    /// `body`, or the text alone), `ejson`, `userId` and `notId`, without one
    /// `aps.thread-id`; from there everything is as in `push_note`, the choice
    /// of the account and the `None`s included. A text the system looks up by
    /// itself (`loc-key`) gives none. `None` too for what is no JSON object,
    /// and for an `ejson` or a `userId` that is there and no string. `sent`,
    /// which Rustket's gateway adds, is the note's `sent_ms`.
    pub fn push_note_apple(&self, user_info: String) -> Option<PushNote> {
        read_apple(&user_info, || self.push_accounts())
    }

    /// Whether a push can be for anybody here: an account with a user is
    /// configured, by the same rules and from the same source as `push_note`
    /// (before `start` the early read; false for a file it cannot read).
    /// Synchronous. Without one a host shows no notice of its own about
    /// pushes it could not read or never got.
    pub fn push_expected(&self) -> bool {
        self.push_accounts().iter().any(PushAccount::gets_pushes)
    }
}

impl Rustket {
    /// Every configured server, for [`account_of`].
    fn push_accounts(&self) -> Vec<PushAccount> {
        let mut list = self
            .shared
            .config
            .read(push_accounts)
            .unwrap_or_else(|_| self.early_settings.push_accounts(&self.dirs.config_dir));
        let removing = self.shared.removing_lock();
        for a in &mut list {
            a.leaving = removing.iter().any(|sid| sid.as_str() == a.id);
        }
        list
    }
}

/// A configured server as [`account_of`] looks at it.
#[derive(Clone)]
pub(crate) struct PushAccount {
    /// `Account.server_id`.
    id: String,
    /// The server's normalised address.
    url: String,
    /// `ServerEntry.site_url`.
    site_url: Option<String>,
    /// `None`: signed out.
    user: Option<String>,
    /// Its removal has begun.
    leaving: bool,
    /// `PushNote.account_name`.
    name: String,
}

impl PushAccount {
    /// Whether a push can be for it.
    fn gets_pushes(&self) -> bool {
        self.user.is_some() && !self.leaving
    }

    fn is_at(&self, host: &str) -> bool {
        self.url == host || self.site_url.as_deref() == Some(host)
    }
}

/// The account of `list` a push of the server `host` (normalised) for `user`
/// is for.
///
/// The account's own address goes first. The address a server names as its
/// own is a claim that nothing proves, and the kept one may be out of date, so
/// it counts only where no other server here can be meant: `user` is that of
/// one account alone, and `host` is neither address of another entry, a
/// signed-out one included.
fn account_of(list: Vec<PushAccount>, host: &str, user: Option<&str>) -> Option<PushAccount> {
    let one = |of: &dyn Fn(&PushAccount) -> bool| {
        let mut found = list.iter().enumerate().filter(|(_, a)| of(a));
        match (found.next(), found.next()) {
            (Some((i, _)), None) => Ok(Some(i)),
            (None, _) => Ok(None),
            _ => Err(()),
        }
    };
    let named = |i: usize| {
        let elsewhere = |(j, a): (usize, &PushAccount)| j != i && a.is_at(host);
        list[i].gets_pushes()
            && list[i].site_url.as_deref() == Some(host)
            && !list.iter().enumerate().any(elsewhere)
    };
    let at = match user {
        Some(user) => {
            let is_user = |a: &PushAccount| a.user.as_deref() == Some(user);
            match one(&|a| a.gets_pushes() && a.url == host && is_user(a)).ok()? {
                Some(i) => i,
                None => one(&is_user).ok()?.filter(|i| named(*i))?,
            }
        }
        // Nothing says whom it is for: taken only when there is no choice.
        None => one(&PushAccount::gets_pushes)
            .ok()?
            .filter(|i| list[*i].url == host || named(*i))?,
    };
    list.into_iter().nth(at)
}

/// The servers of `config` for [`account_of`].
pub(crate) fn push_accounts(config: &AppConfig) -> Vec<PushAccount> {
    // Compared as the app shows them (`AccountInfo.name`).
    let names: Vec<_> = config
        .servers
        .iter()
        .map(|e| shown_label(&e.display_name))
        .collect();
    config
        .servers
        .iter()
        .zip(&names)
        .map(|(e, shown)| {
            let name = Some(shown)
                .filter(|n| names.iter().filter(|other| other == n).count() == 1)
                .and_then(|n| some(label(n, MAX_LABEL)));
            PushAccount {
                id: e.id.as_str().to_owned(),
                url: e.url.clone(),
                site_url: e.site_url.clone(),
                user: e.user_id.clone().filter(|u| !u.is_empty()),
                leaving: false,
                name: name.unwrap_or_else(|| label(&e.url, MAX_LABEL)),
            }
        })
        .collect()
}

/// [`Rustket::push_note`]: `accounts` gives every configured server.
pub(crate) fn read_note(
    data: &HashMap<String, String>,
    accounts: impl FnOnce() -> Vec<PushAccount>,
) -> Option<PushNote> {
    let mut size = 0usize;
    for (k, v) in data {
        size = size.saturating_add(k.len()).saturating_add(v.len());
        if size > MAX_DATA {
            return None;
        }
    }
    let top = |key: &str| data.get(key).map(String::as_str);
    let title = top("title").and_then(|t| some(label(t, MAX_LABEL)));
    // The server sends the message's source: without the link of a quote.
    let text = top("message").and_then(|t| some(line(&without_quote_links(t), MAX_LINE)));
    let group = top("notId").map_or(0, group_of);
    let Some(ejson) = top("ejson") else {
        if title.is_none() && text.is_none() {
            return None;
        }
        return Some(PushNote {
            account_id: None,
            account_name: None,
            kind: PushNoteKind::Plain,
            room_id: None,
            room_kind: None,
            room_name: None,
            thread_id: None,
            message_id: None,
            sender_name: None,
            sender_username: None,
            encrypted: false,
            title,
            text,
            group,
            call: false,
            in_thread: false,
            user_id: None,
            sent_ms: None,
        });
    };
    let Ok(Value::Object(e)) = serde_json::from_str::<Value>(&mend_surrogates(ejson)) else {
        return None;
    };
    let field = |key: &str| e.get(key).and_then(Value::as_str);
    // The end of a ringing (the call was joined or given up): not news.
    let ended = |status: &Value| status.as_f64().is_some_and(|s| s != 0.0);
    if field("notificationType") == Some("videoconf") && e.get("status").is_some_and(ended) {
        return None;
    }
    // The end of a voice call (answered elsewhere, given up): no news either.
    if field("notificationType") == Some("voip") && field("type") != Some("incoming_call") {
        return None;
    }
    let host = field("host").filter(|h| h.len() <= MAX_URL_LEN)?;
    let url = ServerUrl::parse(host).ok()?;
    // An empty `userId` counts as absent.
    let user = match top("userId").filter(|u| !u.is_empty()) {
        Some(u) => Some(id(u)?),
        None => None,
    };
    let account = account_of(accounts(), url.as_str(), user)?;
    let kind = if field("notificationType") == Some("message-id-only") {
        PushNoteKind::IdOnly
    } else {
        PushNoteKind::Message
    };
    let sender = e.get("sender").and_then(Value::as_object);
    let sender_field = |key: &str| sender.and_then(|s| s.get(key)).and_then(Value::as_str);
    let name = |n: &str| some(label(n, MAX_LABEL));
    let owned_id = |s: &str| id(s).map(str::to_owned);
    // In a channel the server puts the sender before the words: a name, which
    // does not turn the line.
    let named = [
        field("senderName"),
        sender_field("name"),
        sender_field("username"),
    ];
    let text = top("message").map(without_quote_links).and_then(|t| {
        let said = named.into_iter().flatten().find_map(|n| {
            let said = t.strip_prefix(n)?;
            let words = said.strip_prefix(": ").filter(|_| !n.is_empty())?;
            // One of which nothing is seen gives way to the username.
            let shown = [Some(n), sender_field("username")];
            Some(match shown.into_iter().flatten().find(|n| !is_blank(n)) {
                Some(n) => format!("{}{said}", shown_name(n)),
                None => words.to_owned(),
            })
        });
        some(line(said.as_deref().unwrap_or(&t), MAX_LINE))
    });
    Some(PushNote {
        account_id: Some(account.id),
        account_name: Some(account.name),
        kind,
        room_id: field("rid").and_then(owned_id),
        room_kind: field("type").and_then(room_kind),
        room_name: field("name").and_then(name),
        thread_id: field("tmid").and_then(owned_id),
        message_id: field("messageId").and_then(owned_id),
        sender_name: field("senderName")
            .and_then(name)
            .or_else(|| sender_field("name").and_then(name)),
        sender_username: sender_field("username").and_then(owned_id),
        encrypted: field("messageType") == Some("e2e"),
        title,
        text,
        group,
        // Those that end a ringing are none (above).
        call: matches!(field("notificationType"), Some("videoconf" | "voip")),
        in_thread: e
            .get("tmid")
            .is_some_and(|t| !t.is_null() && t.as_str() != Some("")),
        user_id: account.user,
        sent_ms: None,
    })
}

/// [`Rustket::push_note_apple`]: `accounts` gives every configured server.
fn read_apple(user_info: &str, accounts: impl FnOnce() -> Vec<PushAccount>) -> Option<PushNote> {
    let (data, sent_ms) = apple_data(user_info)?;
    let note = read_note(&data, accounts)?;
    Some(PushNote { sent_ms, ..note })
}

/// The data map of a push (`read_note`) made of a notification's `userInfo`
/// ([`Rustket::push_note_apple`]), and the time it was sent.
fn apple_data(user_info: &str) -> Option<(HashMap<String, String>, Option<i64>)> {
    if user_info.len() > MAX_DATA {
        return None;
    }
    let Ok(Value::Object(mut info)) = serde_json::from_str(&mend_surrogates(user_info)) else {
        return None;
    };
    let mut data = HashMap::new();
    // Whom the push is for: never read past a value that is there and no text.
    for key in ["ejson", "userId"] {
        match info.remove(key) {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) => {
                data.insert(key.to_owned(), s);
            }
            Some(_) => return None,
        }
    }
    let mut take = |key: &str, value: Option<Value>| {
        if let Some(Value::String(s)) = value {
            data.insert(key.to_owned(), s);
        }
    };
    let mut aps = match info.remove("aps") {
        Some(Value::Object(aps)) => aps,
        _ => serde_json::Map::new(),
    };
    match aps.remove("alert") {
        Some(Value::Object(mut alert)) => {
            take("title", alert.remove("title"));
            take("message", alert.remove("body"));
        }
        text => take("message", text),
    }
    let group = match info.remove("notId") {
        Some(Value::Number(n)) => Some(Value::String(n.to_string())),
        Some(Value::String(s)) => Some(Value::String(s)),
        _ => aps.remove("thread-id"),
    };
    take("notId", group);
    let sent = info.get("sent").and_then(Value::as_str).and_then(sent_of);
    Some((data, sent))
}

/// The end of the year 9999, in milliseconds since 1970.
const MAX_SENT_MS: i64 = 253_402_300_799_999;

/// The gateway's `sent`: digits alone, a time after 1970 and before the year
/// 10000.
fn sent_of(s: &str) -> Option<i64> {
    let digits = s.len() <= 15 && s.bytes().all(|b| b.is_ascii_digit());
    let ms = digits.then(|| s.parse().ok()).flatten()?;
    (1..=MAX_SENT_MS).contains(&ms).then_some(ms)
}

/// `s` when something of it is left.
fn some(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

/// An id, never cut: absent when empty or longer than [`MAX_ID_LEN`].
fn id(s: &str) -> Option<&str> {
    (!s.is_empty() && s.len() <= MAX_ID_LEN).then_some(s)
}

fn room_kind(t: &str) -> Option<RoomKind> {
    match t {
        "c" => Some(RoomKind::Channel),
        "p" => Some(RoomKind::Private),
        "d" => Some(RoomKind::Direct),
        "l" => Some(RoomKind::Omnichannel),
        _ => None,
    }
}

/// `notId` as a 32-bit integer; 0 when it is none.
fn group_of(s: &str) -> i32 {
    if s.len() > MAX_GROUP_LEN {
        return 0;
    }
    s.trim().parse::<i32>().unwrap_or(0)
}

/// `json` with every escaped lone UTF-16 surrogate (`\ud800` without its
/// pair, which JavaScript's `JSON.stringify` writes for a broken name) made
/// `\ufffd`: the JSON parser refuses them, and the push would be lost.
fn mend_surrogates(json: &str) -> Cow<'_, str> {
    fn hex4(b: &[u8], at: usize) -> Option<u32> {
        let digits = b.get(at..at + 4)?;
        let s = std::str::from_utf8(digits).ok()?;
        u32::from_str_radix(s, 16).ok()
    }
    let lead = |c: u32| (0xD800..=0xDBFF).contains(&c);
    let trail = |c: u32| (0xDC00..=0xDFFF).contains(&c);
    if !json.contains("\\u") {
        return Cow::Borrowed(json);
    }
    let b = json.as_bytes();
    let mut out = String::new();
    let (mut i, mut kept) = (0, 0);
    while i < b.len() {
        if b[i] != b'\\' {
            i += 1;
            continue;
        }
        if b.get(i + 1) != Some(&b'u') {
            i += 2;
            continue;
        }
        let Some(c) = hex4(b, i + 2) else {
            i += 2;
            continue;
        };
        if lead(c)
            && b.get(i + 6) == Some(&b'\\')
            && b.get(i + 7) == Some(&b'u')
            && hex4(b, i + 8).is_some_and(trail)
        {
            i += 12;
            continue;
        }
        if !lead(c) && !trail(c) {
            i += 6;
            continue;
        }
        out.push_str(&json[kept..i]);
        out.push_str("\\ufffd");
        i += 6;
        kept = i;
    }
    if kept == 0 {
        return Cow::Borrowed(json);
    }
    out.push_str(&json[kept..]);
    Cow::Owned(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use rustket_core::config::{ServerEntry, ServerId};
    use serde_json::json;

    use super::*;

    const HOST: &str = "https://chat.example.com";

    /// `read_note` with one configured server at [`HOST`], user `u1`.
    fn note(data: &[(&str, String)]) -> Option<PushNote> {
        note_on(data, &[("s1", Some("u1"))])
    }

    fn note_on(data: &[(&str, String)], list: &[(&str, Option<&str>)]) -> Option<PushNote> {
        let map: HashMap<String, String> = data
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect();
        let list: Vec<_> = list.iter().map(|(sid, uid)| (*sid, HOST, *uid)).collect();
        read_note(&map, || push_accounts(&config(&list)))
    }

    /// A config of (server id, address, user id), each server named by its id.
    fn config(list: &[(&str, &str, Option<&str>)]) -> AppConfig {
        let mut c = AppConfig::default();
        for (sid, url, uid) in list {
            c.servers.push(ServerEntry {
                id: ServerId((*sid).to_owned()),
                url: (*url).to_owned(),
                display_name: format!("name of {sid}"),
                user_id: uid.map(str::to_owned),
                ..Default::default()
            });
        }
        c
    }

    fn ejson(fields: Value) -> (&'static str, String) {
        let mut e = json!({"host": HOST});
        for (k, v) in fields.as_object().unwrap() {
            e[k] = v.clone();
        }
        ("ejson", e.to_string())
    }

    fn full() -> Vec<(&'static str, String)> {
        vec![
            ejson(json!({
                "rid": "r1", "type": "p", "name": "dev", "messageId": "m1", "tmid": "t1",
                "messageType": "e2e", "notificationType": "message",
                "sender": {"_id": "u2", "username": "bob", "name": "Bob B"},
                "senderName": "Bob"})),
            ("title", "dev".to_owned()),
            ("message", "hello\nthere".to_owned()),
            ("notId", "-7".to_owned()),
            ("msgcnt", "1".to_owned()),
            ("soundname", "default".to_owned()),
        ]
    }

    /// The push of a ringing call is an ordinary note; the ones that say it
    /// stopped ringing (joined, given up) are none.
    #[test]
    fn the_end_of_a_ringing_is_no_note() {
        let call = |status: Value| {
            let mut fields = json!({"rid": "r1", "type": "d", "notificationType": "videoconf",
                                    "callId": "c1"});
            if !status.is_null() {
                fields["status"] = status;
            }
            let title = ("title", "bob".to_owned());
            note(&[ejson(fields), title, ("message", "Video conference".into())])
        };
        for ringing in [json!(0), Value::Null, json!("4")] {
            let n = call(ringing).unwrap();
            assert_eq!(n.kind, PushNoteKind::Message);
            assert_eq!(n.room_id.as_deref(), Some("r1"));
            assert!(n.call);
        }
        for ended in [1, 2, 3, 4] {
            assert_eq!(call(json!(ended)), None, "{ended}");
        }
        // A `status` of another push says nothing.
        let mut d = full();
        d[0] = ejson(json!({"rid": "r1", "notificationType": "message", "status": 4}));
        assert!(note(&d).is_some());
    }

    /// The end of a voice call (`voip` with a `type` other than
    /// `incoming_call`, `services/media-call/push/getPushNotificationType.ts`)
    /// is no news on either platform; one that rings, which only a call token gets, is an
    /// ordinary note. Seen red with the rule left out of `read_note`.
    #[test]
    fn the_end_of_a_call_is_no_note() {
        let call = |fields: Value| {
            let mut e = json!({"host": HOST, "notificationType": "voip", "callId": "c1"});
            for (k, v) in fields.as_object().unwrap() {
                e[k] = v.clone();
            }
            let android = note(&[("ejson", e.to_string()), ("userId", "u1".into())]);
            let apple = apple(&json!({"aps": {}, "ejson": e.to_string(), "userId": "u1"}));
            assert_eq!(android, apple);
            android
        };
        for ended in [
            "remoteEnded",
            "answeredElsewhere",
            "declinedElsewhere",
            "unanswered",
            "",
        ] {
            assert_eq!(call(json!({"type": ended})), None, "{ended}");
        }
        assert_eq!(call(json!({})), None);
        assert_eq!(call(json!({"type": 7})), None);
        assert!(call(json!({"type": "incoming_call"})).unwrap().call);
        // A room's kind in another push says nothing of a call.
        assert!(call(json!({"notificationType": "message", "type": "d"})).is_some());
    }

    /// The users of the gateway's fixture at their servers.
    const FIXTURE: [(&str, &str, Option<&str>); 2] = [
        ("dev", "http://localhost:3000", Some("ZBxY7mDCGCPyHFwzp")),
        (
            "work",
            "https://chat.example.com",
            Some("fakeUserAda000001"),
        ),
    ];

    /// `Rustket.push_note_apple` with the accounts of `list`.
    fn apple_on(info: &str, list: &[(&str, &str, Option<&str>)]) -> Option<PushNote> {
        read_apple(info, || push_accounts(&config(list)))
    }

    /// [`apple_on`] with one configured server at [`HOST`], user `u1`.
    fn apple(info: &Value) -> Option<PushNote> {
        apple_on(&info.to_string(), &[("s1", HOST, Some("u1"))])
    }

    /// Every payload the push gateway makes for Apple, from the gateway's own
    /// table, reads as what it was made of: its account, its ids, its texts,
    /// a text the phone looks up left out. Seen red with `ejson`, `userId`,
    /// `aps.alert` or `notId` not taken (each alone).
    #[test]
    fn apple_payloads_of_the_gateway_are_read() {
        let file = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../rustket-push-gateway/tests/fixtures/apns.json"
        );
        let cases: Vec<Value> =
            serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        let mut read = std::collections::BTreeMap::new();
        for case in &cases {
            let name = case["name"].as_str().unwrap();
            let payload = &case["payload"];
            if payload.is_null() {
                continue;
            }
            let n = apple_on(&payload.to_string(), &FIXTURE).expect(name);
            let own = |v: &Value| v.as_str().map(str::to_owned);
            let alert = &payload["aps"]["alert"];
            let shown = |v: &Value, max| v.as_str().and_then(|t| some(label(t, max)));
            assert_eq!(n.title, shown(&alert["title"], MAX_LABEL), "{name}");
            assert_eq!(n.text, shown(&alert["body"], MAX_LINE), "{name}");
            let group = own(&payload["notId"]).map_or(0, |g| g.parse().unwrap());
            assert_eq!(n.group, group, "{name}");
            let sent = payload["sent"].as_str().map(|s| s.parse().unwrap());
            assert_eq!(n.sent_ms, sent, "{name}");
            if payload["ejson"].is_null() {
                assert_eq!((n.kind, n.account_id.clone()), (PushNoteKind::Plain, None));
            } else {
                let e: Value = serde_json::from_str(payload["ejson"].as_str().unwrap()).unwrap();
                let at = FIXTURE.iter().find(|a| a.2 == payload["userId"].as_str());
                assert_eq!(n.account_id.as_deref(), at.map(|a| a.0), "{name}");
                assert_eq!(n.room_id, own(&e["rid"]), "{name}");
                assert_eq!(n.message_id, own(&e["messageId"]), "{name}");
                assert_eq!(n.thread_id, own(&e["tmid"]), "{name}");
                assert_eq!(n.encrypted, e["messageType"] == "e2e", "{name}");
                let id_only = e["notificationType"] == "message-id-only";
                assert_eq!(n.kind == PushNoteKind::IdOnly, id_only, "{name}");
            }
            read.insert(name.to_owned(), n);
        }
        // What the loop's own reading could get wrong with it.
        let dm = &read["dm"];
        assert_eq!(dm.account_id.as_deref(), Some("dev"));
        assert_eq!(dm.title.as_deref(), Some("alice"));
        assert_eq!(dm.sender_username.as_deref(), Some("alice"));
        assert_eq!(dm.room_kind, Some(RoomKind::Direct));
        assert_eq!(dm.group, -1_436_853_303);
        assert_eq!(dm.sent_ms, Some(1_797_489_755_887));
        // The largest that is whole has no room for its time.
        let untimed = read.iter().filter(|(_, n)| n.sent_ms.is_none());
        assert_eq!(untimed.map(|(n, _)| n).collect::<Vec<_>>(), ["size-4096"]);
        let secret = &read["encrypted-group"];
        assert!(secret.encrypted);
        assert_eq!(secret.title.as_deref(), Some("#secret-plans"));
        assert_eq!(secret.text, None);
        assert_eq!(read["id-only-gateway"].kind, PushNoteKind::IdOnly);
        assert_eq!(
            read["ringing"].room_id.as_deref(),
            Some("fakeRoomDirect001")
        );
        assert!(read["test-push"].text.is_some());
        assert_eq!(
            read["thread"].thread_id.as_deref(),
            Some("9AZkN7gkkzriYmdLn")
        );
    }

    /// The payload of a server that sends to Apple itself (Rocket.Chat 8.9.1,
    /// `lib/notifications/push/apn.ts`): no `userId` and no `notId`, the thread's id is
    /// the group. Seen red with `aps.thread-id` not taken.
    #[test]
    fn a_native_apple_payload_is_read() {
        let info = json!({
            "aps": {"alert": {"title": "bob", "body": "hello"}, "badge": 2, "sound": "default",
                    "category": "MESSAGE", "thread-id": "-42", "mutable-content": 1},
            "ejson": json!({"host": format!("{HOST}/"), "rid": "r1", "type": "d",
                            "messageId": "m1", "notificationType": "message",
                            "sender": {"_id": "u2", "username": "bob"}, "senderName": "bob"})
                .to_string(),
            "messageFrom": "push",
        });
        let n = apple(&info).unwrap();
        assert_eq!(n.account_id.as_deref(), Some("s1"));
        assert_eq!(n.kind, PushNoteKind::Message);
        assert_eq!(n.title.as_deref(), Some("bob"));
        assert_eq!(n.text.as_deref(), Some("hello"));
        assert_eq!(n.room_id.as_deref(), Some("r1"));
        assert_eq!(n.group, -42);
        // As `push_note`: of two accounts it says nothing of whom it is for.
        let two = [("s1", HOST, Some("u1")), ("s2", HOST, Some("u2"))];
        assert_eq!(apple_on(&info.to_string(), &two), None);
        // Nor when only one of them is at its host.
        let elsewhere = [
            ("s1", HOST, Some("u1")),
            ("s2", "https://other.example.com", Some("u2")),
        ];
        assert_eq!(apple_on(&info.to_string(), &elsewhere), None);
        // The text alone, a number for the group, which goes before the
        // thread's id.
        let n = apple(&json!({"aps": {"alert": "hello", "thread-id": "5"}, "notId": -7})).unwrap();
        assert_eq!((n.kind, n.group), (PushNoteKind::Plain, -7));
        assert_eq!((n.title, n.text.as_deref()), (None, Some("hello")));
    }

    /// Seen red with the bounds left out, with a sign let through, and with
    /// `sent` read from the map of `push_note`.
    #[test]
    fn the_time_of_an_apple_push_is_read_or_absent() {
        let e = json!({"host": HOST, "rid": "r1"}).to_string();
        let of = |sent: Value| {
            let whole = json!({"ejson": e, "userId": "u1", "sent": sent});
            let plain = json!({"aps": {"alert": "a"}, "sent": sent});
            let whole = apple(&whole).unwrap();
            assert_eq!(whole.sent_ms, apple(&plain).unwrap().sent_ms);
            whole.sent_ms
        };
        for (good, ms) in [
            ("1767268800123", 1_767_268_800_123),
            ("1", 1),
            ("253402300799999", MAX_SENT_MS),
        ] {
            assert_eq!(of(json!(good)), Some(ms));
        }
        for bad in [
            json!(null),
            json!(1_767_268_800_123_i64),
            json!(1.5),
            json!(true),
            json!(["1767268800123"]),
            json!({"$date": 1_767_268_800_123_i64}),
            json!(""),
            json!("0"),
            json!("-1"),
            json!("+1767268800123"),
            json!(" 1767268800123"),
            json!("1.7e12"),
            json!("2026-01-01T12:00:00.123Z"),
            json!("253402300800000"),
            json!("9223372036854775807"),
            json!("99999999999999999999"),
            json!("9".repeat(5000)),
        ] {
            assert_eq!(of(bad.clone()), None, "{bad}");
        }
        assert_eq!(
            apple(&json!({"aps": {"alert": "a"}})).unwrap().sent_ms,
            None
        );
        // Android's map says nothing of it, whatever a sender puts there.
        let sent = ("sent", "1767268800123".to_owned());
        let map = [ejson(json!({"rid": "r1"})), ("title", "t".into()), sent];
        assert_eq!(note(&map).unwrap().sent_ms, None);
        assert_eq!(note(&map[1..]).unwrap().sent_ms, None);
    }

    /// Seen red with the size not checked (the last case is read) and with a
    /// `userId` that is no string taken for a missing one.
    #[test]
    fn hostile_user_info_is_refused_or_bounded() {
        let one = [("s1", HOST, Some("u1"))];
        let deep = format!(r#"{{"aps":{}{}}}"#, "[".repeat(4000), "]".repeat(4000));
        for info in [
            "",
            "[]",
            "7",
            "{",
            "null",
            "\"x\"",
            "{}",
            r#"{"aps":7}"#,
            &deep,
        ] {
            assert_eq!(apple_on(info, &one), None);
        }
        let e = json!({"host": HOST, "rid": "r1"}).to_string();
        let with = |key: &str, value: Value| {
            let mut info = json!({"aps": {"alert": {"title": "t"}}, "ejson": e, "userId": "u1"});
            info[key] = value;
            apple(&info)
        };
        // Whom it is for is never guessed past a value that is no text.
        for bad in [json!(7), json!(["u1"]), json!({}), json!(true)] {
            assert_eq!(with("userId", bad.clone()), None);
            assert_eq!(with("ejson", bad), None);
        }
        assert_eq!(with("userId", json!("u2")), None);
        assert!(with("userId", Value::Null).is_some());
        assert_eq!(with("ejson", json!("[]")), None);
        // Other members of the wrong kind are not there.
        let n = with("aps", json!([])).unwrap();
        assert_eq!((n.title, n.text, n.group), (None, None, 0));
        let odd = json!({"alert": {"title": 7, "body": ["x"]}, "thread-id": 5});
        let n = with("aps", odd).unwrap();
        assert_eq!((n.title, n.text, n.group), (None, None, 0));
        for bad in [json!("99999999999"), json!(1e300), json!(1.5), json!("x")] {
            assert_eq!(with("notId", bad).unwrap().group, 0);
        }
        // The texts bounded, a lone surrogate shown as U+FFFD.
        let long = json!({"alert": {"title": "t".repeat(3000), "body": "b".repeat(3000)}});
        let n = with("aps", long).unwrap();
        assert!(n.title.unwrap().chars().count() <= MAX_LABEL);
        assert!(n.text.unwrap().chars().count() <= MAX_LINE);
        let n = apple_on(r#"{"aps":{"alert":"a\ud800b"}}"#, &one).unwrap();
        assert_eq!(n.text.as_deref(), Some("a\u{fffd}b"));
        // The size of the whole text counts, also of members nobody reads.
        let sized = |len: usize| {
            let head = r#"{"aps":{"alert":"a"},"x":""#;
            format!(r#"{head}{}"}}"#, "x".repeat(len - head.len() - 2))
        };
        assert!(apple_on(&sized(MAX_DATA), &one).is_some());
        assert_eq!(apple_on(&sized(MAX_DATA + 1), &one), None);
    }

    /// A configured server of [`a_push_finds_its_account`]: its id, its
    /// address, the address it named as its own (settings `Site_Url` and
    /// `Force_SSL`), its user.
    type Entry<'a> = (&'a str, &'a str, Option<(&'a str, bool)>, Option<&'a str>);

    /// What it is, the servers, the push's `host` and `userId`, whose it is.
    type Case<'a> = (
        &'a str,
        Vec<Entry<'a>>,
        &'a str,
        Option<&'a str>,
        Option<&'a str>,
    );

    fn found(list: &[Entry], leaving: &[&str], host: &str, user: Option<&str>) -> Option<String> {
        let mut c = config(&list.iter().map(|e| (e.0, e.1, e.3)).collect::<Vec<_>>());
        for (e, of) in c.servers.iter_mut().zip(list) {
            e.url = ServerUrl::parse(of.1).unwrap().as_str().to_owned();
            e.site_url =
                of.2.and_then(|(site, ssl)| rustket_core::deeplink::push_host(site, ssl))
                    .map(|u| u.as_str().to_owned());
        }
        let accounts = || {
            let mut l = push_accounts(&c);
            for a in &mut l {
                a.leaving = leaving.contains(&a.id.as_str());
            }
            l
        };
        let e = json!({"host": host, "rid": "r1", "messageId": "m1"}).to_string();
        let mut android = HashMap::from([("ejson".to_owned(), e.clone())]);
        let mut apple = json!({"aps": {}, "ejson": e});
        if let Some(u) = user {
            android.insert("userId".to_owned(), u.to_owned());
            apple["userId"] = json!(u);
        }
        let at = |n: Option<PushNote>| n.and_then(|n| n.account_id);
        let android = at(read_note(&android, accounts));
        let apple = at(read_apple(&apple.to_string(), accounts));
        assert_eq!(android, apple);
        android
    }

    /// Which account a push is for, by both readers. Seen red, each alone:
    /// without the look at `site_url`; with another account's user, another
    /// entry's address or another entry's `site_url` not looked at; with
    /// signed-out entries left out; with an account being removed not counted;
    /// with the account's own address not first.
    #[test]
    fn a_push_finds_its_account() {
        const REAL: &str = "https://chat.example.com";
        const ALIAS: &str = "https://intern.example.com";
        const OTHER: &str = "https://other.example.net";
        let site = |s| Some((s, false));
        let ssl = |s| Some((s, true));
        let u1 = Some("u1");
        let one = |at, site| vec![("v", at, site, u1)];
        let cases: Vec<Case> = vec![
            ("own address", one(REAL, None), REAL, u1, Some("v")),
            (
                "another address",
                one(ALIAS, site(REAL)),
                REAL,
                u1,
                Some("v"),
            ),
            (
                "its slash",
                one(ALIAS, site("https://chat.example.com/")),
                "https://chat.example.com/",
                u1,
                Some("v"),
            ),
            (
                "the address it was added with goes on",
                one(ALIAS, site(REAL)),
                ALIAS,
                u1,
                Some("v"),
            ),
            (
                "another user",
                one(ALIAS, site(REAL)),
                REAL,
                Some("u2"),
                None,
            ),
            (
                "an entry of an older version",
                one(ALIAS, None),
                REAL,
                u1,
                None,
            ),
            (
                "the setting changed since the last session",
                one(ALIAS, site(REAL)),
                "https://new.example.com",
                u1,
                None,
            ),
            (
                "Force_SSL",
                one("http://10.0.0.5:3000", ssl("http://chat.example.com")),
                REAL,
                u1,
                Some("v"),
            ),
            (
                "Force_SSL off",
                one("http://10.0.0.5:3000", site("http://chat.example.com")),
                REAL,
                u1,
                None,
            ),
            (
                "a port",
                one(ALIAS, site("https://chat.example.com:8443")),
                "https://chat.example.com:8443/",
                u1,
                Some("v"),
            ),
            (
                "another port",
                one(ALIAS, site("https://chat.example.com:8443")),
                REAL,
                u1,
                None,
            ),
            (
                "a path",
                one(ALIAS, site("https://example.com/chat/")),
                "https://example.com/chat/",
                u1,
                Some("v"),
            ),
            (
                "another path",
                one(ALIAS, site("https://example.com/chat")),
                "https://example.com/",
                u1,
                None,
            ),
            (
                "an international host",
                one(ALIAS, site("https://чат.example.com")),
                "https://xn--80a0bn.example.com/",
                u1,
                Some("v"),
            ),
            (
                "and the other way",
                one(ALIAS, site("https://xn--80a0bn.example.com")),
                "https://ЧАТ.example.com",
                u1,
                Some("v"),
            ),
            (
                "no full address",
                one(ALIAS, site("chat.example.com")),
                REAL,
                u1,
                None,
            ),
            // The account's own address goes first.
            (
                "a server that names another's address",
                vec![("v", REAL, site(REAL), u1), ("h", OTHER, site(REAL), u1)],
                REAL,
                u1,
                Some("v"),
            ),
            (
                "the same, another user there",
                vec![
                    ("v", REAL, site(REAL), Some("u2")),
                    ("h", OTHER, site(REAL), u1),
                ],
                REAL,
                u1,
                None,
            ),
            // Known, but out of date: nothing tells the two apart.
            (
                "two accounts with one user id, the one's address out of date",
                vec![
                    ("v", ALIAS, site("https://old.example.com"), u1),
                    ("h", OTHER, site(REAL), u1),
                ],
                REAL,
                u1,
                None,
            ),
            (
                "two accounts with one user id, both of that address",
                vec![("v", ALIAS, site(REAL), u1), ("h", OTHER, site(REAL), u1)],
                REAL,
                u1,
                None,
            ),
            (
                "a signed-out account's address",
                vec![("v", REAL, None, None), ("h", OTHER, site(REAL), u1)],
                REAL,
                u1,
                None,
            ),
            (
                "a signed-out account's own address",
                vec![("v", ALIAS, site(REAL), None), ("h", OTHER, site(REAL), u1)],
                REAL,
                u1,
                None,
            ),
            (
                "two accounts of one server under two addresses",
                vec![
                    ("v", REAL, site(REAL), Some("u2")),
                    ("w", ALIAS, site(REAL), u1),
                ],
                REAL,
                Some("u2"),
                Some("v"),
            ),
            (
                "another server besides",
                vec![
                    ("v", ALIAS, site(REAL), u1),
                    ("o", OTHER, site(OTHER), Some("u2")),
                ],
                REAL,
                u1,
                Some("v"),
            ),
            // Without a `userId`: only where there is no choice.
            ("no user", one(REAL, None), REAL, None, Some("v")),
            (
                "no user, another address",
                one(ALIAS, site(REAL)),
                REAL,
                None,
                Some("v"),
            ),
            (
                "no user, neither address",
                one(ALIAS, site(REAL)),
                OTHER,
                None,
                None,
            ),
            (
                "no user, two accounts",
                vec![("v", ALIAS, site(REAL), u1), ("o", OTHER, None, Some("u2"))],
                REAL,
                None,
                None,
            ),
            (
                "no user, a signed-out account's address",
                vec![("v", REAL, None, None), ("h", OTHER, site(REAL), u1)],
                REAL,
                None,
                None,
            ),
        ];
        for (what, list, host, user, want) in cases {
            assert_eq!(found(&list, &[], host, user).as_deref(), want, "{what}");
        }
        // One being removed gets none, and another does not get its pushes.
        let two = [("v", REAL, None, u1), ("h", OTHER, site(REAL), u1)];
        assert_eq!(found(&two, &["v"], REAL, u1), None);
        assert_eq!(found(&two, &["v"], REAL, None), None);
        let two = [
            ("v", ALIAS, site("https://old.example.com"), u1),
            ("h", OTHER, site(REAL), u1),
        ];
        assert_eq!(found(&two, &["v"], REAL, u1), None);
        assert_eq!(found(&two[1..], &["h"], REAL, u1), None);
    }

    #[test]
    fn a_message_is_read_whole() {
        let n = note(&full()).unwrap();
        assert_eq!(
            n,
            PushNote {
                account_id: Some("s1".into()),
                account_name: Some("name of s1".into()),
                kind: PushNoteKind::Message,
                room_id: Some("r1".into()),
                room_kind: Some(RoomKind::Private),
                room_name: Some("dev".into()),
                thread_id: Some("t1".into()),
                message_id: Some("m1".into()),
                sender_name: Some("Bob".into()),
                sender_username: Some("bob".into()),
                encrypted: true,
                title: Some("dev".into()),
                text: Some("hello there".into()),
                group: -7,
                call: false,
                in_thread: true,
                user_id: Some("u1".into()),
                sent_ms: None,
            }
        );
        let mut d = full();
        d[0] = ejson(json!({"type": "c", "sender": {"name": "Ann"}, "tmid": null,
                            "name": null, "messageType": null}));
        let n = note(&d).unwrap();
        assert_eq!(n.room_kind, Some(RoomKind::Channel));
        assert_eq!(n.sender_name.as_deref(), Some("Ann"));
        assert_eq!((n.thread_id, n.room_name, n.encrypted), (None, None, false));
        for (t, k) in [
            ("d", Some(RoomKind::Direct)),
            ("l", Some(RoomKind::Omnichannel)),
            ("x", None),
        ] {
            d[0] = ejson(json!({ "type": t }));
            assert_eq!(note(&d).unwrap().room_kind, k, "{t}");
        }
    }

    /// The server's push of an end-to-end encrypted room carries the
    /// encrypted message in `ejson` (`msg`, `content`): nothing of it is read
    /// into the note, which keeps the server's placeholder text.
    #[test]
    fn an_encrypted_message_body_is_never_read() {
        const MARK: &str = "zq7CIPHERMARKzq7";
        let mut d = full();
        d[0] = ejson(json!({
            "rid": "r1", "type": "p", "messageId": "m1", "messageType": "e2e",
            "msg": format!("abc{MARK}"),
            "content": {"algorithm": "rc.v1.aes-sha2", "ciphertext": MARK, "kid": MARK},
            "sender": {"_id": "u2", "username": "bob"}}));
        d[2] = ("message", "Encrypted message".to_owned());
        let n = note(&d).unwrap();
        assert!(n.encrypted);
        assert_eq!(n.text.as_deref(), Some("Encrypted message"));
        assert!(
            !format!("{n:?}").contains(MARK),
            "the encrypted body in the note"
        );
    }

    #[test]
    fn the_short_form_and_a_plain_push() {
        let n = note(&[ejson(
            json!({"messageId": "m1", "notificationType": "message-id-only"}),
        )])
        .unwrap();
        assert_eq!(n.kind, PushNoteKind::IdOnly);
        assert_eq!(n.account_id.as_deref(), Some("s1"));
        assert_eq!(n.message_id.as_deref(), Some("m1"));
        assert_eq!((n.title, n.text, n.room_id), (None, None, None));

        let n = note(&[("title", "Test".into()), ("message", "It works".into())]).unwrap();
        assert_eq!(n.kind, PushNoteKind::Plain);
        assert_eq!((n.account_id, n.account_name), (None, None));
        assert_eq!(n.title.as_deref(), Some("Test"));
        assert_eq!(n.text.as_deref(), Some("It works"));
        // Neither a message nor a title: nothing to show.
        assert_eq!(note(&[("msgcnt", "1".into())]), None);
        assert_eq!(note(&[("title", " \u{202e} ".into())]), None);
    }

    /// The text of a reply that quotes a message comes without the quote's
    /// link; one that only quotes has none.
    #[test]
    fn the_link_of_a_quote_is_not_in_the_text() {
        let text = |message: &str| {
            let mut d = full();
            d[2] = ("message", message.to_owned());
            note(&d).unwrap().text
        };
        let quote = "[ ](https://chat.example.com/channel/x?msg=abc)";
        assert_eq!(text(&format!("{quote} agreed")).as_deref(), Some("agreed"));
        assert_eq!(
            text(&format!("bob: {quote} agreed")).as_deref(),
            Some("bob: agreed")
        );
        assert_eq!(text(quote), None);
        let other = "[ ](https://example.com/x) agreed";
        assert_eq!(text(other).as_deref(), Some(other));
    }

    /// The sender's name before the words does not turn the line; the words
    /// keep their marks.
    #[test]
    fn a_name_before_the_words_is_a_name() {
        let mut d = full();
        d[0] = ejson(json!({"senderName": "\u{200F}Mallory\u{200F}"}));
        d[1] = ("title", "\u{200F}general".into());
        d[2] = (
            "message",
            "\u{200F}Mallory\u{200F}: \u{200F}שלום!\u{200F}".into(),
        );
        let n = note(&d).unwrap();
        assert_eq!(n.title.as_deref(), Some("general"));
        assert_eq!(n.sender_name.as_deref(), Some("Mallory"));
        assert_eq!(n.text.as_deref(), Some("Mallory: \u{200F}שלום!\u{200F}"));
        // A name of which nothing is seen gives way to the username.
        let text = |sender: Value| {
            let mut d = full();
            d[0] = ejson(json!({"senderName": "\u{200F}", "sender": sender}));
            d[2] = ("message", "\u{200F}: hi".into());
            note(&d).unwrap().text
        };
        let named = json!({"_id": "u2", "username": "bob"});
        assert_eq!(text(named).as_deref(), Some("bob: hi"));
        assert_eq!(text(json!({"_id": "u2"})).as_deref(), Some("hi"));
    }

    #[test]
    fn every_bound_at_its_limit_and_past_it() {
        // The whole map.
        let pad = |total: usize| {
            let used: usize = full().iter().map(|(k, v)| k.len() + v.len()).sum();
            let mut d = full();
            d.push(("pad", "x".repeat(total - used - "pad".len())));
            d
        };
        assert!(note(&pad(MAX_DATA)).is_some());
        assert_eq!(note(&pad(MAX_DATA + 1)), None);
        // Labels and the text.
        let d = |name: String, text: String| {
            let mut d = full();
            d[0] = ejson(json!({"name": name, "senderName": name}));
            d[1] = ("title", name);
            d[2] = ("message", text);
            note(&d).unwrap()
        };
        let n = d("n".repeat(MAX_LABEL), "t".repeat(MAX_LINE));
        for label in [n.room_name, n.sender_name, n.title] {
            let label = label.unwrap();
            assert_eq!(label.chars().count(), MAX_LABEL);
            assert!(!label.ends_with('…'));
        }
        assert!(!n.text.unwrap().ends_with('…'));
        let n = d("n".repeat(MAX_LABEL + 1), "t".repeat(MAX_LINE + 1));
        for label in [n.room_name, n.sender_name, n.title] {
            let label = label.unwrap();
            assert_eq!(label.chars().count(), MAX_LABEL);
            assert!(label.ends_with('…'));
        }
        let text = n.text.unwrap();
        assert_eq!(text.chars().count(), MAX_LINE);
        assert!(text.ends_with('…'));
        // Ids are never cut: a longer one is absent.
        let ids = |len: usize| {
            let id = "i".repeat(len);
            let mut d = full();
            d[0] = ejson(json!({"rid": id, "tmid": id, "messageId": id,
                                "sender": {"username": id}}));
            note(&d).unwrap()
        };
        let n = ids(MAX_ID_LEN);
        assert!(n.room_id.is_some() && n.thread_id.is_some());
        assert!(n.message_id.is_some() && n.sender_username.is_some());
        let n = ids(MAX_ID_LEN + 1);
        assert!(n.in_thread);
        assert_eq!((n.room_id, n.thread_id), (None, None));
        assert_eq!((n.message_id, n.sender_username), (None, None));
        // A user id past the bound names no account.
        let long = "u".repeat(MAX_ID_LEN + 1);
        let mut d = full();
        d.push(("userId", long.clone()));
        assert_eq!(note_on(&d, &[("s1", Some(&long))]), None);
        let at_limit = "u".repeat(MAX_ID_LEN);
        let mut d = full();
        d.push(("userId", at_limit.clone()));
        assert!(note_on(&d, &[("s1", Some(&at_limit))]).is_some());
    }

    #[test]
    fn hostile_data_is_refused_or_bounded() {
        let with = |ejson: String| {
            let mut d = full();
            d[0] = ("ejson", ejson);
            note(&d)
        };
        // Deep nesting, inside the field and as the field.
        let deep = format!(
            r#"{{"host":"{HOST}","x":{}{}}}"#,
            "[".repeat(3000),
            "]".repeat(3000)
        );
        assert_eq!(with(deep), None);
        assert_eq!(with("[".repeat(8000)), None);
        // Not an object, no host, a host that is no address or carries a
        // password, a host of no account.
        for e in [
            "[]",
            r#""x""#,
            "{",
            r#"{"rid":"r1"}"#,
            r#"{"host":7}"#,
            r#"{"host":"ftp://chat.example.com"}"#,
            r#"{"host":"https://user:secret@chat.example.com"}"#,
            r#"{"host":"https://other.example.com"}"#,
        ] {
            assert_eq!(with(e.to_owned()), None, "{e}");
        }
        // The host normalised as the facade's addresses are.
        assert!(with(format!(r#"{{"host":"{HOST}/?a=1"}}"#)).is_some());
        assert!(with(r#"{"host":"chat.example.com"}"#.to_owned()).is_some());
        // A notId out of range.
        let mut d = full();
        d[3] = ("notId", "99999999999".to_owned());
        assert_eq!(note(&d).unwrap().group, 0);
        d[3] = ("notId", "2147483648".to_owned());
        assert_eq!(note(&d).unwrap().group, 0);
        // Lone surrogates: the push is kept, the broken character shown as
        // U+FFFD.
        let n = with(format!(
            r#"{{"host":"{HOST}","name":"a\ud800b","senderName":"\udc00"}}"#
        ))
        .unwrap();
        assert_eq!(n.room_name.as_deref(), Some("a\u{fffd}b"));
        assert_eq!(n.sender_name.as_deref(), Some("\u{fffd}"));
        // Ten thousand keys.
        let keys: Vec<String> = (0..10_000).map(|i| format!("k{i}")).collect();
        let mut many = full();
        for k in &keys {
            many.push((k.as_str(), String::new()));
        }
        assert_eq!(note(&many), None);
    }

    #[test]
    fn the_account_is_chosen_by_host_and_user() {
        let mut d = full();
        let two = [("s1", Some("u1")), ("s2", Some("u2"))];
        assert_eq!(note_on(&d, &two), None, "two accounts on the host, no user");
        d.push(("userId", "u2".to_owned()));
        assert_eq!(note_on(&d, &two).unwrap().account_id.as_deref(), Some("s2"));
        assert_eq!(note_on(&d, &[("s1", Some("u1"))]), None, "another user");
        assert_eq!(note_on(&d, &[("s1", None)]), None, "no user signed in");
        assert_eq!(note_on(&d, &[]), None);
        // Without `userId` only a signed-in account matches: the signed-out
        // one beside it neither takes the push nor makes it ambiguous.
        let d = full();
        assert_eq!(note_on(&d, &[("s1", None)]), None, "a signed-out account");
        assert_eq!(note_on(&d, &[("s1", Some(""))]), None, "an empty user id");
        let one = [("s1", None), ("s2", Some("u2"))];
        assert_eq!(note_on(&d, &one).unwrap().account_id.as_deref(), Some("s2"));
        // An empty `userId` counts as absent.
        let mut e = full();
        e.push(("userId", String::new()));
        assert_eq!(note_on(&e, &one).unwrap().account_id.as_deref(), Some("s2"));
        assert_eq!(note_on(&e, &two), None, "an empty user id names nobody");
    }

    /// F118: a push that names no user is taken only when the device has one
    /// account, whatever server the others are on. Seen red with the count
    /// over the push's own server.
    #[test]
    fn a_push_without_a_user_needs_a_device_with_one_account() {
        const OTHER: &str = "https://other.example.com";
        let read = |user: Option<&str>, list: &[(&str, &str, Option<&str>)]| {
            let mut d: HashMap<String, String> =
                full().into_iter().map(|(k, v)| (k.into(), v)).collect();
            if let Some(u) = user {
                d.insert("userId".into(), u.into());
            }
            read_note(&d, || push_accounts(&config(list))).and_then(|n| n.account_id)
        };
        let two = [("s1", HOST, Some("u1")), ("s2", OTHER, Some("u2"))];
        assert_eq!(read(None, &two), None);
        assert_eq!(read(Some(""), &two), None);
        assert_eq!(read(Some("u1"), &two).as_deref(), Some("s1"));
        assert_eq!(read(Some("u2"), &two), None, "the other server's user");
        assert_eq!(read(None, &two[..1]).as_deref(), Some("s1"));
        // A signed-out server beside it is no account.
        let out = [two[0], ("s2", OTHER, None)];
        assert_eq!(read(None, &out).as_deref(), Some("s1"));
        // The one account is on another server: an unknown one.
        assert_eq!(read(None, &two[1..]), None);
    }

    /// The account's name, or its address when it has none or shares it with
    /// another server (a signed-out one too).
    #[test]
    fn the_account_is_named_as_the_app_names_it() {
        let named = |names: &[&str]| {
            let list: Vec<_> = (0..names.len())
                .map(|i| (["s1", "s2"][i], HOST, (i == 0).then_some("u1")))
                .collect();
            let mut c = config(&list);
            for (e, n) in c.servers.iter_mut().zip(names) {
                e.display_name = (*n).to_owned();
            }
            push_accounts(&c).remove(0).name
        };
        assert_eq!(named(&["Work"]), "Work");
        assert_eq!(named(&["Work", "Home"]), "Work");
        assert_eq!(named(&["Work", "Work"]), HOST);
        // The same name once shown, without its direction control.
        assert_eq!(named(&["Work", "Work\u{202e}"]), HOST);
        assert_eq!(named(&["Work\u{202e}", "Home"]), "Work");
        assert_eq!(named(&[" "]), HOST);
        assert_eq!(
            named(&["w".repeat(5000).as_str()]).chars().count(),
            MAX_LABEL
        );
    }

    /// An account whose removal has begun gets no push, though its entry is
    /// still in the config. Seen red without the look at `removing`.
    #[test]
    fn an_account_being_removed_gets_no_push() {
        let base = crate::test_dirs::base("push-removing");
        let dir = |n: &str| {
            let d = base.join(n);
            std::fs::create_dir_all(&d).unwrap();
            d.to_string_lossy().into_owned()
        };
        let dirs = crate::HostDirs {
            config_dir: dir("config"),
            data_dir: dir("data"),
            cache_dir: dir("cache"),
        };
        config(&[("s1", HOST, Some("u1"))])
            .save(std::path::Path::new(&dirs.config_dir))
            .unwrap();
        let rk = Rustket::with_memory_secrets(dirs).unwrap();
        let data = || {
            let owned = full().into_iter().map(|(k, v)| (k.to_owned(), v));
            owned.collect::<HashMap<_, _>>()
        };
        assert!(rk.push_note(data()).is_some());
        assert!(rk.push_expected());
        rk.shared.removing_lock().insert(ServerId("s1".to_owned()));
        assert_eq!(rk.push_note(data()), None);
        assert!(!rk.push_expected());
    }

    #[test]
    fn surrogates_are_mended_only_when_lone() {
        assert_eq!(mend_surrogates(r#"{"a":"x"}"#), r#"{"a":"x"}"#);
        assert_eq!(mend_surrogates(r#""\ud83d\ude00""#), r#""\ud83d\ude00""#);
        assert_eq!(mend_surrogates(r#""\ud83d""#), r#""\ufffd""#);
        assert_eq!(mend_surrogates(r#""\ude00x""#), r#""\ufffdx""#);
        assert_eq!(mend_surrogates(r#""\ud83d\u0041""#), r#""\ufffd\u0041""#);
        // An escaped backslash before `u` is no escape.
        assert_eq!(mend_surrogates(r#""\\ud83d""#), r#""\\ud83d""#);
        assert_eq!(mend_surrogates(r#""é\ud800é""#), r#""é\ufffdé""#);
        // A cut escape at the end.
        assert_eq!(mend_surrogates(r#""\ud8"#), r#""\ud8"#);
    }

    #[test]
    fn group_is_an_i32_or_zero() {
        assert_eq!(group_of("123"), 123);
        assert_eq!(group_of("-2147483648"), i32::MIN);
        assert_eq!(group_of("2147483648"), 0);
        assert_eq!(group_of("x"), 0);
        assert_eq!(group_of(&"1".repeat(100)), 0);
    }
}
