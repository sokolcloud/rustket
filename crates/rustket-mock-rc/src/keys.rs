//! What the scenes `keys`, `keys-new` and `keys-manage` have beside `files`: the
//! keys of the user and of the rooms, and the encrypted rooms. The ids of the messages are
//! `<rid>-<word>`, that of a message's file `<message id>-file`. Everything is
//! sealed when the server starts, the room keys are the same in every run.

use std::sync::Arc;

use rocketchat::e2e::{
    E2eError, EncryptedContent, FileKey, RoomKey, RoomKeyAlg, UserPrivateKey, UserPublicKey,
    sha256_hex,
};
use serde_json::{Value, json};

use crate::changeable::one;
use crate::files::{Content, File, picture};
use crate::mock_rc::fixture;
use crate::reading::read;
use crate::rows::{INES, LEO, MAYA, PRIYA, Row, SAM, User, What, merge, message, paragraphs};

/// A key pair as the server holds it, and the private key where the mock has
/// it.
#[derive(Clone)]
pub struct Pair {
    pub public: String,
    /// The private key under the password: what `e2e.fetchMyKeys` gives.
    pub backup: String,
    /// The private key as a JWK; `None`: only the app has it.
    pub private: Option<String>,
}

impl Pair {
    /// `key` for the owner of the pair.
    pub fn wrap(&self, key: &RoomKey) -> Option<String> {
        wrap(&self.public, key)
    }

    /// The room key in `wrapped`; `None` for a pair that the mock cannot open.
    pub fn unwrap(&self, wrapped: &str) -> Option<RoomKey> {
        let private = UserPrivateKey::from_jwk_str(self.private.as_deref()?).ok()?;
        RoomKey::unwrap(&private, wrapped).ok()
    }
}

fn wrap(public: &str, key: &RoomKey) -> Option<String> {
    let public = UserPublicKey::from_jwk_str(public).ok()?;
    key.wrap_for(&public).ok()
}

fn read_fixture(name: &str) -> Value {
    serde_json::from_str(&fixture(&format!("e2e/{name}"))).unwrap_or_default()
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

/// The pair of `keys`. Its backup opens with "interop pass phrase words here".
pub fn first_pair() -> Pair {
    let all = read_fixture("webcrypto_interop.json");
    Pair {
        public: text(&all["public_key"]),
        backup: text(&all["node_backup"]),
        private: Some(text(&all["private_key"])),
    }
}

/// The pair that the user makes in another client, and its password.
pub fn second_pair() -> (Pair, String) {
    let all = read_fixture("keychain_pwdv2web.json");
    let pair = Pair {
        public: text(&all["public_key"]),
        backup: text(&all["persisted"]),
        private: Some(text(&all["private_key"])),
    };
    (pair, text(&all["passphrase"]))
}

/// The public keys of the others: Leo and Priya have one, nobody else.
pub fn others() -> Vec<(User, String)> {
    let leo = read_fixture("keychain_pwdv1web.json");
    let priya = read_fixture("get_users_of_room_without_key.json");
    vec![
        (LEO, text(&leo["public_key"])),
        (PRIYA, text(&priya["users"][0]["e2e"]["public_key"])),
    ]
}

/// A room key that the mock makes, the `n`th.
pub fn room_key(n: u8) -> Result<RoomKey, E2eError> {
    let kid = format!("5ea1ed00-0000-4000-8000-0000000000{n:02x}");
    RoomKey::from_bytes(kid, RoomKeyAlg::A256Gcm, &[n; 32])
}

/// A room and its key.
pub struct Keyed {
    pub rid: String,
    pub key: RoomKey,
    /// The user gets the key at a command only.
    pub later: bool,
}

/// What the rooms of the scene need.
pub struct Sealed {
    pub rows: Vec<Row>,
    pub files: Vec<File>,
    pub keys: Vec<Keyed>,
}

/// Makes `m` a message whose content is `payload`, readable for who has the
/// key.
pub fn seal(m: &mut Value, key: &RoomKey, payload: &Value) -> Result<(), E2eError> {
    merge(m, &json!({"t": "e2e", "msg": ""}));
    m.as_object_mut().map(|m| m.remove("md"));
    m["content"] = key.encrypt_json(payload)?.to_json();
    Ok(())
}

/// What `content` holds under one of `keys`; `None`: under another key.
pub fn open(keys: &[RoomKey], content: &Value) -> Option<Result<Value, E2eError>> {
    let content = match EncryptedContent::from_value(content) {
        Ok(content) => content,
        Err(broken) => return Some(Err(broken)),
    };
    let key = keys.iter().find(|key| content.kid() == Some(&*key.kid))?;
    Some(key.decrypt_json(&content))
}

macro_rules! asset {
    ($name:literal) => {
        include_bytes!(concat!("files/", $name))
    };
}

/// How an encrypted file differs from one that the app can open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Odd {
    No,
    NoHash,
    WrongHash,
    NoKey,
}

