//! The scenes `keys` and `keys-new` through the facade that the apps use: what
//! the app opens, what the mock opens of the app's, and the controls of the
//! keys.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write as _;
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rocketchat::e2e::{FileKey, RoomKey, RoomKeyAlg};
use rustket_ffi::{
    AccountPhase, Asset, AttachmentContent, CredentialFactor, Delivery, DownloadedFile,
    EncryptedBody, EncryptedMark, EncryptedReason, Encryption, FfiError, FileKind, FileOptions,
    FileToSend, FilesQuery, MessageBody, MessageRow, Refusal, RichText, Room, RoomClosedReason,
    RoomKeyState, RoomObserver, RoomTarget, SendOptions, SignedOutReason, TimelineSnapshot,
    UploadRow,
};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

mod support;

use support::*;

const PASSWORD: &str = "interop pass phrase words here";
const PARTY: &str = "demo-party";
const DIRECT: &str = "demo-dm-ines";
const GIFTS: &str = "demo-gifts";
const CHOIR: &str = "demo-choir";
const CUP: &[u8] = include_bytes!("../src/files/cup-blue.jpg");
const PLAN: &[u8] = include_bytes!("../src/files/plan.pdf");
const BELL: &[u8] = include_bytes!("../src/files/bell.mp3");
const NOTES: &[u8] = include_bytes!("../src/files/notes.txt");

struct Quiet;

impl RoomObserver for Quiet {
    fn on_timeline(&self, _: TimelineSnapshot) -> Result<(), FfiError> {
        Ok(())
    }

    fn on_closed(&self, _: RoomClosedReason) -> Result<(), FfiError> {
        Ok(())
    }

    fn on_uploads(&self, _: Vec<UploadRow>) -> Result<(), FfiError> {
        Ok(())
    }
}

/// A server with keys, the app signed in there, and a client without the
/// facade.
struct Set {
    p: Program,
    id: u64,
    app: App,
    url: String,
    who: [(&'static str, String); 2],
}

/// Waits as long as key work can take in a test build.
fn keys_wait(what: &str, cond: impl Fn() -> bool) {
    wait_within(KEYS_WAIT, what, cond);
}

fn signed_in(url: &str) -> App {
    let app = App::new(url);
    assert_eq!(app.login("any"), SIGNED_IN);
    app.wait_online();
    app
}

impl App {
    fn wait_keys(&self, what: Encryption) {
        keys_wait("the keys", || self.account.state().encryption == what);
    }

    /// As an app does it: from a thread that may wait long.
    fn slow<T: Send + 'static>(&self, fut: impl Future<Output = T> + Send + 'static) -> T {
        let thread = std::thread::spawn(move || futures::executor::block_on(fut));
        keys_wait("an answer about keys", || thread.is_finished());
        thread.join().unwrap()
    }

    fn unlock(&self, password: &str) -> Result<(), FfiError> {
        let (a, password) = (self.account.clone(), password.to_owned());
        self.slow(async move { a.encryption_unlock(password).await })
    }

    fn unlocked(&self) {
        self.wait_keys(Encryption::PassphraseNeeded { last_wrong: false });
        assert_eq!(self.unlock(PASSWORD), Ok(()));
        self.wait_keys(Encryption::Ready);
    }

    fn open(&self, rid: &str) -> Arc<Room> {
        let (a, rid) = (self.account.clone(), rid.to_owned());
        let target = RoomTarget::Room { rid };
        let room = on_app(async move { a.open_target(target, Arc::new(Quiet)).await }).unwrap();
        wait("the first page", || room.snapshot().first_page_loaded);
        room
    }

    fn thread(&self, rid: &str, tmid: &str) -> Arc<Room> {
        let (a, rid, tmid) = (self.account.clone(), rid.to_owned(), tmid.to_owned());
        let room = on_app(async move { a.open_thread(rid, tmid, Arc::new(Quiet)).await }).unwrap();
        wait("the replies", || room.snapshot().first_page_loaded);
        room
    }

    fn asset(&self, url: String) -> Result<Asset, FfiError> {
        let a = self.account.clone();
        on_app(async move { a.fetch_asset(url).await })
    }

    fn download(&self, url: String) -> Result<DownloadedFile, FfiError> {
        let a = self.account.clone();
        on_app(async move { a.download(url, None, None, None).await })
    }

    fn factor(&self) -> Option<CredentialFactor> {
        let a = self.account.clone();
        let own = on_app(async move { a.profile().await }).ok()?;
        Some(own.credentials.factor)
    }

    fn reset(&self, factor: CredentialFactor, proof: &str) -> Result<(), FfiError> {
        let a = self.account.clone();
        let proof = (!proof.is_empty()).then(|| proof.to_owned());
        self.slow(async move { a.encryption_reset_keys(factor, proof).await })
    }

    fn wait_out(&self) {
        wait("the end of the session", || {
            matches!(self.account.state().phase, AccountPhase::SignedOut { .. })
        });
    }
}

impl Set {
    /// Signed in, the keys still locked.
    fn locked(scene: &str) -> Self {
        let p = Program::start();
        let (id, url) = p.server(scene);
        let app = signed_in(&url);
        let (status, who) = sign_in(&url);
        assert_eq!(status, 200);
        Self {
            p,
            id,
            app,
            url,
            who,
        }
    }

    fn unlocked() -> Self {
        let s = Self::locked("keys");
        s.app.unlocked();
        s
    }

    fn control(&self, what: &str) -> Value {
        let (name, query) = what.split_once('?').unwrap_or((what, ""));
        self.p
            .ok("POST", &format!("/__mock/{name}?id={}&{query}", self.id))
    }

    fn refused(&self, what: &str) {
        let (name, query) = what.split_once('?').unwrap();
        let path = format!("/__mock/{name}?id={}&{query}", self.id);
        assert_eq!(self.p.call("POST", &path).0, 400, "{what}");
    }

    fn list(&self, name: &str) -> Vec<Value> {
        let all = self.p.ok("GET", &format!("/__mock/{name}?id={}", self.id));
        all[name].as_array().unwrap().clone()
    }

    fn plain(&self) -> Value {
        self.p.ok("GET", &format!("/__mock/plain?id={}", self.id))
    }

    fn request(&self, method: &str, path: &str, more: (&str, &str), body: &str) -> (u16, Value) {
        let [id, token] = &self.who;
        let mut headers = vec![(id.0, id.1.as_str()), (token.0, token.1.as_str())];
        if !more.0.is_empty() {
            headers.push(more);
        }
        let path = format!("/api/v1/{path}");
        let (status, body) = http(&self.url, method, &path, &headers, body).unwrap();
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }

    fn post(&self, path: &str, body: &Value) -> (u16, Value) {
        self.request("POST", path, ("", ""), &body.to_string())
    }

    fn get(&self, path: &str) -> Value {
        let (status, body) = self.request("GET", path, ("", ""), "");
        assert_eq!((status, &body["success"]), (200, &json!(true)), "{path}");
        body
    }

    fn sub(&self, rid: &str) -> Value {
        self.get(&format!("subscriptions.getOne?roomId={rid}"))["subscription"].clone()
    }

    fn room(&self, rid: &str) -> Value {
        self.get(&format!("rooms.info?roomId={rid}"))["room"].clone()
    }

    fn message(&self, id: &str) -> Value {
        self.get(&format!("chat.getMessage?msgId={id}"))["message"].clone()
    }

    /// An upload by hand: `content` and then the file, sealed names and type.
    fn media(&self, content: Option<&Value>, bytes: &str) -> Value {
        let content = content.map(|content| {
            format!("--xy\r\nContent-Disposition: form-data; name=\"content\"\r\n\r\n{content}\r\n")
        });
        let file = form(&"a".repeat(64), "application/octet-stream", bytes);
        let body = content.unwrap_or_default() + &file;
        let kind = ("content-type", "multipart/form-data; boundary=xy");
        let (status, media) = self.request("POST", &format!("rooms.media/{PARTY}"), kind, &body);
        assert_eq!(status, 200, "{media}");
        media["file"]["_id"].clone()
    }

    /// Its confirm; the entry of the upload after it.
    fn confirm(&self, file: &Value, body: &Value) -> Value {
        let path = format!("rooms.mediaConfirm/{PARTY}/{}", file.as_str().unwrap());
        let (status, answer) = self.post(&path, body);
        assert_eq!(status, 200, "{answer}");
        self.list("uploads").pop().unwrap()
    }