struct Scene {
    key: RoomKey,
    rid: &'static str,
    messages: Vec<Value>,
    files: Vec<File>,
    /// Minutes since 07:00 on the 21st.
    minute: usize,
}

type Made<T> = Result<T, E2eError>;

impl Scene {
    fn new(rid: &'static str, n: u8, minute: usize) -> Made<Self> {
        Ok(Self {
            key: room_key(n)?,
            rid,
            messages: vec![],
            files: vec![],
            minute,
        })
    }

    fn at(&self) -> String {
        format!("{:02}:{:02}", 7 + self.minute / 60, self.minute % 60)
    }

    /// The message `word` as it is before it is sealed, three minutes after
    /// the one before.
    fn next(&mut self, word: &str, from: &User) -> Value {
        let m = one(self.rid, word, from, &self.at(), "", &json!({}));
        self.minute += 3;
        m
    }

    fn say(&mut self, word: &str, from: &User, text: &str, more: &Value) -> Made<()> {
        let mut m = self.next(word, from);
        seal(&mut m, &self.key, &json!({"msg": text}))?;
        merge(&mut m, more);
        self.messages.push(m);
        Ok(())
    }

    /// A message with this file, as a client sends one
    /// (`fixtures/e2e/chat_get_message_e2e_upload.json`).
    fn file(
        &mut self,
        word: &str,
        from: &User,
        (name, mime, bytes): (&str, &str, &[u8]),
        (caption, odd): (&str, Odd),
    ) -> Made<()> {
        let mut m = self.next(word, from);
        let id = format!("{}-{word}-file", self.rid);
        let n = self.files.len() as u8 + 1;
        let file_key = FileKey::from_parts([n; 32], [n; 16]);
        let mut sealed = bytes.to_vec();
        file_key.apply(&mut sealed);
        let mut file = File {
            name: sha256_hex(id.as_bytes()),
            id,
            rid: self.rid.into(),
            mime: "application/octet-stream".into(),
            content: Content::Sealed(Arc::new(sealed)),
            picture: None,
            about: None,
        };
        merge(&mut m, &file.fields(None, None));

        let (address, size) = (file.address(), bytes.len());
        let (group, format) = mime.split_once('/').unwrap_or((mime, ""));
        let mut a = json!({"title": name, "type": "file", "title_link": address,
                           "title_link_download": true, "fileId": file.id});
        if odd != Odd::NoKey {
            a["encryption"] = json!(file_key.to_attachment());
        }
        match odd {
            Odd::NoHash => {}
            Odd::WrongHash => a["hashes"] = json!({"sha256": sha256_hex(b"another file")}),
            _ => a["hashes"] = json!({"sha256": sha256_hex(bytes)}),
        }
        if matches!(group, "image" | "audio" | "video") {
            a[format!("{group}_url")] = json!(address);
            a[format!("{group}_type")] = json!(mime);
            a[format!("{group}_size")] = json!(size);
        } else {
            a["format"] = json!(format.to_uppercase());
            a["size"] = json!(size);
        }
        if let Some((_, (width, height))) = picture(bytes) {
            a["image_dimensions"] = json!({"width": width, "height": height});
        }
        let about = json!({"_id": file.id, "name": name, "type": mime, "size": size,
                           "format": format});
        let [key, hashes] = ["encryption", "hashes"].map(|name| a[name].clone());
        let payload = json!({"msg": caption, "attachments": [a], "files": [about], "file": about});
        seal(&mut m, &self.key, &payload)?;
        // `FileMetadata` of the client.
        let about = json!({"type": mime, "typeGroup": group, "name": name,
                           "encryption": key, "hashes": hashes});
        file.about = Some(self.key.encrypt_json(&about)?.to_json());
        self.messages.push(m);
        self.files.push(file);
        Ok(())
    }

    /// The row of the room, whose key the user has not yet.
    fn row(&mut self, row: Row) -> Row {
        let of_room = json!({"encrypted": true, "e2eKeyId": self.key.kid});
        read(row, std::mem::take(&mut self.messages))
            .room(&of_room)
            .sub(&json!({"encrypted": true}))
    }

    fn keyed(&self, later: bool) -> Keyed {
        Keyed {
            rid: self.rid.into(),
            key: self.key.clone(),
            later,
        }
    }
}