    /// The entry of `sent` for this message, once it is there.
    fn sent(&self, id: &str) -> Value {
        let hit = || self.list("sent").into_iter().find(|s| s["id"] == id);
        wait("the send", || hit().is_some_and(|s| s["stored"] == true));
        hit().unwrap()
    }
}

fn says(text: &RichText) -> String {
    let line = |b: &rustket_ffi::TextBlock| b.spans.iter().map(|s| &*s.text).collect::<String>();
    text.blocks.iter().map(line).collect::<Vec<_>>().join("\n")
}

fn row(room: &Arc<Room>, id: &str) -> Option<MessageRow> {
    room.snapshot().rows.into_iter().find(|r| r.id == id)
}

/// The text of a row that is shown decrypted.
fn opened(room: &Arc<Room>, id: &str) -> Option<String> {
    let row = row(room, id)?;
    match (&row.body, row.encrypted) {
        (MessageBody::Rich { text, .. }, Some(EncryptedMark::Decrypted)) => Some(says(text)),
        _ => None,
    }
}

fn wait_opened(room: &Arc<Room>, id: &str, text: &str) {
    wait("the message, decrypted", || {
        opened(room, id).as_deref() == Some(text)
    });
}

fn why(room: &Arc<Room>, id: &str) -> Option<EncryptedReason> {
    match row(room, id)?.body {
        MessageBody::Encrypted { reason } => Some(reason),
        _ => None,
    }
}

fn send(room: &Arc<Room>, text: &str) -> Result<String, FfiError> {
    let (room, text) = (room.clone(), text.to_owned());
    on_app(async move { room.send(text, SendOptions::default()).await })
}

fn wait_sent(room: &Arc<Room>, id: &str) {
    wait("the message to be sent", || {
        row(room, id).is_some_and(|r| r.delivery == Delivery::Sent)
    });
}

/// Sends `text`, and the mock opens it with the key `kid`.
fn checked(s: &Set, room: &Arc<Room>, text: &str, kid: &Value) {
    let id = send(room, text).unwrap();
    wait_sent(room, &id);
    let sent = s.sent(&id);
    assert_eq!(sent["text"], text);
    assert_eq!(
        (&sent["encrypted"], &sent["plain"], &sent["opened"]),
        (&json!(true), &json!(false), &json!(true))
    );
    assert_eq!((&sent["kid"], &sent["current"]), (kid, &json!(true)));
}

/// `what` under the `n`th room key of the mock (`src/keys.rs`).
fn seal(n: u8, what: &Value) -> Value {
    let kid = format!("5ea1ed00-0000-4000-8000-0000000000{n:02x}");
    let key = RoomKey::from_bytes(kid, RoomKeyAlg::A256Gcm, &[n; 32]).unwrap();
    key.encrypt_json(what).unwrap().to_json()
}

/// A file sealed by hand: what is said of it, and its bytes, which are text so
/// that they fit into a request here.
struct ByHand {
    key: FileKey,
    bytes: String,
    clear: Vec<u8>,
}

impl ByHand {
    fn new() -> Self {
        let key = FileKey::from_parts([7; 32], [7; 16]);
        let bytes = "0123456789abcdef".repeat(2);
        // The cipher is its own reverse.
        let mut clear = bytes.clone().into_bytes();
        key.apply(&mut clear);
        Self { key, bytes, clear }
    }

    fn about(&self, sha256: Option<String>, caption: &str) -> Value {
        json!({"name": "guests.txt", "type": "text/plain", "altText": caption,
               "encryption": self.key.to_attachment(), "hashes": {"sha256": sha256}})
    }