/// `h01` to `h44`: short lines, and every fifth is long.
const LINES: [&str; 12] = [
    "Who bakes the cake?",
    "I can bring two chairs.",
    "Not a word to Tomás.",
    "The garden is free until eight.",
    "Fine with me.",
    "Leo has the key of the shed.",
    "Do we need more plates?",
    "Twelve people said yes.",
    "The lamps hang already.",
    "I am late, start without me.",
    "Who picks up the bread?",
    "Good, then that is settled.",
];
const PARAGRAPHS: [&str; 3] = [
    "I went to the garden this morning. The grass is dry and the big table still stands under the \
     tree, so we only need the benches from the shed. If it rains we move everything to the hall, \
     which is free all day.",
    "The baker can make the cake until Friday noon, but he wants to know the size tomorrow. I said \
     that we are twelve, perhaps fourteen. Lemon or chocolate is the same price, and he can write \
     a name on it.",
    "Please come by the back door and not through the hall. He sits by the front window in the \
     afternoon and sees everybody who passes. The bell is loud, so knock.",
];

fn party(url: &str) -> Made<(Row, Vec<File>, Keyed)> {
    let rid = "demo-party";
    let mut s = Scene::new(rid, 1, 0)?;
    let people = [PRIYA, INES, MAYA, LEO, SAM];
    for n in 0..44 {
        let text = if n % 5 == 4 {
            PARAGRAPHS[n / 5 % PARAGRAPHS.len()]
        } else {
            LINES[n % LINES.len()]
        };
        let from = &people[n / 2 % people.len()];
        s.say(&format!("h{:02}", n + 1), from, text, &json!({}))?;
    }

    let long: Vec<_> = (1..=40)
        .map(|n| {
            let what = LINES[n % LINES.len()];
            format!("{n}. {what}")
        })
        .collect();
    s.say("long", &INES, &long.join("\n"), &json!({}))?;
    s.say("leo", &LEO, "The music is my part.", &json!({}))?;
    let quote = format!("[ ]({url}/group/surprise-party?msg={rid}-leo)\nThen I bring the box.");
    s.say("quote", &PRIYA, &quote, &json!({}))?;

    // Its replies come 3, 6 and 9 minutes later.
    let at = s.minute + 9;
    let last = format!("2026-12-21T{:02}:{:02}:00.000Z", 7 + at / 60, at % 60);
    let ids = [&SAM.id, &INES.id, &LEO.id, &PRIYA.id];
    let parent = json!({"tcount": 3, "tlm": last, "replies": ids, "_updatedAt": last});
    s.say("thread", &SAM, "When do we meet?", &parent)?;
    let reply = json!({"tmid": format!("{rid}-thread")});
    s.say("thread-r1", &INES, "At five by the gate.", &reply)?;
    s.say("thread-r2", &LEO, "Five is good.", &reply)?;
    let shown = json!({"tmid": format!("{rid}-thread"), "tshow": true});
    s.say("thread-r3", &PRIYA, "At five, everybody.", &shown)?;

    let edited = |by: &User, at: &str| {
        let by = json!({"_id": by.id, "username": by.username});
        json!({"editedAt": at, "editedBy": by, "_updatedAt": at})
    };
    let change = edited(&LEO, "2026-12-21T10:30:00.000Z");
    let now = "The party begins at six, not at five.";
    s.say("edited", &LEO, now, &change)?;
    // A client that does not encrypt an edit leaves the old content there.
    let mut change = edited(&SAM, "2026-12-21T10:31:00.000Z");
    let plain = "The hall has a new lock.";
    merge(&mut change, &json!({"msg": plain, "md": paragraphs(plain)}));
    s.say("plain-edit", &SAM, "The hall is open.", &change)?;
    let markup = "*Two* boxes, _one_ ribbon and `12` candles :tada: 🎈";
    s.say("markup", &INES, markup, &json!({}))?;

    // Under a key that nobody has.
    let at = s.next("no-key", &SAM)["ts"].clone();
    let id = format!("{rid}-no-key");
    let at = at.as_str().unwrap_or_default();
    s.messages
        .push(message(&id, rid, &SAM, at, &What::Encrypted));
    s.say("broken", &SAM, "Nobody reads this.", &json!({}))?;
    if let Some(m) = s.messages.last_mut() {
        m["content"]["ciphertext"] = json!("A".repeat(44));
    }

    s.say("own", &MAYA, "I keep him busy until then.", &json!({}))?;
    let jpeg = "image/jpeg";
    let (blue, red) = (asset!("cup-blue.jpg"), asset!("cup-red.jpg"));
    let (plan, notes) = (asset!("plan.pdf"), asset!("notes.txt"));
    let pdf = "application/pdf";
    s.file(
        "picture",
        &INES,
        ("blue cup.jpg", jpeg, blue),
        ("Is this one his?", Odd::No),
    )?;
    s.file(
        "document",
        &PRIYA,
        ("garden plan.pdf", pdf, plan),
        ("", Odd::No),
    )?;
    s.file(
        "sound",
        &LEO,
        ("bell.mp3", "audio/mpeg", asset!("bell.mp3")),
        ("", Odd::No),
    )?;
    s.file(
        "own-file",
        &MAYA,
        ("guests.txt", "text/plain", notes),
        ("", Odd::No),
    )?;
    s.file(
        "no-hash",
        &SAM,
        ("songs.txt", "text/plain", notes),
        ("", Odd::NoHash),
    )?;
    s.file(
        "wrong-hash",
        &SAM,
        ("receipt.pdf", pdf, plan),
        ("", Odd::WrongHash),
    )?;
    s.file(
        "no-file-key",
        &LEO,
        ("red cup.jpg", jpeg, red),
        ("", Odd::NoKey),
    )?;
    s.say("last", &PRIYA, "See you at the gate.", &json!({}))?;
    s.say("own-last", &MAYA, "I am ready.", &json!({}))?;
    let row =
        Row::new("p", "party", 5).with(&[(PRIYA, &["owner"]), (INES, &[]), (LEO, &[]), (SAM, &[])]);
    let made = json!({"u": PRIYA.json()});
    let row = s.row(row).named("surprise-party").room(&made);
    let keyed = s.keyed(false);
    Ok((row, s.files, keyed))
}