    /// The confirm of a file whose bytes have this hash.
    fn confirm(&self, sha256: Option<String>, caption: &str) -> Value {
        let a = json!({"title": "guests.txt", "encryption": self.key.to_attachment(),
                       "hashes": {"sha256": sha256.clone()}});
        let file = json!({"name": "guests.txt", "type": "text/plain", "size": self.bytes.len()});
        let message = json!({"msg": caption, "attachments": [a], "file": file});
        json!({"t": "e2e", "msg": "", "content": seal(1, &message),
               "fileContent": seal(1, &self.about(sha256, caption))})
    }
}

fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn send_file(s: &Set, room: &Arc<Room>, name: &str, bytes: &[u8]) -> Result<String, FfiError> {
    let path = s.app.dir.0.join(name);
    std::fs::write(&path, bytes).unwrap();
    let file = FileToSend {
        path: path.to_str().unwrap().to_owned(),
        name: name.to_owned(),
        mime: Some("text/plain".into()),
        width: None,
        height: None,
    };
    let options = FileOptions {
        description: Some("The list of the guests".into()),
        ..FileOptions::default()
    };
    let room = room.clone();
    on_app(async move { room.send_file(file, options).await })
}

#[test]
fn the_password_opens_the_rooms_and_every_message_is_what_the_table_says() {
    let s = Set::locked("keys");
    let needed = |last_wrong| Encryption::PassphraseNeeded { last_wrong };
    s.app.wait_keys(needed(false));
    let room = s.app.open(PARTY);
    let locked = |id: &str| why(&room, &format!("{PARTY}-{id}"));
    assert_eq!(locked("long"), Some(EncryptedReason::Locked));

    assert_eq!(
        s.app.unlock("not this one"),
        Err(FfiError::Refused {
            refusal: Refusal::EncryptionPassphraseWrong
        })
    );
    assert_eq!(s.app.account.state().encryption, needed(true));
    assert_eq!(s.app.unlock(PASSWORD), Ok(()));
    let id = |word: &str| format!("{PARTY}-{word}");
    wait_opened(&room, &id("own-last"), "I am ready.");

    let older = room.clone();
    while on_app({
        let older = older.clone();
        async move { older.load_older().await }
    })
    .unwrap()
    {}
    wait("the first message", || {
        opened(&room, &id("h01")).as_deref() == Some("Who bakes the cake?")
    });
    let rows = room.snapshot().rows;
    // Two of the replies stand in the thread alone.
    assert_eq!(rows.len(), 64);
    let odd = ["no-key", "broken", "plain-edit"].map(id);
    for r in rows.iter().filter(|r| !odd.contains(&r.id)) {
        assert!(opened(&room, &r.id).is_some(), "{}", r.id);
    }
    assert_eq!(why(&room, &odd[0]), Some(EncryptedReason::NoKey));
    assert_eq!(why(&room, &odd[1]), Some(EncryptedReason::KeyError));
    let change = row(&room, &odd[2]).unwrap();
    assert_eq!(
        change.encrypted,
        Some(EncryptedMark::DecryptedPlaintextEdited)
    );

    let long = opened(&room, &id("long")).unwrap();
    assert_eq!(long.lines().count(), 40);
    assert!(opened(&room, &id("h05")).unwrap().len() > 200);
    assert_eq!(
        opened(&room, &id("edited")).unwrap(),
        "The party begins at six, not at five."
    );
    assert!(row(&room, &id("edited")).unwrap().edited);
    assert_eq!(
        opened(&room, &id("markup")).unwrap(),
        "Two boxes, one ribbon and 12 candles 🎉 🎈"
    );
    let quote = row(&room, &id("quote")).unwrap();
    assert!(
        matches!(
            &quote.attachments[0].content,
            AttachmentContent::Quote { .. }
        ),
        "{quote:?}"
    );
    assert_eq!(
        row(&room, &id("thread")).unwrap().thread.unwrap().replies,
        3
    );
    let thread = s.app.thread(PARTY, &id("thread"));
    for (word, text) in [
        ("thread-r1", "At five by the gate."),
        ("thread-r2", "Five is good."),
        ("thread-r3", "At five, everybody."),
    ] {
        wait_opened(&thread, &id(word), text);
    }

    let file = |word: &str| {
        let row = row(&room, &id(word)).unwrap();
        match row.attachments.into_iter().next().unwrap().content {
            AttachmentContent::Image { url, name, .. }
            | AttachmentContent::File { url, name, .. } => (url, name.unwrap()),
            other => panic!("{word} is no file: {other:?}"),
        }
    };
    let (url, name) = file("picture");
    assert_eq!(name, "blue cup.jpg");
    assert_eq!(s.app.asset(url).unwrap().bytes, CUP);
    assert_eq!(opened(&room, &id("picture")).unwrap(), "Is this one his?");
    for (word, name, bytes) in [
        ("document", "garden plan.pdf", PLAN),
        ("sound", "bell.mp3", BELL),
        ("own-file", "guests.txt", NOTES),
        ("no-hash", "songs.txt", NOTES),
    ] {
        let (url, shown) = file(word);
        assert_eq!(shown, name);
        let there = s.app.download(url).unwrap();
        assert_eq!(std::fs::read(there.path).unwrap(), bytes, "{word}");
    }
    assert_eq!(
        s.app.download(file("wrong-hash").0),
        Err(FfiError::Refused {
            refusal: Refusal::FileHashMismatch
        })
    );
    // Without its key the file is what the server holds.
    let there = s.app.asset(file("no-file-key").0).unwrap().bytes;
    assert!(!there.is_empty() && !there.starts_with(b"\xff\xd8"));

    let direct = s.app.open(DIRECT);
    wait_opened(&direct, "demo-dm-ines-last", "Good. Keep it so.");
    assert_eq!(s.plain(), json!({"sends": 0, "edits": 0, "files": 0}));
}

#[test]
fn the_pair_of_a_new_user_is_kept_and_opens_the_rooms_elsewhere() {
    let s = Set::locked("keys-new");
    s.app.wait_keys(Encryption::PassphraseToSave);
    let a = s.app.account.clone();
    let password = s
        .app
        .slow(async move { a.encryption_passphrase().await })
        .unwrap();
    let room = s.app.open(PARTY);
    keys_wait("the rooms' keys", || {
        s.sub(PARTY)["E2EKey"].is_string() && s.sub(DIRECT)["E2EKey"].is_string()
    });
    assert!(s.sub(GIFTS)["E2EKey"].is_null());
    keys_wait("the room to open", || {
        opened(&room, "demo-party-own-last").as_deref() == Some("I am ready.")
    });
    // Its key is known here, the one the app makes for itself is not: the
    // private key never left the app.
    let kid = s.room(PARTY)["e2eKeyId"].clone();
    checked(&s, &room, "I am new here.", &kid);
    let choir = s.app.open(CHOIR);
    keys_wait("the key of the other room", || {
        choir.snapshot().header.encryption.key == RoomKeyState::Ready
    });
    let id = send(&choir, "Who sings?").unwrap();
    let sent = s.sent(&id);
    assert_eq!(sent["encrypted"], true);
    assert_eq!(
        (&sent["opened"], &sent["text"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(s.plain()["sends"], 0);
    s.app.logout();

    // Another device: nothing is stored there.
    let again = signed_in(&s.url);
    again.wait_keys(Encryption::PassphraseNeeded { last_wrong: false });
    assert_eq!(again.unlock(&password), Ok(()));
    let room = again.open(PARTY);
    wait_opened(&room, "demo-party-last", "See you at the gate.");
}

fn form(name: &str, mime: &str, text: &str) -> String {
    format!(
        "--xy\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\
         Content-Type: {mime}\r\n\r\n{text}\r\n--xy--\r\n"
    )
}

/// The names stand in the sealed `content` of each file alone.
#[test]
fn the_files_of_an_encrypted_room_are_listed_with_their_names() {
    let s = Set::unlocked();
    let party = s.app.open(PARTY);
    let raw = s.get(&format!("groups.files?roomId={PARTY}"));
    let raw = raw["files"].as_array().unwrap();
    assert!(raw.iter().all(|f| f["content"]["ciphertext"].is_string()));
    assert!(raw.iter().all(|f| f["type"] == "application/octet-stream"));
    let query = FilesQuery {
        kind: FileKind::All,
        text: String::new(),
        offset: 0,
    };
    let rows = on_app(async move { party.files(query).await })
        .unwrap()
        .rows;
    assert_eq!(rows.len(), raw.len());
    let cup = rows.iter().find(|f| f.name == "blue cup.jpg").unwrap();
    let bytes = s.app.asset(cup.url.clone()).unwrap().bytes;
    assert_eq!(bytes, CUP);
    // A sealed text is found by nothing.
    let found = s.get(&format!("chat.search?roomId={PARTY}&searchText=cake"));
    assert_eq!(found["messages"], json!([]));
}

#[test]
fn what_the_app_sends_is_opened_and_what_is_readable_is_counted() {
    let s = Set::unlocked();
    let room = s.app.open(PARTY);
    wait_opened(&room, "demo-party-own", "I keep him busy until then.");
    let kid = s.room(PARTY)["e2eKeyId"].clone();
    checked(&s, &room, "I have the balloons.", &kid);

    let thread = s.app.thread(PARTY, "demo-party-thread");
    checked(&s, &thread, "I am there at four.", &kid);
    let reply = s.list("sent").pop().unwrap();
    assert_eq!(reply["tmid"], "demo-party-thread");

    let (r, own) = (room.clone(), "demo-party-own".to_owned());
    let text = "I keep him busy until six.";
    on_app(async move { r.edit(own, text.into(), None).await }).unwrap();
    wait_opened(&room, "demo-party-own", text);
    let edit = s.list("changes").pop().unwrap();
    assert_eq!(
        (&edit["what"], &edit["done"]),
        (&json!("update"), &json!(true))
    );
    assert_eq!(edit["text"], text);
    assert_eq!(edit["length"], text.len());
    assert_eq!((&edit["opened"], &edit["kid"]), (&json!(true), &kid));
    assert_eq!(edit["current"], true);

    send_file(&s, &room, "guest list.txt", NOTES).unwrap();
    wait("the file", || {
        s.list("uploads").iter().any(|u| u["confirmed"] == true)
    });
    let file = s.list("uploads").pop().unwrap();
    assert_eq!(
        (&file["encrypted"], &file["opened"], &file["kid"]),
        (&json!(true), &json!(true), &kid)
    );
    assert_eq!(
        (&file["readable"], &file["plain"]),
        (&json!([]), &json!(false))
    );
    assert_eq!(file["current"], true);
    assert_ne!(
        file["sha256"],
        sha256(NOTES),
        "the bytes that came are sealed"
    );
    let inside = &file["inside"];
    assert_eq!(
        (&inside["name"], &inside["mime"], &inside["size"]),
        (
            &json!("guest list.txt"),
            &json!("text/plain"),
            &json!(NOTES.len())
        )
    );
    assert_eq!(inside["sha256"], sha256(NOTES));
    assert_eq!(inside["description"], "The list of the guests");
    assert_eq!(s.plain(), json!({"sends": 0, "edits": 0, "files": 0}));

    // Now by hand what no app may do. The send is refused and counted.
    let m = json!({"_id": "readable", "rid": PARTY, "msg": "Surprise!"});
    let (status, body) = s.post("chat.sendMessage", &json!({"message": m}));
    assert_eq!(
        (status, &body["errorType"]),
        (400, &json!("error-not-allowed"))
    );
    let sent = s.list("sent").pop().unwrap();
    assert_eq!(
        (&sent["encrypted"], &sent["plain"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(s.plain(), json!({"sends": 1, "edits": 0, "files": 0}));

    let edit = json!({"roomId": PARTY, "msgId": "demo-party-own-last", "text": "At six."});
    assert_eq!(s.post("chat.update", &edit).0, 200);
    let edit = s.list("changes").pop().unwrap();
    assert_eq!(
        (&edit["encrypted"], &edit["plain"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(s.message("demo-party-own-last")["msg"], "At six.");

    let kind = ("content-type", "multipart/form-data; boundary=xy");
    let body = form("guests.txt", "text/plain", "Tomas");
    let (status, media) = s.request("POST", &format!("rooms.media/{PARTY}"), kind, &body);
    assert_eq!(status, 200);
    let file = media["file"]["_id"].as_str().unwrap();
    assert_eq!(s.plain(), json!({"sends": 1, "edits": 1, "files": 1}));
    let confirm = format!("rooms.mediaConfirm/{PARTY}/{file}");
    let words = json!({"msg": "", "description": "Who comes"});
    assert_eq!(s.post(&confirm, &words).0, 400);
    let entry = s.list("uploads").pop().unwrap();
    assert_eq!(
        entry["readable"],
        json!(["name", "type", "bytes", "description"])
    );
    assert_eq!(
        (&entry["encrypted"], &entry["plain"]),
        (&json!(false), &json!(true))
    );
    // One file, however many of its requests were readable.
    assert_eq!(s.plain(), json!({"sends": 1, "edits": 1, "files": 1}));

    // A room that is not encrypted has nothing to count.
    let m = json!({"_id": "open", "rid": "demo-inbox", "msg": "Hello"});
    assert_eq!(s.post("chat.sendMessage", &json!({"message": m})).0, 200);
    let sent = s.list("sent").pop().unwrap();
    assert_eq!(
        (&sent["encrypted"], &sent["plain"]),
        (&json!(false), &json!(false))
    );
    assert_eq!(s.plain()["sends"], 1);

    // A key id that the mock does not have, and a content that is broken.
    let content = |kid: &Value| {
        json!({"algorithm": "rc.v2.aes-sha2", "kid": kid, "iv": "AAAAAAAAAAAAAAAA",
               "ciphertext": "A".repeat(44)})
    };
    for (id, kid, opened) in [
        ("other", json!("another"), Value::Null),
        ("broken", kid, json!(false)),
    ] {
        let m = json!({"_id": id, "rid": PARTY, "t": "e2e", "content": content(&kid)});
        assert_eq!(s.post("chat.sendMessage", &json!({"message": m})).0, 200);
        assert_eq!(s.list("sent").pop().unwrap()["opened"], opened, "{id}");
    }
}

#[test]
fn a_sealed_message_with_something_readable_beside_it_is_counted() {
    let s = Set::locked("keys");
    let words = json!("The cake is hidden.");
    let content = seal(1, &json!({"msg": words}));
    let mut sends = 0;
    let mut send = |id: &str, more: &Value, beside: &Value, plain: bool| {
        let mut m = json!({"_id": id, "rid": PARTY, "t": "e2e", "content": content,
                           "e2eMentions": {"e2eUserMentions": ["@leo"]}});
        let mut body = json!({});
        for (into, from) in [(&mut m, more), (&mut body, beside)] {
            for (k, v) in from.as_object().unwrap() {
                into[k] = v.clone();
            }
        }
        body["message"] = m;
        let _ = s.post("chat.sendMessage", &body);
        let sent = s.list("sent").pop().unwrap();
        assert_eq!(
            (&sent["id"], &sent["opened"], &sent["plain"]),
            (&json!(id), &json!(true), &json!(plain))
        );
        sends += u32::from(plain);
        assert_eq!(s.plain()["sends"], sends, "{id}");
    };
    let none = json!({});
    let empty = json!({"msg": "", "attachments": [], "md": null});
    send("sealed", &empty, &none, false);
    let link = json!(["https://example.com/cake"]);
    for (id, more) in [
        ("msg", json!({"msg": words})),
        (
            "md",
            json!({"md": [{"type": "PARAGRAPH", "value": [words]}]}),
        ),
        ("alias", json!({"alias": words})),
        ("fields", json!({"customFields": {"note": words}})),
    ] {
        send(id, &more, &none, true);
    }
    send("links", &none, &json!({"previewUrls": link}), true);

    // An edit: the server refuses the two together, and it counts.
    let edit = |more: &Value| {
        let mut body = json!({"roomId": PARTY, "msgId": "demo-party-own", "content": content});
        for (k, v) in more.as_object().unwrap() {
            body[k] = v.clone();
        }
        let (status, answer) = s.post("chat.update", &body);
        (status, answer, s.list("changes").pop().unwrap())
    };
    let (status, _, entry) = edit(&none);
    assert_eq!((status, &entry["plain"]), (200, &json!(false)));
    let more = [
        json!({"text": words}),
        json!({"previewUrls": link}),
        json!({"customFields": {"note": words}}),
    ];
    for (n, more) in more.iter().enumerate() {
        let (status, answer, entry) = edit(more);
        assert_eq!(
            (status, &answer["errorType"]),
            (400, &json!("invalid-params"))
        );
        assert_eq!(
            (&entry["opened"], &entry["plain"], &entry["done"]),
            (&json!(true), &json!(true), &json!(false))
        );
        assert_eq!(s.plain()["edits"], n + 1);
    }
    // Judged by the message's own room, not by the one that is named.
    let body = json!({"roomId": "demo-inbox", "msgId": "demo-party-own", "text": words});
    s.post("chat.update", &body);
    assert_eq!(s.plain()["edits"], more.len() + 1);
}

#[test]
fn a_file_by_hand_is_judged_by_its_bytes_and_by_what_is_not_sealed() {
    let s = Set::locked("keys");
    let hand = ByHand::new();
    let (right, other) = (sha256(&hand.clear), sha256(b"another file"));
    let clear = "Leo, Sam and Priya come.";
    let files = || s.plain()["files"].as_u64().unwrap();
    let last = || s.list("uploads").pop().unwrap();

    // Sealed as it has to be. A caption this short stands in every ciphertext.
    for caption in ["2", "a", "app"] {
        let content = seal(1, &hand.about(Some(right.clone()), caption));
        let file = s.media(Some(&content), &hand.bytes);
        let entry = s.confirm(&file, &hand.confirm(Some(right.clone()), caption));
        assert_eq!(
            (&entry["opened"], &entry["current"], &entry["readable"]),
            (&json!(true), &json!(true), &json!([])),
            "{caption}"
        );
        assert_eq!(entry["inside"]["sha256"], right);
        assert_eq!(files(), 0, "{caption}");
    }

    // Another file's hash, in the first request or only in the second.
    for (first, second) in [(&other, &right), (&right, &other)] {
        let content = seal(1, &hand.about(Some(first.clone()), ""));
        let file = s.media(Some(&content), &hand.bytes);
        assert_eq!(last()["opened"], *first == right);
        let entry = s.confirm(&file, &hand.confirm(Some(second.clone()), ""));
        assert_eq!(
            (&entry["opened"], &entry["plain"]),
            (&json!(false), &json!(false))
        );
    }

    // The bytes as they are under sealed names.
    let about = |sha256: Option<String>| seal(1, &hand.about(sha256, ""));
    let open = json!({"name": "guests.txt", "type": "text/plain"});
    let hash = Some(sha256(clear.as_bytes()));
    for (n, content) in [
        Some(about(hash.clone())),
        Some(about(None)),
        None,
        Some(open),
    ]
    .iter()
    .enumerate()
    {
        let file = s.media(content.as_ref(), clear);
        assert_eq!(files(), n as u64 + 1, "{n}: seen before the confirm");
        let entry = s.confirm(&file, &hand.confirm(hash.clone(), ""));
        assert_ne!(entry["opened"], true, "{n}");
        assert_eq!(entry["plain"], true, "{n}");
        assert!(
            entry["readable"]
                .as_array()
                .unwrap()
                .contains(&json!("bytes"))
        );
        assert_eq!(files(), n as u64 + 1);
    }

    // Under a key that is not known the confirm alone tells it.
    let mut unknown = about(hash.clone());
    unknown["kid"] = json!("another");
    let before = files();
    let file = s.media(Some(&unknown), clear);
    assert_eq!((last()["opened"].clone(), files()), (Value::Null, before));
    let entry = s.confirm(&file, &hand.confirm(hash.clone(), ""));
    assert_eq!(entry["readable"], json!(["bytes"]));
    assert_eq!(files(), before + 1);

    // Words of the sealed part that stand beside it as well.
    let before = files();
    let caption = "The list of the guests";
    let mut content = seal(1, &hand.about(Some(right.clone()), caption));
    content["title"] = json!("guests.txt");
    s.media(Some(&content), &hand.bytes);
    assert_eq!(last()["readable"], json!(["name"]));
    let content = seal(1, &hand.about(Some(right.clone()), caption));
    for (n, (more, what)) in [
        (json!({"fileName": "guests.txt"}), "name"),
        (json!({"customFields": {"note": caption}}), "description"),
    ]
    .iter()
    .enumerate()
    {
        let file = s.media(Some(&content), &hand.bytes);
        assert_eq!(last()["plain"], false);
        let mut body = hand.confirm(Some(right.clone()), caption);
        for (k, v) in more.as_object().unwrap() {
            body[k] = v.clone();
        }
        let entry = s.confirm(&file, &body);
        assert_eq!(
            (&entry["opened"], &entry["readable"]),
            (&json!(true), &json!([what]))
        );
        assert_eq!(files(), before + 2 + n as u64);
    }
}

#[test]
fn a_readable_upload_that_breaks_off_is_counted() {
    let s = Set::locked("keys");
    // The connection ends before the length that the head promises.
    let cut = |body: &str| {
        let host = s.url.strip_prefix("http://").unwrap();
        let mut c = TcpStream::connect(host).unwrap();
        let [id, token] = &s.who;
        let head = format!(
            "POST /api/v1/rooms.media/{PARTY} HTTP/1.1\r\nhost: {host}\r\n{}: {}\r\n{}: {}\r\n\
             content-type: multipart/form-data; boundary=xy\r\ncontent-length: {}\r\n\r\n",
            id.0,
            id.1,
            token.0,
            token.1,
            body.len() + 100
        );
        c.write_all(format!("{head}{body}").as_bytes()).unwrap();
    };
    let requests = || {
        let all = s.p.ok("GET", &format!("/__mock/requests?id={}", s.id));
        let path = format!("/api/v1/rooms.media/{PARTY}");
        let all = all.as_array().unwrap();
        all.iter().filter(|r| r["path"] == *path).count()
    };
    let half = |name: &str, mime: &str| {
        let whole = form(name, mime, "Leo and Sam come");
        whole.strip_suffix("\r\n--xy--\r\n").unwrap().to_owned()
    };
    // Sealed as far as one can see: the content may have been on its way.
    cut(&half(&"a".repeat(64), "application/octet-stream"));
    wait("the first upload", || requests() == 1);
    cut(&half("guests.txt", "text/plain"));
    wait("the readable one", || s.plain()["files"] == 1);
    assert_eq!(requests(), 2);
    assert_eq!(s.plain()["files"], 1);
    assert!(s.list("uploads").is_empty());
}

#[test]
fn a_rooms_key_comes_at_a_command_and_another_member_changes_it() {
    let s = Set::unlocked();
    let room = s.app.open(GIFTS);
    wait("the room to wait", || {
        room.snapshot().header.encryption.key == RoomKeyState::WaitingKeys
    });
    assert_eq!(
        room.snapshot().header.encryption.body,
        Some(EncryptedBody::WaitingKeys)
    );
    assert_eq!(
        why(&room, "demo-gifts-last"),
        Some(EncryptedReason::Waiting)
    );
    let given = s.control(&format!("roomKey?how=offer&rid={GIFTS}"));
    assert_eq!(given, json!({"rooms": [GIFTS]}));
    wait_opened(&room, "demo-gifts-last", "Then we share the price.");
    wait("the key to be taken", || {
        let sub = s.sub(GIFTS);
        sub["E2EKey"].is_string() && sub["E2ESuggestedKey"].is_null()
    });
    let first = s.room(GIFTS)["e2eKeyId"].clone();
    // The list of who waits goes with the last one, not only its entry: the
    // app asks for the public keys as long as there is one.
    assert!(s.room(GIFTS)["usersWaitingForE2EKeys"].is_null());
    checked(&s, &room, "I pay a part.", &first);

    // Another key: the old messages stay open, the room waits for the new one.
    let second = s.control(&format!("roomKey?how=change&rid={GIFTS}"))["kid"].clone();
    assert_ne!(first, second);
    assert_eq!(s.room(GIFTS)["e2eKeyId"], second);
    let sub = s.sub(GIFTS);
    assert!(sub["E2EKey"].is_null());
    assert_eq!(sub["oldRoomKeys"][0]["e2eKeyId"], first);
    let waiting = s.room(GIFTS)["usersWaitingForE2EKeys"].clone();
    assert_eq!(waiting[0]["userId"], "demo-maya");
    wait("the room to wait again", || {
        room.snapshot().header.encryption.key == RoomKeyState::WaitingKeys
    });
    // Without a room: all that wait. This time set at once.
    assert_eq!(s.control("roomKey?how=set"), json!({"rooms": [GIFTS]}));
    wait("the new key", || {
        room.snapshot().header.encryption.key == RoomKeyState::Ready
    });
    checked(&s, &room, "And I write the card.", &second);
    // Under the key before it opens, too, and is told apart.
    let content = seal(3, &json!({"msg": "Late."}));
    assert_eq!(content["kid"], first);
    let m = json!({"_id": "late", "rid": GIFTS, "t": "e2e", "content": content});
    assert_eq!(s.post("chat.sendMessage", &json!({"message": m})).0, 200);
    let edit = json!({"roomId": GIFTS, "msgId": "late", "content": content});
    assert_eq!(s.post("chat.update", &edit).0, 200);
    for list in ["sent", "changes"] {
        let entry = s.list(list).pop().unwrap();
        assert_eq!(
            (&entry["opened"], &entry["current"]),
            (&json!(true), &json!(false)),
            "{list}"
        );
    }
    wait_opened(&room, "demo-gifts-leo", "I know a shop that has one.");
    assert_eq!(s.plain(), json!({"sends": 0, "edits": 0, "files": 0}));

    for wrong in [
        "roomKey?how=offer&rid=demo-inbox",
        "roomKey?how=change",
        "roomKey?how=late",
        "keys?do=password",
        "keys?do=lose",
        "factor?value=finger",
        "rooms?do=message&rid=demo-party&from=ines&text=x&plain=2",
    ] {
        s.refused(wrong);
    }
}

#[test]
fn the_app_makes_the_key_of_a_room_without_one() {
    let s = Set::unlocked();
    let room = s.app.open(CHOIR);
    keys_wait("the room's own key", || {
        room.snapshot().header.encryption.key == RoomKeyState::Ready
            && s.sub(CHOIR)["E2EKey"].is_string()
    });
    let kid = s.room(CHOIR)["e2eKeyId"].clone();
    assert!(kid.is_string());
    checked(&s, &room, "Who sings the low part?", &kid);
    // Leo has a public key and got the room's, Sam has none.
    let path = format!("e2e.getUsersOfRoomWithoutKey?rid={CHOIR}");
    wait("the key for the others", || {
        s.get(&path)["users"] == json!([])
    });
    let made = s.control(&format!(
        "rooms?do=message&rid={CHOIR}&from=leo&text=I%20do."
    ));
    wait_opened(&room, made["id"].as_str().unwrap(), "I do.");
}

#[test]
fn others_write_edit_reply_and_react_sealed() {
    let s = Set::unlocked();
    let room = s.app.open(PARTY);
    wait_opened(&room, "demo-party-last", "See you at the gate.");
    let make = |what: &str| {
        let made = s.control(&format!("rooms?rid={PARTY}&{what}"));
        made["id"].as_str().unwrap_or_default().to_owned()
    };
    let id = make("do=message&from=ines&text=He%20is%20coming.");
    wait_opened(&room, &id, "He is coming.");
    let held = s.message(&id);
    assert_eq!((&held["t"], &held["msg"]), (&json!("e2e"), &json!("")));
    assert!(!held.to_string().contains("coming"));
    make(&format!("do=edit&id={id}&text=He%20is%20here."));
    wait_opened(&room, &id, "He is here.");
    make(&format!("do=react&id={id}&from=leo&emoji=joy"));
    wait("the reaction", || {
        row(&room, &id).is_some_and(|r| r.reactions.len() == 1)
    });
    let named = make("do=message&from=leo&mention=me&text=quick");
    wait_opened(&room, &named, "@Maya Chen quick");
    let thread = s.app.thread(PARTY, "demo-party-thread");
    let reply = make("do=reply&tmid=demo-party-thread&from=sam&text=I%20run.");
    wait_opened(&thread, &reply, "I run.");
    // An edit keeps the file beside it.
    make("do=edit&id=demo-party-picture&text=This%20one%20is%20his.");
    wait_opened(&room, "demo-party-picture", "This one is his.");
    assert_eq!(
        row(&room, "demo-party-picture").unwrap().attachments.len(),
        1
    );

    // Also under another key than the one it was sealed with.
    s.control(&format!("roomKey?how=change&rid={PARTY}"));
    s.control(&format!("roomKey?how=set&rid={PARTY}"));
    make("do=edit&id=demo-party-picture&text=It%20is%20Leo%27s.");
    wait_opened(&room, "demo-party-picture", "It is Leo's.");
    assert_eq!(
        row(&room, "demo-party-picture").unwrap().attachments.len(),
        1
    );

    let readable = make("do=message&from=sam&text=Oh%20no.&plain=1");
    wait("the readable message", || {
        row(&room, &readable).is_some_and(|r| r.encrypted.is_none())
    });
    assert_eq!(s.message(&readable)["msg"], "Oh no.");
    make(&format!("do=edit&id={id}&text=He%20left.&plain=1"));
    wait("the readable edit", || {
        row(&room, &id).unwrap().encrypted == Some(EncryptedMark::DecryptedPlaintextEdited)
    });
    make(&format!("do=delete&id={id}"));
    wait("the end of the message", || row(&room, &id).is_none());
    // What others do is no send of the user's.
    assert_eq!(s.plain(), json!({"sends": 0, "edits": 0, "files": 0}));

    // Off and on again: the room has the key it had.
    let kid = s.room(PARTY)["e2eKeyId"].clone();
    make("do=state&encrypted=0");
    make("do=state&encrypted=1");
    assert_eq!(s.room(PARTY)["e2eKeyId"], kid);
    let id = make("do=message&from=ines&text=Still%20sealed.");
    wait_opened(&room, &id, "Still sealed.");
}

#[test]
fn the_settings_change_what_the_app_seals() {
    let s = Set::unlocked();
    let room = s.app.open(PARTY);
    let encryption = || room.snapshot().header.encryption;
    wait("the room", || encryption().key == RoomKeyState::Ready);
    assert!(encryption().files_encrypted);
    s.control("setting?key=E2E_Enable_Encrypt_Files&value=false");
    wait("files to go readable", || !encryption().files_encrypted);
    // A sealed one is refused then, in the server's words.
    let kind = ("content-type", "multipart/form-data; boundary=xy");
    let content = json!({"algorithm": "rc.v2.aes-sha2", "kid": "k", "iv": "AAAA",
                         "ciphertext": "AAAA"});
    let body = format!(
        "--xy\r\nContent-Disposition: form-data; name=\"content\"\r\n\r\n{content}\r\n{}",
        form(&"a".repeat(64), "application/octet-stream", "sealed")
    );
    let path = format!("rooms.media/{PARTY}");
    let (status, answer) = s.request("POST", &path, kind, &body);
    let error = "Encrypted file not allowed [error-invalid-file-type]";
    assert_eq!((status, &answer["error"]), (400, &json!(error)));
    s.control("setting?key=E2E_Enable_Encrypt_Files&value=true");
    wait("files to be sealed", || encryption().files_encrypted);
    assert_eq!(s.request("POST", &path, kind, &body).0, 200);
    assert_eq!(s.plain()["files"], 0);

    let send = |id: &str| {
        let m = json!({"_id": id, "rid": PARTY, "msg": "readable"});
        s.post("chat.sendMessage", &json!({"message": m})).0
    };
    assert_eq!(send("one"), 400);
    s.control("setting?key=E2E_Allow_Unencrypted_Messages&value=true");
    assert_eq!(send("two"), 200);
    assert_eq!(s.plain()["sends"], 2, "taken or not, both were readable");
    s.control("setting?key=E2E_Allow_Unencrypted_Messages&value=false");

    s.control("setting?key=E2E_Enable&value=false");
    s.app.wait_keys(Encryption::ReadOnly);
    s.control("setting?key=E2E_Enable&value=true");
    s.app.wait_keys(Encryption::Ready);
    s.refused("setting?key=E2E_Enable&value=maybe");
}

#[test]
fn the_requests_about_keys_are_held_failed_and_lost() {
    let p = Program::start();
    let (id, url) = p.server("keys-new");
    let answer = |on: &str, how: &str| {
        p.ok("POST", &format!("/__mock/answer?id={id}&on={on}&how={how}"));
    };
    let asked = |name: &str| {
        let all = p.ok("GET", &format!("/__mock/requests?id={id}"));
        let all = all.as_array().unwrap();
        let path = format!("/api/v1/{name}");
        all.iter().filter(|r| r["path"] == *path).count()
    };
    answer("fetch-keys", "error");
    let app = signed_in(&url);
    wait("the failure", || {
        matches!(app.account.state().encryption, Encryption::Failed { .. })
    });
    assert_eq!(asked("e2e.setUserPublicAndPrivateKeys"), 0);
    // The pair is stored, and the app does not hear so.
    answer("save-keys", "lost");
    answer("fetch-keys", "ok");
    let a = app.account.clone();
    let retry = std::thread::spawn(move || {
        futures::executor::block_on(async move { a.encryption_retry().await })
    });
    keys_wait("the pair to be sent", || {
        asked("e2e.setUserPublicAndPrivateKeys") > 0
    });
    let (_, who) = sign_in(&url);
    let kept = || get(&url, "/api/v1/e2e.fetchMyKeys", &who).1["public_key"].clone();
    wait("the pair to be kept", || kept().is_string());
    let key = kept();
    answer("save-keys", "ok");
    keys_wait("the end of the retry", || retry.is_finished());
    let _ = retry.join().unwrap();
    // Whatever it takes, the app ends with the pair that the server has.
    keys_wait("the keys", || {
        if matches!(app.account.state().encryption, Encryption::Failed { .. }) {
            let a = app.account.clone();
            let _ = app.slow(async move { a.encryption_retry().await });
        }
        app.account.state().encryption == Encryption::PassphraseToSave
    });
    assert_eq!(kept(), key);

    // The rooms' requests have one name.
    answer("room-keys", "error");
    let path = "/api/v1/e2e.getUsersOfRoomWithoutKey?rid=demo-party";
    assert_eq!(get(&url, path, &who).0, 500);
    answer("room-keys", "ok");
    assert_eq!(get(&url, path, &who).0, 200);
    let refused = format!("/__mock/answer?id={id}&on=save-keys&how=not-found");
    assert_eq!(p.call("POST", &refused).0, 400);
}

#[test]
fn held_keys_keep_the_app_loading_and_lost_ones_are_stored() {
    let p = Program::start();
    let (id, url) = p.server("keys");
    let answer = |on: &str, how: &str| {
        p.ok("POST", &format!("/__mock/answer?id={id}&on={on}&how={how}"));
    };
    answer("fetch-keys", "hold");
    let app = App::new(&url);
    assert_eq!(app.login("any"), SIGNED_IN);
    wait("the held request", || {
        let all = p.ok("GET", &format!("/__mock/requests?id={id}"));
        let mut all = all.as_array().unwrap().iter();
        all.any(|r| r["path"] == "/api/v1/e2e.fetchMyKeys")
    });
    // The window only bounds what must not happen.
    let end = Instant::now() + Duration::from_millis(700);
    while Instant::now() < end {
        assert_eq!(app.account.state().encryption, Encryption::Loading);
        std::thread::sleep(Duration::from_millis(20));
    }
    answer("fetch-keys", "ok");
    app.wait_keys(Encryption::PassphraseNeeded { last_wrong: false });

    // Without an answer, and done.
    let (_, url) = {
        let (id, url) = p.server("keys-new");
        p.ok(
            "POST",
            &format!("/__mock/answer?id={id}&on=save-keys&how=lost"),
        );
        (id, url)
    };
    let (_, who) = sign_in(&url);
    let headers: Vec<_> = who.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let body = json!({"public_key": "{}", "private_key": "mine"}).to_string();
    let path = "/api/v1/e2e.setUserPublicAndPrivateKeys";
    assert_eq!(http(&url, "POST", path, &headers, &body), None);
    let kept = get(&url, "/api/v1/e2e.fetchMyKeys", &who).1;
    assert_eq!(kept["private_key"], "mine");
}

#[test]
fn another_password_and_another_pair() {
    let s = Set::locked("keys");
    s.app
        .wait_keys(Encryption::PassphraseNeeded { last_wrong: false });
    s.app.logout();
    s.control("keys?do=password&value=another%20password");
    let app = signed_in(&s.url);
    app.wait_keys(Encryption::PassphraseNeeded { last_wrong: false });
    assert!(app.unlock(PASSWORD).is_err());
    assert_eq!(app.unlock("another password"), Ok(()));
    let room = app.open(PARTY);
    wait_opened(&room, "demo-party-last", "See you at the gate.");

    // A reset in another client ends every session.
    let made = s.control("keys?do=pair");
    app.wait_signed_out(SignedOutReason::SessionExpired);
    let app = signed_in(&s.url);
    app.wait_keys(Encryption::PassphraseNeeded { last_wrong: false });
    assert_eq!(app.unlock(made["password"].as_str().unwrap()), Ok(()));
    let room = app.open(PARTY);
    wait_opened(&room, "demo-party-last", "See you at the gate.");

    s.control("keys?do=reset");
    app.wait_signed_out(SignedOutReason::SessionExpired);
    s.refused("keys?do=password&value=any");
    let app = signed_in(&s.url);
    app.wait_keys(Encryption::PassphraseToSave);
}

#[test]
fn a_reset_asks_for_each_factor() {
    let wrong = Err(FfiError::TwoFactorInvalid);
    for (name, factor, bad, good) in [
        ("none", CredentialFactor::None, "", ""),
        ("password", CredentialFactor::Password, "wrong", "right"),
        ("app", CredentialFactor::Totp, "000000", "123456"),
        ("mail", CredentialFactor::Email, "000000", "123456"),
    ] {
        let s = Set::locked("keys");
        assert_eq!(s.app.factor(), Some(CredentialFactor::Password));
        s.control(&format!("factor?value={name}"));
        wait("the factor", || s.app.factor() == Some(factor));
        // Asked for without one, the server names it.
        let (status, body) = s.post("users.resetE2EKey", &json!({"userId": "demo-leo"}));
        assert_eq!(status, 400);
        let expected = match name {
            "none" => Value::Null,
            "password" => json!("password"),
            "app" => json!("totp"),
            _ => json!("email"),
        };
        assert_eq!(body["details"]["method"], expected, "{name}");
        if factor == CredentialFactor::Email {
            let a = s.app.account.clone();
            on_app(async move { a.request_profile_code().await }).unwrap();
        }
        s.app
            .wait_keys(Encryption::PassphraseNeeded { last_wrong: false });
        if !bad.is_empty() {
            assert_eq!(s.app.reset(factor, bad), wrong, "{name}");
            assert!(s.sub(PARTY)["E2EKey"].is_string());
        }
        assert_eq!(s.app.reset(factor, good), Ok(()), "{name}");
        s.app.wait_out();
        assert_eq!(get(&s.url, "/api/v1/me", &s.who).0, 401, "{name}");
        // Nothing of the old keys is there.
        let (_, who) = sign_in_with(&s, name);
        let keys = get(&s.url, "/api/v1/e2e.fetchMyKeys", &who).1;
        assert_eq!(keys, json!({"success": true}));
        let path = format!("/api/v1/subscriptions.getOne?roomId={PARTY}");
        let sub = get(&s.url, &path, &who).1["subscription"].clone();
        for key in ["E2EKey", "E2ESuggestedKey", "oldRoomKeys"] {
            assert!(sub[key].is_null(), "{name}: {key}");
        }
    }
}

/// A login, which asks for the code of an app or a mail, not for the password.
fn sign_in_with(s: &Set, factor: &str) -> (u16, [(&'static str, String); 2]) {
    let mut body = json!({"user": "any", "password": "any"});
    let login = |body: &Value| {
        let answer = http(&s.url, "POST", "/api/v1/login", &[], &body.to_string()).unwrap();
        let v: Value = serde_json::from_str(&answer.1).unwrap();
        (answer.0, v["data"].clone())
    };
    let coded = matches!(factor, "app" | "mail");
    if coded {
        assert_eq!(login(&body).0, 401);
        body["code"] = json!("123456");
    }
    let (status, data) = login(&body);
    assert_eq!(status, 200, "{factor}");
    let field = |name: &str| data[name].as_str().unwrap().to_owned();
    (
        status,
        [
            ("x-user-id", field("userId")),
            ("x-auth-token", field("authToken")),
        ],
    )
}

#[test]
fn a_reset_fails_and_is_held() {
    let s = Set::locked("keys");
    s.app
        .wait_keys(Encryption::PassphraseNeeded { last_wrong: false });
    s.control("answer?on=reset-keys&how=error");
    let failed = s.app.reset(CredentialFactor::Password, "right");
    assert!(failed.is_err());
    s.control("answer?on=reset-keys&how=hold");
    let a = s.app.account.clone();
    let held = std::thread::spawn(move || {
        let proof = Some("right".to_owned());
        futures::executor::block_on(async move {
            a.encryption_reset_keys(CredentialFactor::Password, proof)
                .await
        })
    });
    // Done, and the session has ended before the answer comes.
    s.app.wait_signed_out(SignedOutReason::SessionExpired);
    let (_, who) = sign_in(&s.url);
    let keys = get(&s.url, "/api/v1/e2e.fetchMyKeys", &who).1;
    assert_eq!(keys, json!({"success": true}));
    s.control("answer?on=reset-keys&how=ok");
    keys_wait("the end of the reset", || held.is_finished());
    // Whatever the call says of a session that is gone.
    let _ = held.join().unwrap();
}

#[test]
fn a_reset_without_an_answer_ends_the_session() {
    let s = Set::locked("keys");
    s.app
        .wait_keys(Encryption::PassphraseNeeded { last_wrong: false });
    s.control("answer?on=reset-keys&how=lost");
    // Done all the same: the session ends, whatever the call says.
    let _ = s.app.reset(CredentialFactor::Password, "right");
    s.app.wait_signed_out(SignedOutReason::SessionExpired);
    let (_, who) = sign_in(&s.url);
    let keys = get(&s.url, "/api/v1/e2e.fetchMyKeys", &who).1;
    assert_eq!(keys, json!({"success": true}));
}

#[test]
fn the_requests_answer_and_refuse_as_the_server_does() {
    let s = Set::locked("keys");
    let refused = |path: &str, body: Value, kind: &str| {
        let (status, answer) = s.post(path, &body);
        assert_eq!(
            (status, &answer["errorType"]),
            (400, &json!(kind)),
            "{path}"
        );
    };
    let mine = s.get("e2e.fetchMyKeys");
    let pair = json!({"public_key": mine["public_key"], "private_key": "{}"});
    refused(
        "e2e.setUserPublicAndPrivateKeys",
        pair.clone(),
        "error-keys-already-set",
    );
    let mut forced = pair;
    forced["force"] = json!(true);
    assert_eq!(s.post("e2e.setUserPublicAndPrivateKeys", &forced).0, 200);
    assert_eq!(s.get("e2e.fetchMyKeys")["private_key"], "{}");

    refused(
        "e2e.setRoomKeyID",
        json!({"rid": PARTY, "keyID": "k"}),
        "error-room-e2e-key-already-exists",
    );
    refused(
        "e2e.setRoomKeyID",
        json!({"rid": "nowhere", "keyID": "k"}),
        "error-invalid-room",
    );
    for name in ["accept", "reject"] {
        let path = format!("e2e.{name}SuggestedGroupKey");
        refused(
            &path,
            json!({"rid": PARTY}),
            "error-no-suggested-key-available",
        );
        refused(
            &path,
            json!({"rid": "nowhere"}),
            "error-subscription-not-found",
        );
    }
    // The app makes no key while its own are locked.
    s.refused("roomKey?how=offer&rid=demo-choir");
    s.control(&format!("roomKey?how=offer&rid={GIFTS}"));
    // The app cannot take it: its keys are locked.
    let there = s.sub(GIFTS)["E2ESuggestedKey"].clone();
    assert!(there.is_string());
    let me = json!([{"rid": GIFTS}]);
    assert_eq!(s.post("e2e.rejectSuggestedGroupKey", &me[0]).0, 200);
    assert!(s.sub(GIFTS)["E2ESuggestedKey"].is_null());
    let without = s.get(&format!("e2e.getUsersOfRoomWithoutKey?rid={GIFTS}"));
    assert_eq!(without["users"][0]["_id"], "demo-maya");
    assert_eq!(without["users"][0]["e2e"]["public_key"], mine["public_key"]);

    // A room's new key: the old one is kept, the others wait for the new one.
    let reset = |rid: &str| {
        let body = json!({"rid": rid, "e2eKey": "newkey", "e2eKeyId": "new"});
        s.post("e2e.resetRoomKey", &body)
    };
    let (status, answer) = reset(PARTY);
    assert_eq!(
        (status, &answer["error"]),
        (403, &json!("error-not-allowed"))
    );
    let body = json!({"rid": CHOIR, "keyID": "old"});
    assert_eq!(s.post("e2e.setRoomKeyID", &body).0, 200);
    let give = |uid: &str| {
        let body = json!({"rid": CHOIR, "uid": uid, "key": "oldkey"});
        assert_eq!(s.post("e2e.updateGroupKey", &body).0, 200);
    };
    give("demo-maya");
    give("demo-leo");
    assert_eq!(s.sub(CHOIR)["E2EKey"], "oldkey");
    assert_eq!(reset(CHOIR).0, 200);
    let sub = s.sub(CHOIR);
    assert_eq!(
        (&sub["E2EKey"], &sub["oldRoomKeys"][0]["E2EKey"]),
        (&json!("newkey"), &json!("oldkey"))
    );
    let path = format!("e2e.fetchUsersWaitingForGroupKey?roomIds[]={CHOIR}");
    let waiting = |s: &Set| s.get(&path)["usersWaitingForE2EKeys"].clone();
    assert_eq!(waiting(&s)[CHOIR][0]["_id"], "demo-leo");
    let keys = json!({CHOIR: [{"_id": "demo-leo", "key": "newkey"}]});
    let body = json!({"usersSuggestedGroupKeys": keys});
    assert_eq!(s.post("e2e.provideUsersSuggestedGroupKeys", &body).0, 200);
    assert_eq!(waiting(&s), json!({}));
    assert!(s.room(CHOIR)["usersWaitingForE2EKeys"].is_null());
    s.control("setting?key=E2E_Enable&value=false");
    assert_eq!(waiting(&s), json!({}));
}

#[test]
fn a_reset_by_hand_takes_the_code_as_the_server_does() {
    let s = Set::locked("keys");
    // The offer has the key before it as well.
    s.control(&format!("roomKey?how=change&rid={GIFTS}"));
    s.control(&format!("roomKey?how=offer&rid={GIFTS}"));
    assert!(s.sub(GIFTS)["suggestedOldRoomKeys"].is_array());

    // The other user is refused only once the code is right.
    let other = json!({"userId": "demo-leo"}).to_string();
    let reset = |method: Option<&str>, code: &str, body: &str| {
        let [id, token] = &s.who;
        let mut headers = vec![(id.0, id.1.as_str()), (token.0, token.1.as_str())];
        headers.extend(method.map(|method| ("x-2fa-method", method)));
        headers.push(("x-2fa-code", code));
        let path = "/api/v1/users.resetE2EKey";
        let (status, body) = http(&s.url, "POST", path, &headers, body).unwrap();
        let body: Value = serde_json::from_str(&body).unwrap();
        (status, body["errorType"].clone())
    };
    let (invalid, taken) = (json!("totp-invalid"), json!("error-not-allowed"));
    let digest = sha256(b"my password");
    let password = Some("password");
    assert_eq!(
        reset(password, "my password", &other),
        (400, invalid.clone())
    );
    let wrong = sha256(b"wrong");
    assert_eq!(reset(password, &wrong, &other), (400, invalid.clone()));
    assert_eq!(reset(password, &digest, &other), (400, taken.clone()));
    // Without a method it is checked with the user's own.
    assert_eq!(reset(None, &digest, &other), (400, taken.clone()));
    s.control("factor?value=app");
    assert_eq!(reset(None, "000000", &other), (400, invalid));
    assert_eq!(reset(None, "123456", &other), (400, taken));

    assert_eq!(reset(Some("totp"), "123456", "{}").0, 200);
    let (_, who) = sign_in_with(&s, "app");
    let path = format!("/api/v1/subscriptions.getOne?roomId={GIFTS}");
    let sub = get(&s.url, &path, &who).1["subscription"].clone();
    assert!(sub["E2ESuggestedKey"].is_null());
    assert!(
        sub["suggestedOldRoomKeys"].is_array(),
        "the server forgets it"
    );

    // Who has no keys gives a room no new one.
    let headers: Vec<_> = who.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let post = |path: &str, body: &Value| {
        let path = format!("/api/v1/{path}");
        let (status, body) = http(&s.url, "POST", &path, &headers, &body.to_string()).unwrap();
        (status, serde_json::from_str::<Value>(&body).unwrap())
    };
    let made = post("e2e.setRoomKeyID", &json!({"rid": CHOIR, "keyID": "old"}));
    assert_eq!(made.0, 200);
    let body = json!({"rid": CHOIR, "e2eKey": "newkey", "e2eKeyId": "new"});
    let (status, answer) = post("e2e.resetRoomKey", &body);
    assert_eq!(
        (status, &answer["error"]),
        (400, &json!("error-e2e-key-reset-failed"))
    );
}

/// The switch in a direct message, which needs no permission, and a new key in
/// a group of the user's.
#[test]
fn encryption_is_switched_and_a_key_is_made_anew() {
    let s = Set::unlocked();
    let switch = |room: &Arc<Room>, on: bool| {
        let room = room.clone();
        on_app(async move { room.set_encrypted(on).await })
    };
    let about = |room: &Arc<Room>| room.snapshot().header.encryption;
    let rid = "demo-dm-priya";
    let direct = s.app.open(rid);
    assert!(!about(&direct).encrypted && about(&direct).can_toggle);
    s.control("answer?on=room-settings&how=error");
    assert!(switch(&direct, true).is_err());
    s.control("answer?on=room-settings&how=lost");
    assert!(switch(&direct, true).is_err());
    wait("the switch", || about(&direct).encrypted);
    s.control("answer?on=room-settings&how=ok");
    assert_eq!(s.room(rid)["encrypted"], true);
    keys_wait("the key", || about(&direct).key == RoomKeyState::Ready);
    let kid = s.room(rid)["e2eKeyId"].clone();
    checked(&s, &direct, "Behind the curtain", &kid);
    assert_eq!(switch(&direct, false), Ok(()));
    assert!(!about(&direct).encrypted);
    let lines = || {
        let all = s.get(&format!("rooms.history?roomId={rid}&count=50"));
        let all = all["messages"].as_array().unwrap().clone();
        let t = |m: &Value| m["t"].as_str().unwrap_or_default().to_owned();
        let all: Vec<_> = all.iter().map(t).collect();
        all.into_iter()
            .filter(|t| t.starts_with("room_"))
            .collect::<Vec<_>>()
    };
    assert_eq!(lines(), ["room_e2e_disabled", "room_e2e_enabled"]);
    // Nobody has `edit-room` in this scene, so a group is not offered it.
    let refused = Err(FfiError::Refused {
        refusal: Refusal::NotAllowed,
    });
    let choir = s.app.open(CHOIR);
    assert_eq!(switch(&choir, false), refused);

    // A group of hers that somebody encrypted with a key nobody has any more.
    let plans = "demo-alone";
    s.control(&format!("rooms?do=state&rid={plans}&encrypted=1"));
    let alone = s.app.open(plans);
    keys_wait("the offer", || about(&alone).can_reset_key);
    let reset = |room: &Arc<Room>| {
        let room = room.clone();
        s.app.slow(async move { room.reset_encryption_key().await })
    };
    let kid = || s.room(plans)["e2eKeyId"].clone();
    let first = kid();
    s.control("answer?on=reset-room-key&how=error");
    assert!(reset(&alone).is_err());
    assert_eq!(kid(), first);
    s.control("answer?on=reset-room-key&how=ok");
    assert_eq!(reset(&alone), Ok(()));
    let second = kid();
    assert_ne!(second, first);
    keys_wait("the key", || about(&alone).key == RoomKeyState::Ready);
    checked(&s, &alone, "With the new key", &second);
    assert_eq!(reset(&s.app.open(PARTY)), refused);
    let writes = s.list("writes");
    let of = |w: &Value| json!([w["what"], w["rid"], w["done"]]);
    let all: Vec<_> = writes.iter().map(of).collect();
    assert_eq!(
        all,
        [
            json!(["saveRoomSettings", rid, false]),
            json!(["saveRoomSettings", rid, true]),
            json!(["saveRoomSettings", rid, true]),
            json!(["resetRoomKey", plans, false]),
            json!(["resetRoomKey", plans, true]),
        ]
    );
}

/// Who owns a group switches its encryption where the server lets owners edit.
#[test]
fn the_encryption_of_a_group_is_switched() {
    let s = Set::locked("keys-manage");
    s.app.unlocked();
    let rid = "demo-alone";
    let group = s.app.open(rid);
    let about = || group.snapshot().header.encryption;
    assert!(!about().encrypted && about().can_toggle);
    for (on, t) in [(true, "room_e2e_enabled"), (false, "room_e2e_disabled")] {
        let room = group.clone();
        let done = on_app(async move { room.set_encrypted(on).await });
        assert_eq!(done, Ok(()), "{on}");
        wait("the switch", || about().encrypted == on);
        assert_eq!(s.room(rid)["encrypted"], on);
        let all = s.get(&format!("rooms.history?roomId={rid}&count=50"));
        let newest = &all["messages"][0];
        assert_eq!(
            (&newest["t"], &newest["u"]["username"]),
            (&json!(t), &json!("maya"))
        );
        if on {
            keys_wait("the key", || about().key == RoomKeyState::Ready);
        }
    }
    // Where she only is a member it is not offered.
    assert!(!s.app.open(PARTY).snapshot().header.encryption.can_toggle);
}