/// Maya's direct message with Inês.
fn direct() -> Made<(Row, Keyed)> {
    let mut s = Scene::new("demo-dm-ines", 2, 190)?;
    let none = json!({});
    s.say("ines", &INES, "Did he ask you anything?", &none)?;
    s.say("own", &MAYA, "Only where the ladder is.", &none)?;
    s.say("last", &INES, "Good. Keep it so.", &none)?;
    Ok((s.row(Row::direct(&[INES])), s.keyed(false)))
}

/// The user is in the room and has not got its key.
fn gifts() -> Made<(Row, Keyed)> {
    let mut s = Scene::new("demo-gifts", 3, 200)?;
    let none = json!({});
    s.say("priya", &PRIYA, "He wants a new saw.", &none)?;
    s.say("leo", &LEO, "I know a shop that has one.", &none)?;
    s.say("last", &SAM, "Then we share the price.", &none)?;
    let row = Row::new("p", "gifts", 4).with(&[(PRIYA, &["owner"]), (LEO, &[]), (SAM, &[])]);
    let row = s.row(row).named("gift-list");
    Ok((row, s.keyed(true)))
}

/// Encrypted, and nobody has made its key.
fn choir() -> Row {
    Row::new("p", "choir", 3)
        .with(&[(LEO, &["moderator"]), (SAM, &[])])
        .room(&json!({"encrypted": true, "u": MAYA.json()}))
        .sub(&json!({"encrypted": true, "roles": ["owner"]}))
}

/// The rooms of the scenes; the user has none of the keys yet.
pub fn rooms(url: &str) -> Made<Sealed> {
    let (party, files, of_party) = party(url)?;
    let (direct, of_direct) = direct()?;
    let (gifts, of_gifts) = gifts()?;
    Ok(Sealed {
        rows: vec![party, direct, gifts, choir()],
        files,
        keys: vec![of_party, of_direct, of_gifts],
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::rows::NOBODYS_KEY;

    #[test]
    fn what_is_sealed_opens_with_the_rooms_key_alone() {
        let sealed = rooms("http://127.0.0.1:1").unwrap();
        let party = &sealed.rows[0].messages;
        assert!(party.len() >= 60, "{}", party.len());
        let key = |i: usize| [sealed.keys[i].key.clone()];
        for m in party {
            let word = m["_id"].as_str().unwrap();
            let opened = open(&key(0), &m["content"]);
            match word {
                "demo-party-no-key" => {
                    assert!(opened.is_none());
                    assert_eq!(m["content"]["kid"], NOBODYS_KEY);
                }
                "demo-party-broken" => assert!(opened.unwrap().is_err()),
                _ => assert!(opened.unwrap().unwrap()["msg"].is_string(), "{word}"),
            }
            let readable = !m["msg"].as_str().unwrap().is_empty();
            assert_eq!(readable, word == "demo-party-plain-edit");
            assert!(open(&key(1), &m["content"]).is_none(), "{word}");
        }
    }

    #[test]
    fn the_mock_opens_a_key_that_is_wrapped_for_its_pairs() {
        for pair in [first_pair(), second_pair().0] {
            let key = room_key(7).unwrap();
            let wrapped = pair.wrap(&key).unwrap();
            assert!(pair.unwrap(&wrapped).unwrap().same_key(&key));
            let unknown = Pair {
                private: None,
                ..pair
            };
            assert!(unknown.unwrap(&wrapped).is_none());
        }
        assert!(
            others()
                .iter()
                .all(|(_, key)| wrap(key, &room_key(1).unwrap()).is_some())
        );
    }
}
