//! End-to-end encrypted files (`docs/mobile.md`, "Encrypted files") against
//! the mock server: a received file's row and its opaque address, its
//! download decrypted into the cache with its hash checked (and every way
//! out that keeps nothing), the in-memory preview of a picture, the files
//! list, the addresses of one account closed to another, and the encrypted
//! upload: only ciphertext and encrypted fields leave the device, its
//! temporary file goes on every end, refusals send nothing, a suspension
//! lets the uploads go on, encrypted or not at all. Files are encrypted here with the same
//! primitives the core uses (`rocketchat::e2e`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rocketchat::e2e::{AttachmentEncryption, EncryptedContent, FileKey, RoomKey, Sha256Hasher};
use rustket_ffi::{
    Account, AccountNotice, AccountPhase, AttachmentContent, DownloadedFile, EncryptedMark,
    Encryption, ErrorInfo, ErrorKind, FfiError, FileKind, FileOptions, FileToSend, FilesQuery,
    HostDirs, MessageRow, Refusal, Room, RoomHeader, Rustket, SendEncryption, TimelineSnapshot,
    UploadAvailability, UploadRow, UploadState, UploadsSummary,
};
use serde_json::{Value, json};
use support::account::*;
use support::block_on_foreign;
use support::mock_rc::{Gate, MockRc, Reply, Request, UID, fixture};
use support::rooms::{BOB, ENC, RoomRec, RoomsMock, T0, call, iso, message, open};

/// Key loading runs unoptimised in the test build.
const KEYS_WAIT: Duration = Duration::from_secs(120);

/// How long something that must not happen is waited for.
const WINDOW: Duration = Duration::from_millis(300);

/// The marker of an encrypted file's address.
const MARK: &str = "#rustket-e2e-";

// --- the account ----------------------------------------------------------------

fn interop() -> Value {
    serde_json::from_str(&fixture("e2e/webcrypto_interop.json")).unwrap()
}

fn field(name: &str) -> String {
    interop()[name].as_str().unwrap().to_owned()
}

/// The interop room key, which the subscription holds wrapped.
fn room_key() -> RoomKey {
    RoomKey::from_jwk_str(field("room_kid"), &field("room_key")).unwrap()
}

fn ok() -> Reply {
    Reply::json(200, json!({"success": true}))
}

/// The mock with the test rooms, E2E on, the interop keys on the server and
/// `ENC` keyed (its key wrapped in the subscription).
fn mock() -> (MockRc, Arc<RoomsMock>) {
    mock_with(true)
}

/// [`mock`]; `ENC` is encrypted, or was once and is not any more.
///
/// The keys' manager hears of a room's changes a moment after the workspace.
/// While it is behind with a room that goes off and on again, a header can
/// show files allowed by what the manager knew before, and a file that starts
/// a moment later is refused `EncryptionRequired`. A test that waits for a
/// room to encrypt begins with one that does not.
fn mock_with(encrypted: bool) -> (MockRc, Arc<RoomsMock>) {
    let mock = MockRc::start();
    let rooms = RoomsMock::install(&mock);
    mock.set_setting("E2E_Enable", json!(true));
    mock.route(
        "GET",
        "/api/v1/e2e.fetchMyKeys",
        Reply::json(
            200,
            json!({"public_key": field("public_key"), "private_key": field("node_backup"),
                   "success": true}),
        ),
    );
    mock.route("POST", "/api/v1/e2e.setUserPublicAndPrivateKeys", ok());
    mock.route("POST", "/api/v1/e2e.requestSubscriptionKeys", ok());
    let mut sub = support::rooms::subscription(ENC);
    sub["E2EKey"] = json!(field("node_wrapped"));
    let subs = support::rooms::subscriptions_with(sub);
    let rooms_list: Vec<Value> = support::rooms::rooms()
        .into_iter()
        .map(|mut r| {
            if r["_id"] == ENC {
                r["e2eKeyId"] = json!(field("room_kid"));
                r["encrypted"] = json!(encrypted);
            }
            r
        })
        .collect();
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(200, json!({"update": subs, "remove": [], "success": true})),
    );
    mock.route(
        "GET",
        "/api/v1/rooms.get",
        Reply::json(
            200,
            json!({"update": rooms_list, "remove": [], "success": true}),
        ),
    );
    (mock, rooms)
}

/// `ENC`'s history: `messages` with their `ts`.
fn history(rooms: &RoomsMock, messages: Vec<Value>) {
    let h = messages
        .into_iter()
        .map(|m| {
            let ts = rocketchat::RcDate::parse_iso(m["ts"].as_str().unwrap())
                .unwrap()
                .timestamp_millis();
            (ts, m)
        })
        .collect();
    rooms.history.lock().unwrap().insert(ENC.to_owned(), h);
}

fn wait_encryption(rec: &Recorder, e: Encryption) {
    let deadline = std::time::Instant::now() + KEYS_WAIT;
    loop {
        let seen = rec.seen.lock().unwrap();
        if seen.states.last().is_some_and(|s| s.encryption == e) {
            return;
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(!left.is_zero(), "timed out waiting for {e:?}");
        let _ = rec
            .changed
            .wait_timeout(seen, left.min(Duration::from_millis(200)))
            .unwrap();
    }
}

/// A signed-in account on `mock` whose keys are ready (`cached`: the
/// private key in the store) or locked, with `ENC` open.
struct Reader {
    rk: Arc<Rustket>,
    account: Arc<Account>,
    rec: Arc<Recorder>,
    dirs: HostDirs,
    room: Arc<Room>,
    obs: Arc<RoomRec>,
}

fn reader(mock: &MockRc, name: &str, cached: bool) -> Reader {
    reader_with(mock, name, cached, &Arc::new(HostStore::default()))
}

fn reader_with(mock: &MockRc, name: &str, cached: bool, store: &Arc<HostStore>) -> Reader {
    let (rk, account, dirs) = account_with_store(mock, name, store);
    if cached {
        let sid = rustket_core::ServerId(account.server_id());
        store.map.lock().unwrap().insert(
            (
                rustket_core::secrets::SERVICE.to_owned(),
                rustket_core::e2e::private_key_secret(&sid, UID),
            ),
            field("private_key").into_bytes(),
        );
    }
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    wait_encryption(
        &rec,
        if cached {
            Encryption::Ready
        } else {
            Encryption::PassphraseNeeded { last_wrong: false }
        },
    );
    let obs = RoomRec::new();
    let room = open(&account, ENC, &obs).unwrap();
    Reader {
        rk,
        account,
        rec,
        dirs,
        room,
        obs,
    }
}

impl Reader {
    fn downloads(&self) -> PathBuf {
        Path::new(&self.dirs.cache_dir).join("downloads")
    }

    fn row(&self, id: &str) -> MessageRow {
        let t = self
            .obs
            .wait_timeline("the decrypted row", |t| decrypted(t, id));
        support::rooms::row(&t, id).unwrap().clone()
    }
}

fn decrypted(t: &TimelineSnapshot, id: &str) -> bool {
    support::rooms::row(t, id).is_some_and(|r| r.encrypted == Some(EncryptedMark::Decrypted))
}

// --- the files ------------------------------------------------------------------

/// A file encrypted as the web does: its ciphertext and the key fields of
/// its attachment (`encryption`, `hashes`).
struct Sealed {
    cipher: Vec<u8>,
    keys: Value,
}

fn seal(plain: &[u8]) -> Sealed {
    let key = FileKey::generate();
    let mut cipher = plain.to_vec();
    key.apply(&mut cipher);
    let mut h = Sha256Hasher::new();
    h.update(plain);
    Sealed {
        cipher,
        keys: json!({
            "encryption": serde_json::to_value(key.to_attachment()).unwrap(),
            "hashes": {"sha256": h.finish_hex()},
        }),
    }
}

/// Some bytes over several chunks, with a word to look for.
fn content(word: &str, len: usize) -> Vec<u8> {
    let mut v: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
    v[..word.len()].copy_from_slice(word.as_bytes());
    v
}

/// The server's copy of an encrypted upload (the captured
/// `chat.getMessage`), as bob's message `id` of `ENC`, its envelope holding
/// `payload` under `key`; with its upload's address.
fn upload_message(id: &str, ts: i64, key: &RoomKey, payload: &Value) -> Value {
    let captured: Value =
        serde_json::from_str(&fixture("e2e/chat_get_message_e2e_upload.json")).unwrap();
    let mut m = captured["message"].clone();
    m["_id"] = json!(id);
    m["rid"] = json!(ENC);
    m["ts"] = json!(iso(ts));
    m["_updatedAt"] = json!(iso(ts));
    m["u"] = json!({"_id": BOB, "username": "bob", "name": "Bob"});
    m["content"] = key.encrypt_json(payload).unwrap().to_json();
    m
}

/// The captured upload's address on the server.
fn captured_link() -> String {
    let captured: Value =
        serde_json::from_str(&fixture("e2e/chat_get_message_e2e_upload.json")).unwrap();
    captured["message"]["attachments"][0]["title_link"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The decrypted payload of an upload (the web's shape) at `link`.
fn payload(link: &str, name: &str, mime: &str, size: usize, s: &Sealed) -> Value {
    let mut a = json!({
        "title": name, "type": "file", "title_link": link, "title_link_download": true,
        "fileId": "f-1", "encryption": s.keys["encryption"], "hashes": s.keys["hashes"],
    });
    if mime.starts_with("image/") {
        a["image_url"] = json!(link);
        a["image_type"] = json!(mime);
        a["image_size"] = json!(size);
    } else {
        a["size"] = json!(size);
        a["format"] = json!("PDF");
    }
    let file = json!({"_id": "f-1", "name": name, "type": mime, "size": size});
    json!({"msg": "the report", "attachments": [a], "files": [file], "file": file})
}

/// The address of the first file of `row`.
fn file_url(row: &MessageRow) -> String {
    match &row.attachments[0].content {
        AttachmentContent::File { url, .. } | AttachmentContent::Image { url, .. } => url.clone(),
        other => panic!("not a file: {other:?}"),
    }
}

fn download(
    account: &Arc<Account>,
    url: &str,
    name: Option<&str>,
) -> Result<DownloadedFile, FfiError> {
    let (a, url, name) = (account.clone(), url.to_owned(), name.map(str::to_owned));
    call("download", async move {
        a.download(url, name, None, None).await
    })
}

fn fetch_asset(account: &Arc<Account>, url: &str) -> Result<rustket_ffi::Asset, FfiError> {
    let (a, url) = (account.clone(), url.to_owned());
    call("fetch_asset", async move { a.fetch_asset(url).await })
}

/// A download on a foreign executor of its own; sending on the returned
/// channel drops its future (a Kotlin cancellation).
fn started(
    account: &Arc<Account>,
    url: &str,
) -> (
    tokio::sync::oneshot::Sender<()>,
    std::thread::JoinHandle<Option<Result<DownloadedFile, FfiError>>>,
) {
    let (a, url) = (account.clone(), url.to_owned());
    let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
    let thread = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async move {
                tokio::select! {
                    r = a.download(url, Some("f.bin".into()), None, None) => Some(r),
                    Ok(()) = cancelled => None,
                }
            })
    });
    (cancel, thread)
}

/// Every file under `dir` (paths relative to it).
fn files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(read) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in read.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if e.file_type().unwrap().is_dir() {
            out.extend(files(&e.path()).into_iter().map(|f| format!("{name}/{f}")));
        } else {
            out.push(name);
        }
    }
    out.sort();
    out
}

fn part_files(dir: &Path) -> Vec<String> {
    files(dir)
        .into_iter()
        .filter(|f| f.rsplit('/').next().unwrap().starts_with(".part-"))
        .collect()
}

/// Whether some file under `dir` holds `needle`.
fn any_file_holds(dir: &Path, needle: &[u8]) -> bool {
    files(dir).iter().any(|f| {
        std::fs::read(dir.join(f)).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle))
    })
}

fn refusal(r: Result<impl std::fmt::Debug, FfiError>) -> Refusal {
    match r {
        Err(FfiError::Refused { refusal }) => refusal,
        other => panic!("not a refusal: {other:?}"),
    }
}

fn gets(mock: &MockRc, path: &str) -> usize {
    mock.requests_to("GET", path).len()
}

// --- received files ---------------------------------------------------------------

/// A received encrypted file: its row names it from the decrypted message
/// (name, type, size), marks it encrypted and gives an opaque address that
/// shows nothing of its key; its download fetches the ciphertext (the
/// address without the marker), decrypts it into the cache with the
/// decrypted type, and a second call answers from the disk without a
/// request; no file under the cache holds ciphertext. Seen red with the
/// download writing what it fetched (the bytes are the ciphertext) and with
/// the rows built without the marked addresses (no file row).
#[test]
fn a_received_file_shows_and_downloads_decrypted() {
    let (mock, rooms) = mock();
    let link = captured_link();
    let plain = content("hedgewick-plain", 150_000);
    let s = seal(&plain);
    let m = upload_message(
        "file-1",
        T0 + 1_000,
        &room_key(),
        &payload(&link, "report.pdf", "application/pdf", plain.len(), &s),
    );
    history(&rooms, vec![m]);
    mock.route(
        "GET",
        &link,
        Reply::bytes(200, "application/octet-stream", s.cipher.clone()),
    );
    let r = reader(&mock, "e2e-files-read", true);
    let row = r.row("file-1");
    let [a] = &row.attachments[..] else {
        panic!("{:?}", row.attachments)
    };
    assert!(a.encrypted);
    let AttachmentContent::File {
        url,
        name,
        mime,
        size,
        ..
    } = &a.content
    else {
        panic!("{a:?}")
    };
    assert_eq!(name.as_deref(), Some("report.pdf"));
    assert_eq!(mime.as_deref(), Some("application/pdf"));
    assert_eq!(*size, Some(plain.len() as u64));
    assert!(
        url.starts_with(&format!("{}{link}{MARK}", mock.url())),
        "{url}"
    );
    let shown = format!("{row:?}");
    let enc = &s.keys["encryption"];
    for secret in [
        enc["key"]["k"].as_str().unwrap(),
        enc["iv"].as_str().unwrap(),
        s.keys["hashes"]["sha256"].as_str().unwrap(),
    ] {
        assert!(!shown.contains(secret), "the key in the row's Debug");
    }

    let got = download(&r.account, url, name.as_deref()).unwrap();
    assert_eq!(std::fs::read(&got.path).unwrap(), plain);
    assert_eq!(got.content_type.as_deref(), Some("application/pdf"));
    assert_eq!(got.size, plain.len() as u64);
    let req = mock.wait_request(|q| q.is("GET", &link));
    assert!(!req.query.contains("rustket"), "{}", req.query);
    let again = download(&r.account, url, name.as_deref()).unwrap();
    assert_eq!(again, got);
    assert_eq!(gets(&mock, &link), 1, "a second request");
    assert!(!any_file_holds(
        Path::new(&r.dirs.cache_dir),
        &s.cipher[..64]
    ));
    r.room.detach();
}

/// The mark of an address is another one in every run, the file's place on
/// the disk is not: after a restart the download answers without a request.
#[test]
fn a_downloaded_file_is_found_after_a_restart() {
    let (mock, rooms) = mock();
    let link = captured_link();
    let s = seal(b"hedgewick-again");
    let m = upload_message(
        "file-1",
        T0 + 1_000,
        &room_key(),
        &payload(&link, "g.bin", "application/octet-stream", 15, &s),
    );
    history(&rooms, vec![m]);
    mock.route(
        "GET",
        &link,
        Reply::bytes(200, "application/octet-stream", s.cipher.clone()),
    );
    let store = Arc::new(HostStore::default());
    let r = reader_with(&mock, "e2e-files-again", true, &store);
    let url = file_url(&r.row("file-1"));
    let first = download(&r.account, &url, Some("g.bin")).unwrap();
    assert_eq!(gets(&mock, &link), 1);
    r.room.detach();
    let sid = r.account.server_id();
    let dirs = r.dirs.clone();
    wait_until("the saved user", || {
        let config = rustket_core::AppConfig::load(Path::new(&dirs.config_dir)).ok();
        config.is_some_and(|c| {
            c.server(&rustket_core::ServerId(sid.clone()))
                .is_some_and(|e| e.user_id.is_some())
        }) && store.entries().contains_key(&token_entry(&sid))
    });
    drop(r);

    let rk = start_with_store(&dirs, &store);
    let account = rk.account(sid).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_state("online", online);
    wait_encryption(&rec, Encryption::Ready);
    let obs = RoomRec::new();
    let room = open(&account, ENC, &obs).unwrap();
    let t = obs.wait_timeline("the decrypted row", |t| decrypted(t, "file-1"));
    let again = file_url(support::rooms::row(&t, "file-1").unwrap());
    assert_ne!(again, url, "the mark of the run before");
    assert_eq!(download(&account, &again, Some("g.bin")).unwrap(), first);
    assert_eq!(std::fs::read(&first.path).unwrap(), b"hedgewick-again");
    assert_eq!(gets(&mock, &link), 1, "a second request");
    room.detach();
}

/// A file that does not match its hash, a body cut short (by the server's
/// close, and against its promised length) and a refused transfer keep
/// nothing: no file, no part file, no plaintext under the cache. Seen red
/// with the hash check skipped (the file was kept).
#[test]
fn damaged_files_keep_nothing() {
    let (mock, rooms) = mock();
    let link = captured_link();
    let plain = content("hedgewick-damaged", 100_000);
    let s = seal(&plain);
    let mut wrong = seal(&plain);
    wrong.keys["encryption"] = s.keys["encryption"].clone();
    wrong.keys["hashes"]["sha256"] = json!(seal(b"other").keys["hashes"]["sha256"].clone());
    let m = upload_message(
        "bad-hash",
        T0 + 1_000,
        &room_key(),
        &payload(
            &link,
            "a.bin",
            "application/octet-stream",
            plain.len(),
            &wrong,
        ),
    );
    history(&rooms, vec![m]);
    mock.route(
        "GET",
        &link,
        Reply::bytes(200, "application/octet-stream", s.cipher.clone()),
    );
    let r = reader(&mock, "e2e-files-damaged", true);
    let url = file_url(&r.row("bad-hash"));
    assert_eq!(
        refusal(download(&r.account, &url, Some("a.bin"))),
        Refusal::FileHashMismatch
    );
    assert!(
        files(&r.downloads()).is_empty(),
        "{:?}",
        files(&r.downloads())
    );

    // Cut by the server: the body ends early, without a length.
    mock.route(
        "GET",
        &link,
        Reply::bytes(200, "application/octet-stream", s.cipher[..40_000].to_vec()).without_length(),
    );
    assert_eq!(
        refusal(download(&r.account, &url, Some("b.bin"))),
        Refusal::FileHashMismatch
    );
    // Shorter than its promised length.
    mock.route(
        "GET",
        &link,
        Reply::bytes(200, "application/octet-stream", s.cipher[..40_000].to_vec())
            .without_length()
            .header("content-length", &s.cipher.len().to_string()),
    );
    let e = download(&r.account, &url, Some("c.bin")).unwrap_err();
    assert!(
        matches!(e, FfiError::Network { .. } | FfiError::Internal { .. }),
        "{e:?}"
    );
    assert!(
        files(&r.downloads()).is_empty(),
        "{:?}",
        files(&r.downloads())
    );
    assert!(!any_file_holds(Path::new(&r.dirs.cache_dir), &plain[..64]));
    r.room.detach();
}

/// A marked address whose key the account does not hold is refused before
/// any request: a token changed, and the address of one account given to
/// another account of the same server (each holds only its own keys).
/// Seen red with one registry for the process (the second account opened
/// the first one's file).
#[test]
fn a_missing_key_is_refused_without_a_request() {
    let (mock, rooms) = mock();
    let link = captured_link();
    let s = seal(b"hedgewick-key");
    let m = upload_message(
        "file-1",
        T0 + 1_000,
        &room_key(),
        &payload(&link, "k.bin", "application/octet-stream", 13, &s),
    );
    history(&rooms, vec![m]);
    mock.route(
        "GET",
        &link,
        Reply::bytes(200, "application/octet-stream", s.cipher.clone()),
    );
    let r = reader(&mock, "e2e-files-key", true);
    let url = file_url(&r.row("file-1"));
    let mut changed = url.clone();
    let last = changed.pop().unwrap();
    changed.push(if last == '0' { '1' } else { '0' });
    assert_eq!(
        refusal(download(&r.account, &changed, Some("k.bin"))),
        Refusal::FileKeyMissing
    );
    assert_eq!(
        refusal(fetch_asset(&r.account, &changed)),
        Refusal::FileKeyMissing
    );
    // Another account of the same server and user, no keys loaded.
    let (_rk2, other, _dirs2) = account_on(&mock, "e2e-files-key-other");
    let rec2 = Recorder::new();
    other.set_observer(Some(rec2.clone()));
    sign_in(&other, &rec2);
    assert_eq!(
        refusal(download(&other, &url, Some("k.bin"))),
        Refusal::FileKeyMissing
    );
    assert_eq!(refusal(fetch_asset(&other, &url)), Refusal::FileKeyMissing);
    assert_eq!(gets(&mock, &link), 0, "a request");
    // Its own account opens it.
    let got = download(&r.account, &url, Some("k.bin")).unwrap();
    assert_eq!(std::fs::read(&got.path).unwrap(), b"hedgewick-key");
    r.room.detach();
}

/// A Kotlin cancellation and a sign-out while the ciphertext arrives leave
/// no file and no part file. Seen red with the part file's guard dropped
/// (a part file stayed).
#[test]
fn cancelled_and_signed_out_downloads_keep_nothing() {
    let (mock, rooms) = mock();
    let link = captured_link();
    let plain = content("hedgewick-cancel", 100_000);
    let s = seal(&plain);
    let m = upload_message(
        "file-1",
        T0 + 1_000,
        &room_key(),
        &payload(&link, "c.bin", "application/octet-stream", plain.len(), &s),
    );
    history(&rooms, vec![m]);
    let gate = Gate::new();
    mock.route(
        "GET",
        &link,
        Reply::bytes(200, "application/octet-stream", s.cipher.clone()).body_held(30_000, &gate),
    );
    let r = reader(&mock, "e2e-files-cancel", true);
    let url = file_url(&r.row("file-1"));
    let root = r.downloads();
    let (cancel, thread) = started(&r.account, &url);
    wait_until("the part file", || !part_files(&root).is_empty());
    cancel.send(()).unwrap();
    assert!(join_within(thread).is_none());
    wait_until("the part file removed", || files(&root).is_empty());

    let (_cancel, thread) = started(&r.account, &url);
    wait_until("the part file", || !part_files(&root).is_empty());
    let a = r.account.clone();
    assert_eq!(call("logout", async move { a.logout(false).await }), Ok(()));
    assert_eq!(join_within(thread).unwrap(), Err(FfiError::NotSignedIn));
    assert!(files(&root).is_empty(), "{:?}", files(&root));
    gate.open();
    r.room.detach();
}

/// A message that is not decrypted offers no file, and a plain message that
/// names a marked address (anyone can post one) gets no file, no address
/// and no link from it. Seen red with the marked addresses accepted in any
/// message (the plain one showed the decrypted file).
#[test]
fn only_decrypted_messages_offer_files() {
    use support::rooms::BOB as BOB_ID;

    let (mock, rooms) = mock();
    let link = captured_link();
    let s = seal(b"hedgewick-only");
    let good = upload_message(
        "file-1",
        T0 + 1_000,
        &room_key(),
        &payload(&link, "o.bin", "application/octet-stream", 14, &s),
    );
    let lost = upload_message(
        "file-lost",
        T0 + 2_000,
        &RoomKey::generate(),
        &payload(&link, "o.bin", "application/octet-stream", 14, &s),
    );
    history(&rooms, vec![good, lost]);
    let r = reader(&mock, "e2e-files-only", true);
    let url = file_url(&r.row("file-1"));
    let t = r.obs.wait_timeline("the lost row", |t| {
        support::rooms::row(t, "file-lost").is_some()
    });
    let lost = support::rooms::row(&t, "file-lost").unwrap();
    assert!(lost.attachments.is_empty(), "{:?}", lost.attachments);
    assert!(!format!("{lost:?}").contains("file-upload"));

    let mut forged = message(ENC, "plain-1", T0 + 3_000, (BOB_ID, "bob"), "look");
    forged["attachments"] = json!([
        {"type": "file", "title": "forged", "title_link": url},
        {"type": "file", "title": "forged image", "title_link": url, "image_url": url},
    ]);
    support::rooms::push_message(&mock, forged);
    let t = r.obs.wait_timeline("the plain row", |t| {
        support::rooms::row(t, "plain-1").is_some()
    });
    let plain = support::rooms::row(&t, "plain-1").unwrap();
    assert!(
        !format!("{plain:?}").contains(MARK),
        "{:?}",
        plain.attachments
    );
    assert!(plain.attachments.iter().all(|a| !a.encrypted));
    r.room.detach();
}

/// An encrypted picture is previewed through `fetch_asset`: decrypted in
/// memory with its decrypted type, nothing written to the disk; one larger
/// than the bound is `Refused { ImageTooLarge }`, one whose bytes do not
/// match its hash `Refused { FileHashMismatch }`. Seen red with the preview
/// answering the fetched bytes (the ciphertext), and with the preview's hash
/// check ignored (the tampered picture was answered).
#[test]
fn encrypted_pictures_preview_in_memory() {
    let (mock, rooms) = mock();
    let small = content("hedgewick-png", 20_000);
    let big = vec![7u8; 9 * 1024 * 1024];
    let (s_small, s_big) = (seal(&small), seal(&big));
    let letter = b"<svg><rect fill=\"#7F1B9F\"/><text>Z</text></svg>";
    let s_letter = seal(letter);
    // The key of `small`, the hash of other bytes.
    let mut tampered = seal(&small);
    tampered.keys["encryption"] = s_small.keys["encryption"].clone();
    tampered.keys["hashes"] = seal(b"other").keys["hashes"].clone();
    history(
        &rooms,
        vec![
            upload_message(
                "img-4",
                T0 + 4_000,
                &room_key(),
                &payload(
                    "/file-upload/i4/dd",
                    "l.png",
                    "image/png",
                    letter.len(),
                    &s_letter,
                ),
            ),
            upload_message(
                "img-3",
                T0 + 3_000,
                &room_key(),
                &payload(
                    "/file-upload/i3/cc",
                    "t.png",
                    "image/png",
                    small.len(),
                    &tampered,
                ),
            ),
            upload_message(
                "img-1",
                T0 + 1_000,
                &room_key(),
                &payload(
                    "/file-upload/i1/aa",
                    "p.png",
                    "image/png",
                    small.len(),
                    &s_small,
                ),
            ),
            upload_message(
                "img-2",
                T0 + 2_000,
                &room_key(),
                &payload(
                    "/file-upload/i2/bb",
                    "q.png",
                    "image/png",
                    big.len(),
                    &s_big,
                ),
            ),
        ],
    );
    mock.route(
        "GET",
        "/file-upload/i1/aa",
        Reply::bytes(200, "application/octet-stream", s_small.cipher.clone()),
    );
    mock.route(
        "GET",
        "/file-upload/i2/bb",
        Reply::bytes(200, "application/octet-stream", s_big.cipher.clone()),
    );
    mock.route(
        "GET",
        "/file-upload/i3/cc",
        Reply::bytes(200, "application/octet-stream", s_small.cipher.clone()),
    );
    mock.route(
        "GET",
        "/file-upload/i4/dd",
        Reply::bytes(200, "application/octet-stream", s_letter.cipher.clone()),
    );
    let r = reader(&mock, "e2e-files-preview", true);
    let row = r.row("img-1");
    let AttachmentContent::Image {
        url,
        full_url,
        mime,
        ..
    } = &row.attachments[0].content
    else {
        panic!("{:?}", row.attachments)
    };
    assert!(row.attachments[0].encrypted);
    assert!(url.contains(MARK) && full_url.contains(MARK));
    assert_eq!(mime.as_deref(), Some("image/png"));
    let asset = fetch_asset(&r.account, url).unwrap();
    assert_eq!(asset.bytes, small);
    assert_eq!(asset.content_type.as_deref(), Some("image/png"));
    assert!(asset.letter.is_none());
    // The letter is read from the decrypted bytes.
    let asset = fetch_asset(&r.account, &file_url(&r.row("img-4"))).unwrap();
    assert_eq!(asset.letter.unwrap().text, "Z");
    let big_url = file_url(&r.row("img-2"));
    assert_eq!(
        refusal(fetch_asset(&r.account, &big_url)),
        Refusal::ImageTooLarge
    );
    // A picture whose bytes do not match its hash is not shown.
    let tampered_url = file_url(&r.row("img-3"));
    assert_eq!(
        refusal(fetch_asset(&r.account, &tampered_url)),
        Refusal::FileHashMismatch
    );
    assert!(
        files(&r.downloads()).is_empty(),
        "{:?}",
        files(&r.downloads())
    );
    r.room.detach();
}

/// The files list: an encrypted upload whose metadata decrypts gets its
/// name, type and an address that downloads it decrypted; one under a key
/// this device lacks keeps the mark with no name and no address; a plain
/// one is as before. Seen red with the list built from the server's fields
/// (the hashed name, no address).
#[test]
fn the_files_list_decrypts_what_it_can() {
    use support::details::{GROUP_FILES_PATH, page};

    let (mock, _rooms) = mock();
    let plain = content("hedgewick-listed", 30_000);
    let s = seal(&plain);
    let meta = |name: &str, mime: &str, s: &Sealed| {
        json!({"name": name, "type": mime, "typeGroup": "application",
               "encryption": s.keys["encryption"], "hashes": s.keys["hashes"]})
    };
    let item = |id: &str, path: &str, content: Option<Value>| {
        let mut v = json!({
            "_id": id, "name": "e39538e7f27a7bf5", "size": 30_000,
            "type": "application/octet-stream", "typeGroup": "application",
            "path": path, "uploadedAt": iso(T0),
            "user": {"_id": BOB, "username": "bob"},
        });
        if let Some(c) = content {
            v["content"] = c;
        }
        v
    };
    let readable = room_key()
        .encrypt_json(&meta("plan.pdf", "application/pdf", &s))
        .unwrap()
        .to_json();
    let unreadable = RoomKey::generate()
        .encrypt_json(&meta("hidden.pdf", "application/pdf", &s))
        .unwrap()
        .to_json();
    mock.route(
        "GET",
        GROUP_FILES_PATH,
        page(
            "files",
            vec![
                item("f-a", "/file-upload/f-a/x1", Some(readable)),
                item("f-b", "/file-upload/f-b/x2", Some(unreadable)),
                item("f-c", "/file-upload/f-c/plain.txt", None),
            ],
        ),
    );
    mock.route(
        "GET",
        "/file-upload/f-a/x1",
        Reply::bytes(200, "application/octet-stream", s.cipher.clone()),
    );
    let r = reader(&mock, "e2e-files-list", true);
    // The room's key is loaded (files are encrypted with it).
    r.obs
        .wait_timeline("the room key", |t| t.header.encryption.files_encrypted);
    let room = r.room.clone();
    let page = call("files", async move {
        room.files(FilesQuery {
            kind: FileKind::All,
            text: String::new(),
            offset: 0,
        })
        .await
    })
    .unwrap();
    let [a, b, c] = &page.rows[..] else {
        panic!("{:?}", page.rows)
    };
    assert!(
        a.encrypted && a.name == "plan.pdf" && a.url.contains(MARK),
        "{a:?}"
    );
    assert_eq!(a.mime.as_deref(), Some("application/pdf"));
    assert!(
        b.encrypted && b.name.is_empty() && b.url.is_empty(),
        "{b:?}"
    );
    assert!(b.mime.is_none());
    assert!(
        !c.encrypted && !c.url.is_empty() && !c.url.contains(MARK),
        "{c:?}"
    );
    let got = download(&r.account, &a.url, Some(&a.name)).unwrap();
    assert_eq!(std::fs::read(&got.path).unwrap(), plain);
    assert_eq!(got.content_type.as_deref(), Some("application/pdf"));
    r.room.detach();
}

// --- sending ----------------------------------------------------------------------

fn media_path() -> String {
    format!("/api/v1/rooms.media/{ENC}")
}

fn confirm_path() -> String {
    format!("/api/v1/rooms.mediaConfirm/{ENC}/f-up")
}

/// The upload routes: `rooms.media` answers the file `f-up` (or `media`
/// when given), `rooms.mediaConfirm` the message the server makes of it.
fn upload_routes(mock: &MockRc, media: Option<Reply>) {
    let media = media.unwrap_or_else(|| {
        Reply::json(
            200,
            json!({"file": {"_id": "f-up", "url": "/file-upload/f-up/x"}, "success": true}),
        )
    });
    mock.route("POST", &media_path(), media);
    mock.route_fn("POST", &confirm_path(), |req| {
        let b = req.json();
        let n = req.at.elapsed().as_nanos();
        let now = rocketchat::RcDate::now().timestamp_millis();
        Reply::json(
            200,
            json!({"message": {
                "_id": format!("m-up-{n}"), "rid": ENC, "t": "e2e", "msg": "",
                "content": b["content"], "ts": iso(now), "_updatedAt": iso(now),
                "u": {"_id": UID, "username": "alice", "name": "Alice"},
            }, "success": true}),
        )
    });
}

/// One part of a `multipart/form-data` body: its headers and its bytes.
struct Part {
    head: String,
    body: Vec<u8>,
}

fn parts(req: &Request) -> Vec<Part> {
    let ct = req.header("content-type").unwrap();
    let boundary = ct.split("boundary=").nth(1).unwrap().trim_matches('"');
    let sep = format!("--{boundary}");
    let raw = &req.raw;
    let mut at: Vec<usize> = raw
        .windows(sep.len())
        .enumerate()
        .filter(|(_, w)| *w == sep.as_bytes())
        .map(|(i, _)| i)
        .collect();
    at.dedup();
    at.windows(2)
        .map(|w| {
            let chunk = &raw[w[0] + sep.len() + 2..w[1] - 2];
            let split = chunk.windows(4).position(|x| x == b"\r\n\r\n").unwrap();
            Part {
                head: String::from_utf8_lossy(&chunk[..split]).into_owned(),
                body: chunk[split + 4..].to_vec(),
            }
        })
        .collect()
}

fn part<'a>(parts: &'a [Part], name: &str) -> &'a Part {
    parts
        .iter()
        .find(|p| p.head.contains(&format!("name=\"{name}\"")))
        .unwrap_or_else(|| panic!("no part {name}"))
}

/// Every request as text: method, path, query, headers and body (bytes
/// read lossily).
fn traffic(mock: &MockRc) -> String {
    let mut out = String::new();
    for r in mock.requests() {
        out.push_str(&format!(
            "{} {}?{} {:?} ",
            r.method, r.path, r.query, r.headers
        ));
        out.push_str(&String::from_utf8_lossy(&r.raw));
        out.push('\n');
    }
    for (_, f) in mock.ddp_frames() {
        out.push_str(&f.to_string());
        out.push('\n');
    }
    out
}

fn send_file(room: &Arc<Room>, path: &Path, name: &str, word: &str) -> Result<String, FfiError> {
    send_file_as(room, path, name, word, false)
}

/// [`send_file`]; `readable`: the person agreed that it goes out readable.
fn send_file_as(
    room: &Arc<Room>,
    path: &Path,
    name: &str,
    word: &str,
    readable: bool,
) -> Result<String, FfiError> {
    let f = FileToSend {
        path: path.to_string_lossy().into_owned(),
        name: name.to_owned(),
        mime: None,
        width: None,
        height: None,
    };
    let options = FileOptions {
        text: Some(format!("{word} text")),
        description: Some(format!("{word} caption")),
        readable,
    };
    let r = room.clone();
    call("send_file", async move { r.send_file(f, options).await })
}

/// The members of an encrypted room get a picture's sides as its sender's
/// host measured them (the web's `image_dimensions`), and nothing where they
/// cannot be a picture's or the file is none.
#[test]
fn an_encrypted_picture_carries_its_sides() {
    for (name, width, height, says) in [
        (
            "photo.jpg",
            Some(3000),
            Some(4000),
            json!({"width": 3000, "height": 4000}),
        ),
        ("photo.jpg", None, None, Value::Null),
        ("photo.jpg", Some(3000), None, Value::Null),
        ("photo.jpg", Some(3000), Some(0), Value::Null),
        ("photo.jpg", Some(3000), Some(u32::MAX), Value::Null),
        ("notes.txt", Some(3000), Some(4000), Value::Null),
    ] {
        let (mock, _rooms) = mock();
        upload_routes(&mock, None);
        let r = reader(&mock, "e2e-files-sides", true);
        r.obs
            .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
        let path = host_file(name, b"picture");
        let f = FileToSend {
            path: path.to_string_lossy().into_owned(),
            name: name.to_owned(),
            mime: None,
            width,
            height,
        };
        let room = r.room.clone();
        let id = call("send_file", async move {
            room.send_file(f, FileOptions::default()).await
        })
        .unwrap();
        let confirm = mock.wait_request(|q| q.is("POST", &confirm_path()));
        wait_gone(&r, &id);
        let body = confirm.json();
        let payload = room_key()
            .decrypt_json(&EncryptedContent::from_value(&body["content"]).unwrap())
            .unwrap();
        assert_eq!(
            payload["attachments"][0]["image_dimensions"], says,
            "{name} {width:?} {height:?}"
        );
        assert!(!traffic(&mock).contains("image_dimensions"));
    }
}

fn upload_op(room: &Arc<Room>, id: &str, retry: bool) -> Result<(), FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    if retry {
        call("retry_upload", async move { r.retry_upload(id).await })
    } else {
        call("cancel_upload", async move { r.cancel_upload(id).await })
    }
}

/// A file of the host in a directory of its own.
fn host_file(name: &str, bytes: &[u8]) -> PathBuf {
    let dir = PathBuf::from(support::dirs("e2e-up-files").cache_dir);
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

fn failed(rows: &[UploadRow]) -> Option<&UploadRow> {
    rows.iter()
        .find(|u| matches!(u.state, UploadState::Failed { .. }))
}

/// The file metadata of a `rooms.media` request, decrypted with the room key.
fn metadata(req: &Request) -> Value {
    let p = parts(req);
    let content: Value = serde_json::from_slice(&part(&p, "content").body).unwrap();
    room_key()
        .decrypt_json(&EncryptedContent::from_value(&content).unwrap())
        .unwrap()
}

/// The plaintext of the file a `rooms.media` request carries, decrypted with
/// the key in its encrypted metadata.
fn uploaded_plain(req: &Request) -> Vec<u8> {
    let meta = metadata(req);
    let enc: AttachmentEncryption = serde_json::from_value(meta["encryption"].clone()).unwrap();
    let mut bytes = part(&parts(req), "file").body.clone();
    FileKey::from_attachment(&enc).unwrap().apply(&mut bytes);
    let mut h = Sha256Hasher::new();
    h.update(&bytes);
    assert_eq!(meta["hashes"]["sha256"], h.finish_hex());
    bytes
}

/// The files of those of `media` that went out encrypted. Uploads that run side
/// by side arrive in any order.
fn encrypted_uploads(media: &[Request]) -> Vec<Vec<u8>> {
    let sealed = |m: &&Request| parts(m).iter().any(|p| p.head.contains("name=\"content\""));
    media.iter().filter(sealed).map(uploaded_plain).collect()
}

/// An encrypted upload (§7.8): the file goes out as ciphertext under a
/// random name, typed `application/octet-stream`, with its metadata (name,
/// type, key, hash, description) only encrypted; the confirm carries `t:
/// 'e2e'`, the encrypted message (the text inside) and `fileContent`, no
/// `description`, no `fileName`. Neither the name, the text, the
/// description nor a byte of the file is in any request (path, query,
/// headers, body), the log or the account's files; the temporary file is
/// gone, and the posted message shows decrypted. Seen red with the plain
/// upload kept for encrypted rooms (the name and the words in the request).
#[test]
fn an_encrypted_upload_sends_only_ciphertext() {
    let logs = logs();
    let (mock, _rooms) = mock();
    upload_routes(&mock, None);
    let r = reader(&mock, "e2e-files-up", true);
    let t = r
        .obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    assert_eq!(t.header.upload, UploadAvailability::Allowed);
    let plain = content("hedgewick-bytes", 200_000);
    let path = host_file("upload.txt", &plain);
    let id = send_file(&r.room, &path, "secret-name.txt", "hedgewick").unwrap();
    let confirm = mock.wait_request(|q| q.is("POST", &confirm_path()));
    wait_gone(&r, &id);
    let media = mock.wait_request(|q| q.is("POST", &media_path()));

    let p = parts(&media);
    let file = part(&p, "file");
    assert!(
        file.head.contains("application/octet-stream"),
        "{}",
        file.head
    );
    let filename = file
        .head
        .split("filename=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert!(
        filename.len() == 64 && filename.bytes().all(|b| b.is_ascii_hexdigit()),
        "{filename}"
    );
    assert_eq!(p.len(), 2, "fields besides the file and its metadata");
    let meta = metadata(&media);
    assert_eq!(meta["name"], "secret-name.txt");
    assert_eq!(meta["type"], "text/plain");
    assert_eq!(meta["altText"], "hedgewick caption");
    assert_eq!(uploaded_plain(&media), plain);

    let body = confirm.json();
    assert_eq!(body["t"], "e2e");
    assert_eq!(body["msg"], "");
    assert!(body["content"]["ciphertext"].is_string(), "{body}");
    // Sealed again for the confirm, as the web client does.
    let confirmed = EncryptedContent::from_value(&body["fileContent"]).unwrap();
    assert_eq!(room_key().decrypt_json(&confirmed).unwrap(), meta);
    for k in ["description", "fileName", "e2eMentions", "tmid"] {
        assert!(body.get(k).is_none(), "{k} in {body}");
    }
    let payload = room_key()
        .decrypt_json(&EncryptedContent::from_value(&body["content"]).unwrap())
        .unwrap();
    assert_eq!(payload["msg"], "hedgewick text");
    assert_eq!(payload["attachments"][0]["title"], "secret-name.txt");
    assert_eq!(
        payload["attachments"][0]["title_link"],
        "/file-upload/f-up/x"
    );

    let all = traffic(&mock);
    for word in ["hedgewick", "secret-name", "upload.txt"] {
        assert!(!all.contains(word), "{word} in the traffic");
    }
    assert!(!all.as_bytes().windows(64).any(|w| w == &plain[1000..1064]));
    assert!(
        files(&r.downloads()).is_empty(),
        "{:?}",
        files(&r.downloads())
    );
    assert!(!any_file_holds(
        Path::new(&r.dirs.cache_dir),
        &plain[1000..1064]
    ));
    r.obs.wait_timeline("the posted file decrypted", |t| {
        t.rows.iter().any(|row| {
            row.id.starts_with("m-up-")
                && row.encrypted == Some(EncryptedMark::Decrypted)
                && row.attachments.iter().any(|a| a.encrypted)
        })
    });
    let lines = flushed_log(&logs, "e2e-files-up-marker");
    for word in ["hedgewick", "secret-name"] {
        assert!(!lines.iter().any(|l| l.contains(word)), "{word} in the log");
    }
    r.room.detach();
}

/// The log, flushed up to a marker line.
fn flushed_log(logs: &Logs, marker: &str) -> Vec<String> {
    tracing::info!("{marker}");
    let deadline = std::time::Instant::now() + support::mock_rc::WAIT;
    loop {
        let lines = logs.flushed_since_start();
        if lines.iter().any(|l| l.contains(marker)) {
            return lines;
        }
        assert!(std::time::Instant::now() < deadline, "the marker line");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The temporary file of ciphertext is removed when the upload fails, when
/// it is cancelled while the server holds it, and after the retry that
/// posts it; the retry encrypts again (another key, other bytes). Seen red
/// with the temporary file left to the next start's sweep.
#[test]
fn the_temporary_file_goes_on_every_end() {
    let (mock, _rooms) = mock();
    upload_routes(
        &mock,
        Some(Reply::json(500, json!({"success": false, "error": "boom"}))),
    );
    let r = reader(&mock, "e2e-files-temp", true);
    r.obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    let root = r.downloads();
    let path = host_file("t.bin", &content("hedgewick-temp", 100_000));
    let id = send_file(&r.room, &path, "t.bin", "hedgewick").unwrap();
    r.obs
        .wait_uploads("failed", |u| failed(u).is_some_and(|f| f.id == id));
    assert!(files(&root).is_empty(), "{:?}", files(&root));

    upload_routes(&mock, None);
    assert_eq!(upload_op(&r.room, &id, true), Ok(()));
    r.obs
        .wait_uploads("posted", |u| u.iter().all(|u| u.id != id));
    let media = mock.requests_to("POST", &media_path());
    assert_eq!(media.len(), 2);
    assert_ne!(
        part(&parts(&media[0]), "file").body,
        part(&parts(&media[1]), "file").body,
        "the same key twice"
    );
    assert_eq!(
        uploaded_plain(&media[1]),
        content("hedgewick-temp", 100_000)
    );
    assert!(files(&root).is_empty(), "{:?}", files(&root));

    // Cancelled while the server holds the request.
    let gate = Gate::new();
    upload_routes(
        &mock,
        Some(
            Reply::json(
                200,
                json!({"file": {"_id": "f-up", "url": "/file-upload/f-up/x"}, "success": true}),
            )
            .held(&gate),
        ),
    );
    let id = send_file(&r.room, &path, "t.bin", "hedgewick").unwrap();
    wait_until("the third request", || {
        mock.requests_to("POST", &media_path()).len() == 3
    });
    assert_eq!(part_files(&root).len(), 1, "{:?}", files(&root));
    assert_eq!(upload_op(&r.room, &id, false), Ok(()));
    wait_until("the temporary file removed", || files(&root).is_empty());
    gate.open();
    r.room.detach();
}

/// A temporary file a crash left in the account's download directory is
/// removed by the next start's sweep. Seen red with the sweep keeping the
/// files of the account directory.
#[test]
fn the_start_sweeps_a_left_temporary_file() {
    let (mock, _rooms) = mock();
    upload_routes(&mock, None);
    let r = reader(&mock, "e2e-files-sweep", true);
    r.obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    let path = host_file("s.bin", b"hedgewick-sweep");
    let id = send_file(&r.room, &path, "s.bin", "hedgewick").unwrap();
    wait_gone(&r, &id);
    let root = r.downloads();
    let account_dir = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .find(|e| e.file_type().unwrap().is_dir())
        .unwrap()
        .path();
    let left = account_dir.join(".part-00000000deadbeef");
    std::fs::write(&left, b"ciphertext").unwrap();
    let dirs = r.dirs.clone();
    r.room.detach();
    let Reader {
        rk, account, rec, ..
    } = r;
    drop((rk, account, rec));
    let (_rk, _account) = restart(&dirs);
    wait_until("the sweep", || !left.exists());
}

/// Refusals send nothing: a server that keeps files unencrypted
/// (`E2E_Enable_Encrypt_Files` off) refuses files in the keyed room
/// (`upload: Encrypted`, `FilesMustBeEncrypted`); locked keys refuse with
/// `EncryptionRequired`; where the server also allows unencrypted messages
/// files go as they are (`files_encrypted` false, `Allowed`). Seen red with
/// the header's rule left to the text rule.
#[test]
fn refused_uploads_send_nothing() {
    let (srv, _rooms) = mock();
    srv.set_setting("E2E_Enable_Encrypt_Files", json!(false));
    upload_routes(&srv, None);
    let r = reader(&srv, "e2e-files-refused", true);
    // It says so also while the keys load.
    let t = r.obs.wait_timeline("files refused", |t| {
        t.header.upload == UploadAvailability::Encrypted
            && t.header.send == rustket_ffi::SendAvailability::Allowed
    });
    assert!(!t.header.encryption.files_encrypted);
    let path = host_file("r.bin", b"hedgewick-refused");
    assert_eq!(
        refusal(send_file(&r.room, &path, "r.bin", "hedgewick")),
        Refusal::FilesMustBeEncrypted
    );
    r.room.detach();

    let locked = reader(&srv, "e2e-files-locked", false);
    let t = locked.obs.wait_timeline("blocked", |t| {
        t.header.upload == UploadAvailability::Blocked
    });
    assert!(!t.header.encryption.files_encrypted);
    assert_eq!(
        send_file(&locked.room, &path, "r.bin", "hedgewick"),
        Err(FfiError::EncryptionRequired)
    );
    std::thread::sleep(WINDOW);
    assert!(srv.requests_to("POST", &media_path()).is_empty());
    assert!(!traffic(&srv).contains("hedgewick"));
    locked.room.detach();

    let (open_srv, _rooms) = mock();
    open_srv.set_setting("E2E_Enable_Encrypt_Files", json!(false));
    open_srv.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    let r = reader(&open_srv, "e2e-files-unencrypted", true);
    let t = r.obs.wait_timeline("files allowed", |t| {
        t.header.upload == UploadAvailability::Allowed
    });
    assert!(!t.header.encryption.files_encrypted);
    r.room.detach();
}

fn suspend(r: &Reader) {
    let rk = r.rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
    assert_eq!(r.account.state().phase, AccountPhase::Suspended);
}

/// No session runs since `connections` were counted, and the account is
/// still suspended.
fn still_suspended(mock: &MockRc, r: &Reader, connections: usize) {
    assert_eq!(r.account.state().phase, AccountPhase::Suspended);
    assert_eq!(mock.ddp_connections(), connections, "a session started");
}

/// The published count of the account's uploads, and the summary with it.
fn wait_active(r: &Reader, n: u32) {
    wait_until("the count of the uploads", || {
        r.account.state().uploads_active == n
    });
    assert_eq!(r.account.uploads_summary().active, n);
}

/// Whether every request to the upload routes is encrypted, and no word of
/// the files is in the traffic.
fn only_ciphertext(mock: &MockRc, words: &[&str]) {
    for m in mock.requests_to("POST", &media_path()) {
        uploaded_plain(&m);
    }
    for c in mock.requests_to("POST", &confirm_path()) {
        let body: Value = serde_json::from_str(&c.body).unwrap();
        assert_eq!(body["t"], "e2e");
    }
    let all = traffic(mock);
    for word in words {
        assert!(!all.contains(word), "{word} in the traffic");
    }
}

/// Three files sent into the encrypted room while `gate` holds the server's
/// answers: two run, the third waits. Their ids.
fn two_run_one_waits(mock: &MockRc, r: &Reader) -> [String; 3] {
    r.obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    let ids = ["one", "two", "three"].map(|n| {
        let word = format!("hedgewick-{n}");
        let name = format!("{n}-secret.bin");
        let path = host_file(&name, &content(&word, 5000));
        send_file(&r.room, &path, &name, &word).unwrap()
    });
    wait_until("two at the server", || {
        mock.requests_to("POST", &media_path()).len() == 2
    });
    let rows = r.room.uploads();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2].id, ids[2]);
    assert_eq!(rows[2].state, UploadState::Waiting);
    assert_eq!(r.account.state().uploads_active, 3);
    ids
}

/// The app suspended while the encrypted file is at the server: the manager
/// stops, the attempt goes on with the key it began with, and the message is
/// posted encrypted; no session starts for it, nothing plain leaves and no
/// temporary file stays. Seen red with the manager asked again after the
/// media step (the upload failed).
#[test]
fn a_suspension_lets_an_encrypted_upload_finish_encrypted() {
    let (mock, _rooms) = mock();
    let gate = Gate::new();
    upload_routes(&mock, Some(held_media(&gate)));
    let r = reader(&mock, "e2e-files-suspend", true);
    r.obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    let plain = content("hedgewick-suspend", 50_000);
    let path = host_file("u.bin", &plain);
    let id = send_file(&r.room, &path, "u-secret.bin", "hedgewick").unwrap();
    mock.wait_request(|q| q.is("POST", &media_path()));
    suspend(&r);
    let connections = mock.ddp_connections();
    assert_eq!(r.account.state().uploads_active, 1);
    gate.open();
    wait_gone(&r, &id);
    wait_active(&r, 0);
    assert_eq!(r.account.uploads_summary().failures, 0);
    let confirms = mock.requests_to("POST", &confirm_path());
    assert_eq!(confirms.len(), 1);
    let env = EncryptedContent::from_value(&confirms[0].json()["content"]).unwrap();
    assert_eq!(
        room_key().decrypt_json(&env).unwrap()["msg"],
        "hedgewick text"
    );
    let media = mock.requests_to("POST", &media_path());
    assert_eq!(media.len(), 1);
    assert_eq!(uploaded_plain(&media[0]), plain);
    only_ciphertext(&mock, &["hedgewick", "u-secret"]);
    assert!(
        files(&r.downloads()).is_empty(),
        "{:?}",
        files(&r.downloads())
    );
    still_suspended(&mock, &r, connections);
    r.room.detach();
}

/// A file that waited at the suspension starts while suspended, encrypted
/// with the key it took, also where the server allows unencrypted messages.
/// Seen red with the key asked for at the start alone (`EncryptionRequired`).
#[test]
fn a_waiting_encrypted_upload_starts_while_suspended() {
    for allow in [false, true] {
        let (mock, _rooms) = mock();
        mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(allow));
        let gate = Gate::new();
        upload_routes(&mock, Some(held_media(&gate)));
        let r = reader(&mock, "e2e-files-waits", true);
        two_run_one_waits(&mock, &r);
        suspend(&r);
        let connections = mock.ddp_connections();
        gate.open();
        wait_active(&r, 0);
        assert!(r.room.uploads().is_empty(), "{:?}", r.room.uploads());
        let media = mock.requests_to("POST", &media_path());
        assert_eq!(media.len(), 3);
        let sent = encrypted_uploads(&media);
        assert_eq!(sent.len(), 3);
        assert!(sent.contains(&content("hedgewick-three", 5000)));
        assert_eq!(mock.requests_to("POST", &confirm_path()).len(), 3);
        only_ciphertext(&mock, &["hedgewick", "-secret.bin"]);
        still_suspended(&mock, &r, connections);
        r.room.detach();
    }
}

/// The resume makes a new manager, which loads its keys: a sealed file whose
/// turn comes in that time goes out with the key it took and is not refused.
/// Seen red with `kept_key_serves` only without a manager.
#[test]
fn a_sealed_upload_waiting_at_the_resume_is_not_refused() {
    let (mock, _rooms) = mock();
    let gate = Gate::new();
    upload_routes(&mock, Some(held_media(&gate)));
    let r = reader(&mock, "e2e-files-resume", true);
    two_run_one_waits(&mock, &r);
    suspend(&r);
    let keys = Gate::new();
    let asked = mock.requests_to("GET", "/api/v1/e2e.fetchMyKeys").len();
    mock.route(
        "GET",
        "/api/v1/e2e.fetchMyKeys",
        Reply::json(
            200,
            json!({"public_key": field("public_key"), "private_key": field("node_backup"),
                   "success": true}),
        )
        .held(&keys),
    );
    r.rk.resume();
    wait_until("the keys asked for", || {
        mock.requests_to("GET", "/api/v1/e2e.fetchMyKeys").len() > asked
    });
    gate.open();
    wait_active(&r, 0);
    assert!(r.room.uploads().is_empty(), "{:?}", r.room.uploads());
    assert_eq!(mock.requests_to("POST", &confirm_path()).len(), 3);
    only_ciphertext(&mock, &["hedgewick", "-secret.bin"]);
    keys.open();
    wait_encryption(&r.rec, Encryption::Ready);
    r.room.detach();
}

/// A retry while suspended is refused (no manager could give the room's
/// current key, and the failed row keeps none) and sends nothing; after the
/// resume it encrypts the file again and posts it.
#[test]
fn a_retry_while_suspended_is_refused() {
    let (mock, _rooms) = mock();
    upload_routes(
        &mock,
        Some(Reply::json(500, json!({"success": false, "error": "boom"}))),
    );
    let r = reader(&mock, "e2e-files-retry-away", true);
    r.obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    let plain = content("hedgewick-again", 50_000);
    let path = host_file("u.bin", &plain);
    let id = send_file(&r.room, &path, "u-secret.bin", "hedgewick").unwrap();
    r.obs
        .wait_uploads("failed", |u| failed(u).is_some_and(|f| f.id == id));
    suspend(&r);
    upload_routes(&mock, None);
    assert_eq!(
        upload_op(&r.room, &id, true),
        Err(FfiError::EncryptionRequired)
    );
    assert_eq!(r.account.state().uploads_active, 0);
    assert_eq!(r.account.uploads_summary().failures, 1);
    assert_eq!(mock.requests_to("POST", &media_path()).len(), 1);
    r.rk.resume();
    wait_encryption(&r.rec, Encryption::Ready);
    wait_until("the retry taken", || upload_op(&r.room, &id, true).is_ok());
    wait_gone(&r, &id);
    let media = mock.requests_to("POST", &media_path());
    assert_eq!(media.len(), 2);
    assert_eq!(uploaded_plain(&media[1]), plain);
    assert_eq!(mock.requests_to("POST", &confirm_path()).len(), 1);
    only_ciphertext(&mock, &["hedgewick", "u-secret"]);
    r.room.detach();
}

/// The server came to keep files unencrypted while a sealed file waited,
/// then the app was suspended: the key the file holds does not outweigh the
/// setting. It fails and nothing of it leaves the device, whether or not
/// unencrypted messages are allowed. Seen red with `kept_key_serves` blind
/// to the setting.
#[test]
fn file_encryption_switched_off_fails_a_sealed_waiting_file_while_suspended() {
    for allow in [false, true] {
        let (mock, _rooms) = mock();
        mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(allow));
        let gate = Gate::new();
        upload_routes(&mock, Some(held_media(&gate)));
        let r = reader(&mock, "e2e-files-off-away", true);
        let [_, _, third] = two_run_one_waits(&mock, &r);
        live_setting(&mock, "E2E_Enable_Encrypt_Files", false);
        r.obs
            .wait_timeline("files plain", |t| !t.header.encryption.files_encrypted);
        suspend(&r);
        gate.open();
        wait_active(&r, 0);
        let rows = r.room.uploads();
        assert_eq!(rows.len(), 1);
        assert!(failed(&rows).is_some_and(|f| f.id == third), "{rows:?}");
        assert_eq!(mock.requests_to("POST", &media_path()).len(), 2);
        only_ciphertext(&mock, &["hedgewick", "-secret.bin"]);
        r.room.detach();
    }
}

/// `n` files ended with `kind`.
#[track_caller]
fn stopped_before_the_confirm(rows: &[UploadRow], n: usize, kind: &ErrorKind) {
    assert_eq!(rows.len(), n, "{rows:?}");
    for row in rows {
        let UploadState::Failed { error } = &row.state else {
            panic!("{row:?}");
        };
        assert_eq!(&error.kind, kind);
    }
}

/// `n` files were confirmed, all of them encrypted.
#[track_caller]
fn only_encrypted_confirms(mock: &MockRc, n: usize) {
    let confirms = mock.requests_to("POST", &confirm_path());
    assert_eq!(confirms.len(), n);
    for c in &confirms {
        let body: Value = serde_json::from_str(&c.body).unwrap();
        assert_eq!(body["t"], "e2e");
    }
}

/// A file accepted plain waits; the room asks for encryption, then the app
/// is suspended. It is never sent as it is: the suspension gave it the
/// room's key, and it goes out encrypted. Seen red without `suspending`
/// (the file failed) and with the start's decision left out (sent plain).
/// The two that were on their way as they are get no confirm.
#[test]
fn a_plain_upload_never_goes_into_a_room_that_blocks_it_while_suspended() {
    let (mock, _rooms) = mock();
    mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    mock.set_setting("E2E_Enable_Encrypt_Files", json!(false));
    let gate = Gate::new();
    upload_routes(&mock, Some(held_media(&gate)));
    let r = reader(&mock, "e2e-files-stricter-away", true);
    r.obs.wait_timeline("files plain", |t| {
        t.header.encryption.sending == SendEncryption::Encrypted
            && !t.header.encryption.files_encrypted
            && t.header.upload == UploadAvailability::Allowed
    });
    for n in ["one", "two"] {
        let path = host_file(n, &content("plainword", 5000));
        send_file_as(&r.room, &path, n, "plainword", true).unwrap();
    }
    let path = host_file("w3.bin", &content("hedgewick-late", 5000));
    send_file_as(&r.room, &path, "w3-secret.bin", "hedgewick-late", true).unwrap();
    wait_until("two on their way as they are", || {
        mock.requests_to("POST", &media_path()).len() == 2
    });
    live_setting(&mock, "E2E_Enable_Encrypt_Files", true);
    r.obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    suspend(&r);
    gate.open();
    wait_active(&r, 0);
    stopped_before_the_confirm(&r.room.uploads(), 2, &ErrorKind::EncryptionRequired);
    only_encrypted_confirms(&mock, 1);
    let media = mock.requests_to("POST", &media_path());
    assert_eq!(media.len(), 3);
    assert_eq!(encrypted_uploads(&media), [content("hedgewick-late", 5000)]);
    let all = traffic(&mock);
    assert!(all.contains("plainword"));
    for word in ["hedgewick", "w3-secret"] {
        assert!(!all.contains(word), "{word} in the traffic");
    }
    r.room.detach();
}

/// Signed out while suspended, with uploads running and one waiting under
/// its key: all stop, nothing is posted, the summary is empty and no
/// temporary file stays. Two steps hold it, each alone enough: the uploads
/// are cleared with the workspace, and a room that is gone ends its own.
#[test]
fn a_sign_out_while_suspended_keeps_no_key() {
    let (mock, _rooms) = mock();
    let gate = Gate::new();
    upload_routes(&mock, Some(held_media(&gate)));
    let r = reader(&mock, "e2e-files-out-away", true);
    two_run_one_waits(&mock, &r);
    suspend(&r);
    let a = r.account.clone();
    assert_eq!(call("logout", async move { a.logout(false).await }), Ok(()));
    assert_eq!(r.account.state().uploads_active, 0);
    assert_eq!(r.account.uploads_summary(), UploadsSummary::default());
    assert!(r.room.uploads().is_empty());
    gate.open();
    std::thread::sleep(WINDOW);
    assert_eq!(mock.requests_to("POST", &media_path()).len(), 2);
    assert!(mock.requests_to("POST", &confirm_path()).is_empty());
    wait_until("the temporary files removed", || {
        part_files(&r.downloads()).is_empty()
    });
    r.room.detach();
}

/// A public setting changed live, as the server announces it (and as later
/// reads find it).
fn live_setting(mock: &MockRc, id: &str, value: bool) {
    mock.set_setting(id, json!(value));
    mock.stream(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": id, "value": value}]),
    );
}

/// `rooms.media` answering the file `f-up`, held by `gate`.
fn held_media(gate: &Gate) -> Reply {
    Reply::json(
        200,
        json!({"file": {"_id": "f-up", "url": "/file-upload/f-up/x"}, "success": true}),
    )
    .held(gate)
}

/// Whether `rows` show upload `id` failed with `kind`.
fn failed_with(rows: &[UploadRow], id: &str, kind: &ErrorKind) -> bool {
    rows.iter().any(|u| {
        u.id == id && matches!(&u.state, UploadState::Failed { error } if &error.kind == kind)
    })
}

/// A file accepted while files go encrypted waits behind two running
/// uploads; the server then keeps files unencrypted while it allows
/// unencrypted messages. When its turn comes it fails `EncryptionRequired`
/// and nothing of it (bytes, name, text, description) leaves the device; a
/// retry is refused the same way; the two running ones post encrypted. Seen
/// red with the entry registered unsealed (the third file went out as it is,
/// its name and words in the request).
#[test]
fn a_file_accepted_encrypted_never_goes_out_plain() {
    let (mock, _rooms) = mock();
    mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    let gate = Gate::new();
    upload_routes(&mock, Some(held_media(&gate)));
    let r = reader(&mock, "e2e-files-queued", true);
    r.obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    let p1 = host_file("q1.bin", &content("hedgewick-one", 5000));
    let p2 = host_file("q2.bin", &content("hedgewick-two", 5000));
    let p3 = host_file("q3-secret.bin", &content("hedgewick-three", 5000));
    send_file(&r.room, &p1, "q1.bin", "hedgewick-one").unwrap();
    send_file(&r.room, &p2, "q2.bin", "hedgewick-two").unwrap();
    let id3 = send_file(&r.room, &p3, "q3-secret.bin", "hedgewick-three").unwrap();
    r.obs.wait_uploads("the third waits", |u| {
        u.iter()
            .any(|x| x.id == id3 && matches!(x.state, UploadState::Waiting))
    });
    live_setting(&mock, "E2E_Enable_Encrypt_Files", false);
    r.obs.wait_timeline("files plain", |t| {
        !t.header.encryption.files_encrypted && t.header.upload == UploadAvailability::Allowed
    });
    gate.open();
    r.obs
        .wait_uploads("the others posted, the third failed", |u| {
            u.len() == 1 && failed_with(u, &id3, &ErrorKind::EncryptionRequired)
        });
    assert_eq!(
        upload_op(&r.room, &id3, true),
        Err(FfiError::EncryptionRequired)
    );
    let media = mock.requests_to("POST", &media_path());
    assert_eq!(media.len(), 2);
    for m in &media {
        assert_eq!(parts(m).len(), 2, "a plain upload");
        uploaded_plain(m);
    }
    let all = traffic(&mock);
    for word in ["hedgewick", "q3-secret", "q1.bin", "q2.bin"] {
        assert!(!all.contains(word), "{word} in the traffic");
    }
    r.room.detach();
}

/// The stricter decision wins the other way too: a file accepted while
/// files go plain (the server keeps them unencrypted and allows unencrypted
/// messages) waits; files go encrypted again before its start, and it goes
/// out encrypted. The two that started plain are not confirmed: they fail, and
/// a retry sends them encrypted.
#[test]
fn a_file_accepted_plain_goes_encrypted_when_the_room_asks_at_its_start() {
    let (mock, _rooms) = mock();
    mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    mock.set_setting("E2E_Enable_Encrypt_Files", json!(false));
    let gate = Gate::new();
    upload_routes(&mock, Some(held_media(&gate)));
    let r = reader(&mock, "e2e-files-stricter", true);
    r.obs.wait_timeline("files plain", |t| {
        t.header.encryption.sending == SendEncryption::Encrypted
            && !t.header.encryption.files_encrypted
            && t.header.upload == UploadAvailability::Allowed
    });
    let p1 = host_file("w1.bin", &content("plainword-one", 5000));
    let p2 = host_file("w2.bin", &content("plainword-two", 5000));
    let p3 = host_file("w3.bin", &content("hedgewick-late", 5000));
    send_file_as(&r.room, &p1, "w1.bin", "plainword-one", true).unwrap();
    send_file_as(&r.room, &p2, "w2.bin", "plainword-two", true).unwrap();
    // The yes to a readable file does not keep it readable.
    let id3 = send_file_as(&r.room, &p3, "w3-secret.bin", "hedgewick-late", true).unwrap();
    r.obs.wait_uploads("the third waits", |u| {
        u.iter()
            .any(|x| x.id == id3 && matches!(x.state, UploadState::Waiting))
    });
    wait_until("two on their way as they are", || {
        mock.requests_to("POST", &media_path()).len() == 2
    });
    live_setting(&mock, "E2E_Enable_Encrypt_Files", true);
    r.obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    gate.open();
    r.obs.wait_uploads("the third posted, two stopped", |u| {
        u.len() == 2
            && u.iter()
                .all(|x| matches!(x.state, UploadState::Failed { .. }))
    });
    let stopped = r.room.uploads();
    let changed = ErrorKind::Refused {
        refusal: Refusal::EncryptionChanged,
    };
    stopped_before_the_confirm(&stopped, 2, &changed);
    only_encrypted_confirms(&mock, 1);
    let media = mock.requests_to("POST", &media_path());
    assert_eq!(media.len(), 3);
    assert_eq!(encrypted_uploads(&media), [content("hedgewick-late", 5000)]);
    let all = traffic(&mock);
    assert!(all.contains("plainword-one") && all.contains("w2.bin"));
    for row in &stopped {
        upload_op(&r.room, &row.id, true).unwrap();
    }
    r.obs.wait_uploads("all posted", <[UploadRow]>::is_empty);
    only_encrypted_confirms(&mock, 3);
    let all = traffic(&mock);
    for word in ["hedgewick", "w3-secret"] {
        assert!(!all.contains(word), "{word} in the traffic");
    }
    r.room.detach();
}

/// The room's encryption goes off while files wait for their turn: the one
/// accepted encrypted fails and stays so, also after the yes; one accepted
/// readable, before the room was encrypted, stops with the question and goes
/// out by itself after the yes. Seen red without the `sealed` check in
/// `uploads::agreed` and `pump` (the sealed file went out readable), and
/// without `agreed` (the other one never went).
#[test]
fn files_wait_with_the_question() {
    use rustket_ffi::{Refusal, SendAvailability, UnencryptedReason::RoomOff};
    let (mock, _rooms) = mock();
    let gate = Gate::new();
    upload_routes(&mock, Some(held_media(&gate)));
    let r = reader(&mock, "e2e-files-asked", true);
    r.obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    let room_says = |encrypted: bool, later: i64| {
        let mut e = support::rooms::room_event(
            ENC,
            json!({"encrypted": encrypted, "e2eKeyId": field("room_kid")}),
        );
        let at = e["_updatedAt"]["$date"].as_i64().unwrap() + later;
        e["_updatedAt"] = json!({ "$date": at });
        mock.stream(
            "stream-notify-user",
            &format!("{}/rooms-changed", support::mock_rc::UID),
            json!(["updated", e]),
        );
    };
    let agree = || {
        let room = r.room.clone();
        support::rooms::call("write_unencrypted", async move {
            room.write_unencrypted(RoomOff).await
        })
    };
    let asked = |t: &rustket_ffi::TimelineSnapshot| {
        matches!(
            t.header.send,
            SendAvailability::AskUnencrypted { why: RoomOff, .. }
        )
    };
    let file = |name: &str, word: &str| {
        let p = host_file(name, &content(word, 5000));
        send_file(&r.room, &p, name, word).unwrap()
    };
    file("a1.bin", "hedgewick-one");
    file("a2.bin", "hedgewick-two");
    let sealed = file("a3-secret.bin", "hedgewick-three");
    room_says(false, 1);
    r.obs.wait_timeline("asked", asked);
    assert_eq!(agree(), Ok(()));
    // Accepted readable, behind the sealed one.
    let open = file("a4.bin", "plainword-four");
    room_says(true, 2);
    r.obs
        .wait_timeline("encrypts again", |t| t.header.encryption.files_encrypted);
    room_says(false, 3);
    r.obs.wait_timeline("asked again", asked);
    gate.open();
    r.obs.wait_uploads("both stopped", |u| {
        [&sealed, &open]
            .iter()
            .all(|id| failed_with(u, id, &ErrorKind::EncryptionRequired))
    });
    assert!(!traffic(&mock).contains("plainword-four"));
    assert_eq!(
        upload_op(&r.room, &open, true),
        Err(FfiError::EncryptionRequired)
    );
    assert_eq!(agree(), Ok(()));
    r.obs.wait_uploads("the readable one posted", |u| {
        u.iter().all(|row| row.id != open)
            && failed_with(u, &sealed, &ErrorKind::EncryptionRequired)
    });
    assert_eq!(
        upload_op(&r.room, &sealed, true),
        Err(FfiError::EncryptionRequired)
    );
    let all = traffic(&mock);
    assert!(all.contains("plainword-four"));
    for word in ["hedgewick", "a3-secret"] {
        assert!(!all.contains(word), "{word} in the traffic");
    }
    assert_eq!(
        {
            let room = r.room.clone();
            support::rooms::call("write_unencrypted", async move {
                room.write_unencrypted(rustket_ffi::UnencryptedReason::NoKey)
                    .await
            })
        },
        Err(FfiError::Refused {
            refusal: Refusal::EncryptionChanged
        })
    );
    r.room.detach();
}

/// An upload that failed encrypted, retried after the server came to keep
/// files unencrypted: with unencrypted messages allowed the retry is
/// refused `EncryptionRequired`, without them `FilesMustBeEncrypted`. The
/// row then carries that refusal (not the old failure), no second
/// `UploadFailed` is raised, nothing plain goes out; files encrypted again,
/// a retry is accepted and posts the file encrypted. Seen red with the
/// entry's seal ignored (the retry sent the file as it is), with the retry
/// answering `Ok` before the row failed again, and with the refused retry
/// leaving the row's old failure (`Server`).
#[test]
fn a_sealed_retry_is_refused_and_sends_nothing() {
    for allow_unencrypted in [true, false] {
        let (mock, _rooms) = mock();
        mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(allow_unencrypted));
        upload_routes(&mock, Some(Reply::json(500, json!({"success": false}))));
        let name = if allow_unencrypted {
            "e2e-files-sealed"
        } else {
            "e2e-files-sealed-strict"
        };
        let r = reader(&mock, name, true);
        r.obs
            .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
        let path = host_file("pa.bin", &content("hedgewick-sealed", 5000));
        let id = send_file(&r.room, &path, "pa-secret.bin", "hedgewick").unwrap();
        r.obs
            .wait_uploads("failed", |u| failed_with(u, &id, &ErrorKind::Server));
        live_setting(&mock, "E2E_Enable_Encrypt_Files", false);
        let refusal = if allow_unencrypted {
            r.obs.wait_timeline("files plain", |t| {
                !t.header.encryption.files_encrypted
                    && t.header.upload == UploadAvailability::Allowed
            });
            FfiError::EncryptionRequired
        } else {
            r.obs.wait_timeline("files refused", |t| {
                t.header.upload == UploadAvailability::Encrypted
            });
            FfiError::Refused {
                refusal: Refusal::FilesMustBeEncrypted,
            }
        };
        let kind = ErrorInfo::from(&refusal).kind;
        let notices = |rec: &Recorder| {
            rec.seen
                .lock()
                .unwrap()
                .notices
                .iter()
                .filter(|n| matches!(n, AccountNotice::UploadFailed { .. }))
                .count()
        };
        let raised = notices(&r.rec);
        upload_routes(&mock, None);
        assert_eq!(upload_op(&r.room, &id, true), Err(refusal));
        // Answered after the state that shows it was published.
        let rows = r.room.uploads();
        assert!(failed_with(&rows, &id, &kind), "{rows:?}");
        assert_eq!(rows.len(), 1);
        std::thread::sleep(WINDOW);
        assert_eq!(mock.requests_to("POST", &media_path()).len(), 1);
        assert_eq!(notices(&r.rec), raised);
        let all = traffic(&mock);
        for word in ["hedgewick", "pa-secret"] {
            assert!(!all.contains(word), "{word} in the traffic");
        }

        live_setting(&mock, "E2E_Enable_Encrypt_Files", true);
        r.obs.wait_timeline("files encrypted again", |t| {
            t.header.encryption.files_encrypted
        });
        assert_eq!(upload_op(&r.room, &id, true), Ok(()));
        r.obs.wait_uploads("posted", <[UploadRow]>::is_empty);
        let media = mock.requests_to("POST", &media_path());
        assert_eq!(media.len(), 2);
        assert_eq!(uploaded_plain(&media[1]), content("hedgewick-sealed", 5000));
        let all = traffic(&mock);
        for word in ["hedgewick", "pa-secret"] {
            assert!(!all.contains(word), "{word} in the traffic");
        }
        r.room.detach();
    }
}

/// A marked address reaches the host only where the decrypt pass put it: an
/// `Image` or `File` at the top of a message shown decrypted. Not as a
/// plain message's quote avatar (anyone may post one naming another
/// message's picture), not nested in a decrypted message's quote, not from
/// an unencrypted attachment of a decrypted payload (its marker removed:
/// the address as it is), and an encrypted attachment whose key does not
/// read keeps no address at all (its ciphertext is never offered as a plain
/// file). Seen red with `own_asset` keeping marked addresses (the quote's
/// avatar), with the nested attachments given marked addresses, with the
/// markers of an unencrypted payload attachment kept, and with an address
/// the registry did not mark kept.
#[test]
fn marked_addresses_only_where_the_pass_put_them() {
    let (mock, rooms) = mock();
    let small = content("hedgewick-png", 20_000);
    let s_small = seal(&small);
    let picture = upload_message(
        "img-1",
        T0 + 1_000,
        &room_key(),
        &payload(
            "/file-upload/i1/aa",
            "p.png",
            "image/png",
            small.len(),
            &s_small,
        ),
    );
    history(&rooms, vec![picture]);
    mock.route(
        "GET",
        "/file-upload/i1/aa",
        Reply::bytes(200, "application/octet-stream", s_small.cipher.clone()),
    );
    let r = reader(&mock, "e2e-files-marked", true);
    let url = file_url(&r.row("img-1"));
    assert!(url.contains(MARK));

    // A plain message quoting with the picture's marked address as avatar.
    let mut forged = message(ENC, "plain-icon", T0 + 3_000, (BOB, "bob"), "look");
    forged["attachments"] = json!([
        {"text": "a quote", "author_name": "carol", "author_icon": url,
         "message_link": "https://elsewhere.example/group/x?msg=y"},
    ]);
    support::rooms::push_message(&mock, forged);
    let t = r.obs.wait_timeline("the plain row", |t| {
        support::rooms::row(t, "plain-icon").is_some()
    });
    let plain = support::rooms::row(&t, "plain-icon").unwrap();
    let [quote] = &plain.attachments[..] else {
        panic!("{:?}", plain.attachments)
    };
    let AttachmentContent::Quote { avatar_url, .. } = &quote.content else {
        panic!("{quote:?}")
    };
    assert!(avatar_url.is_none(), "{avatar_url:?}");
    assert!(!format!("{plain:?}").contains(MARK));

    // A decrypted message whose payload names the marked address itself.
    let payload = json!({"msg": "see", "attachments": [
        {"type": "file", "title": "unsealed.bin", "title_link": url},
        {"text": "quoted", "author_name": "carol", "author_icon": url,
         "message_link": "https://elsewhere.example/group/x?msg=z",
         "attachments": [
            {"type": "file", "title": "nested.bin", "title_link": url},
            {"type": "file", "title": "nested.png", "title_link": url, "image_url": url},
         ]},
        {"type": "file", "title": "badkey.bin", "title_link": "/file-upload/b1/bb",
         "encryption": "not a key", "hashes": s_small.keys["hashes"]},
    ]});
    support::rooms::push_message(
        &mock,
        upload_message("enc-2", T0 + 4_000, &room_key(), &payload),
    );
    let row = r.row("enc-2");
    let shown = format!("{row:?}");
    assert!(!shown.contains(MARK), "{:?}", row.attachments);
    assert!(
        !shown.contains("/file-upload/b1/bb"),
        "{:?}",
        row.attachments
    );
    assert!(row.attachments.iter().all(|a| !a.encrypted));
    // The unencrypted attachment keeps its address without the marker.
    assert!(
        row.attachments.iter().any(|a| matches!(&a.content,
            AttachmentContent::File { url: u, .. } if u.ends_with("/file-upload/i1/aa"))),
        "{:?}",
        row.attachments
    );
    r.room.detach();
}

/// A sign-out forgets the account's file keys: signed in again with the keys
/// locked (the message not decrypted), the address of before is `Refused {
/// FileKeyMissing }` without a request. Seen red with the registry kept
/// over the sign-out (the old address downloaded the file).
#[test]
fn a_sign_out_forgets_the_file_keys() {
    let (mock, rooms) = mock();
    let link = captured_link();
    let s = seal(b"hedgewick-forget");
    history(
        &rooms,
        vec![upload_message(
            "file-1",
            T0 + 1_000,
            &room_key(),
            &payload(&link, "f.bin", "application/octet-stream", 16, &s),
        )],
    );
    mock.route(
        "GET",
        &link,
        Reply::bytes(200, "application/octet-stream", s.cipher.clone()),
    );
    let r = reader(&mock, "e2e-files-forget", true);
    let url = file_url(&r.row("file-1"));
    r.room.detach();
    let a = r.account.clone();
    assert_eq!(call("logout", async move { a.logout(false).await }), Ok(()));
    sign_in(&r.account, &r.rec);
    wait_encryption(&r.rec, Encryption::PassphraseNeeded { last_wrong: false });
    assert_eq!(
        refusal(download(&r.account, &url, Some("f.bin"))),
        Refusal::FileKeyMissing
    );
    assert_eq!(
        refusal(fetch_asset(&r.account, &url)),
        Refusal::FileKeyMissing
    );
    assert_eq!(gets(&mock, &link), 0, "a request");
}

/// What a file sent now does, as the host reads it from the header (the
/// rule `docs/mobile.md` gives the screens, Encrypted files): refused where
/// `upload` is not `Allowed`; encrypted where `files_encrypted`; otherwise
/// as it is, which in an encrypted room the host shows as a warning before
/// a file is picked and a button that says so (`FileOptions.readable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FilesGo {
    Encrypted,
    Plain,
    Refused,
}

fn files_go(h: &RoomHeader) -> FilesGo {
    if h.upload != UploadAvailability::Allowed {
        FilesGo::Refused
    } else if h.encryption.files_encrypted {
        FilesGo::Encrypted
    } else {
        FilesGo::Plain
    }
}

/// Waits until upload `id`, just accepted, is no longer among the room's
/// uploads (posted and confirmed), by the published state: the observer's
/// last list may still be the one from before the file was accepted, and
/// that list does not hold the id either.
fn wait_gone(r: &Reader, id: &str) {
    wait_until("the upload posted", || {
        r.room.uploads().iter().all(|u| u.id != id)
    });
}

/// What `send_file` did with a file of `word`: refused with nothing sent,
/// sent encrypted, or sent as it is.
fn sent_how(mock: &MockRc, r: &Reader, word: &str, readable: bool) -> FilesGo {
    let before = mock.requests_to("POST", &media_path()).len();
    let path = host_file(&format!("{word}.bin"), &content(word, 3000));
    match send_file_as(&r.room, &path, &format!("{word}.bin"), word, readable) {
        Err(_) => {
            std::thread::sleep(WINDOW);
            assert_eq!(mock.requests_to("POST", &media_path()).len(), before);
            assert!(!traffic(mock).contains(word));
            FilesGo::Refused
        }
        Ok(id) => {
            wait_gone(r, &id);
            let media = mock.requests_to("POST", &media_path());
            assert_eq!(media.len(), before + 1);
            if traffic(mock).contains(word) {
                FilesGo::Plain
            } else {
                assert_eq!(uploaded_plain(&media[before]), content(word, 3000));
                FilesGo::Encrypted
            }
        }
    }
}

/// The room `ENC` is encrypted, or not, by a change `later` than the others.
fn room_says(mock: &MockRc, encrypted: bool, later: i64) {
    let mut e = support::rooms::room_event(
        ENC,
        json!({"encrypted": encrypted, "e2eKeyId": field("room_kid")}),
    );
    let at = e["_updatedAt"]["$date"].as_i64().unwrap() + later;
    e["_updatedAt"] = json!({ "$date": at });
    mock.stream(
        "stream-notify-user",
        &format!("{}/rooms-changed", support::mock_rc::UID),
        json!(["updated", e]),
    );
}

fn asks_room_off(t: &rustket_ffi::TimelineSnapshot) -> bool {
    matches!(
        t.header.send,
        rustket_ffi::SendAvailability::AskUnencrypted {
            why: rustket_ffi::UnencryptedReason::RoomOff,
            ..
        }
    )
}

fn agree_room_off(room: &Arc<Room>) -> Result<(), FfiError> {
    let room = room.clone();
    call("write_unencrypted", async move {
        room.write_unencrypted(rustket_ffi::UnencryptedReason::RoomOff)
            .await
    })
}

/// The server stops encrypting files and lets readable text in while a file is
/// about to be sent: it is refused, with its texts, until the person agreed
/// for this file, and that yes holds at its start and at a retry. Seen red
/// without the check in `room_checks`: the first file went out readable.
#[test]
fn a_file_that_goes_out_readable_needs_a_yes_of_its_own() {
    use rustket_ffi::{Refusal, SendEncryption};
    let changed = || FfiError::Refused {
        refusal: Refusal::EncryptionChanged,
    };
    let (mock, _rooms) = mock();
    upload_routes(&mock, None);
    let r = reader(&mock, "e2e-files-own-yes", true);
    r.obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    live_setting(&mock, "E2E_Enable_Encrypt_Files", false);
    live_setting(&mock, "E2E_Allow_Unencrypted_Messages", true);
    r.obs.wait_timeline("files go readable", |t| {
        t.header.upload == UploadAvailability::Allowed && !t.header.encryption.files_encrypted
    });
    assert_eq!(
        r.room.snapshot().header.encryption.sending,
        SendEncryption::Encrypted
    );
    let path = host_file("letter.bin", &content("plainword", 3000));
    assert_eq!(
        send_file(&r.room, &path, "letter.bin", "plainword"),
        Err(changed())
    );
    assert!(r.room.uploads().is_empty());
    assert!(!traffic(&mock).contains("plainword"));

    // Agreed to: the yes stays with the file, over a failure and a retry.
    mock.route(
        "POST",
        &media_path(),
        Reply::json(500, json!({"success": false, "error": "broken"})),
    );
    let id = send_file_as(&r.room, &path, "letter.bin", "plainword", true).unwrap();
    r.obs
        .wait_uploads("failed", |u| failed(u).is_some_and(|f| f.id == id));
    upload_routes(&mock, None);
    assert_eq!(upload_op(&r.room, &id, true), Ok(()));
    wait_gone(&r, &id);
    r.room.detach();
}

/// The same for a file accepted while the room was not encrypted, that waits
/// for its turn as the room begins to encrypt texts and not files: it fails at
/// its start, and a retry is refused. Seen red without the check at the start
/// (it went out), and without the one at the retry (it waited again).
#[test]
fn a_waiting_file_does_not_go_readable_into_an_encrypted_room() {
    use rustket_ffi::Refusal::EncryptionChanged;
    let (mock, _rooms) = mock_with(false);
    let gate = Gate::new();
    upload_routes(&mock, Some(held_media(&gate)));
    let r = reader(&mock, "e2e-files-turned", true);
    r.obs.wait_timeline("asked", asks_room_off);
    assert_eq!(agree_room_off(&r.room), Ok(()));
    let file = |name: &str, word: &str| {
        let p = host_file(name, &content(word, 3000));
        send_file(&r.room, &p, name, word).unwrap()
    };
    file("b1.bin", "first-one");
    file("b2.bin", "second-one");
    let waiting = file("b3.bin", "plainword");
    // One that has not left yet is stopped by what the room says in between,
    // and its place goes to the third too early.
    wait_until("two on their way as they are", || {
        mock.requests_to("POST", &media_path()).len() == 2
    });
    live_setting(&mock, "E2E_Enable_Encrypt_Files", false);
    live_setting(&mock, "E2E_Allow_Unencrypted_Messages", true);
    room_says(&mock, true, 1);
    r.obs.wait_timeline("files go readable", |t| {
        t.header.encryption.marked
            && t.header.upload == UploadAvailability::Allowed
            && !t.header.encryption.files_encrypted
    });
    gate.open();
    let refused = ErrorKind::Refused {
        refusal: EncryptionChanged,
    };
    r.obs
        .wait_uploads("refused", |u| failed_with(u, &waiting, &refused));
    assert_eq!(
        upload_op(&r.room, &waiting, true),
        Err(FfiError::Refused {
            refusal: EncryptionChanged
        })
    );
    assert!(r.room.uploads().iter().all(|u| !u.asks));
    assert!(!traffic(&mock).contains("plainword"));
    r.room.detach();
}

/// A file accepted before the room was encrypted, stopped by the question for a
/// missing key, goes out after the yes to it: the yes is the file's own, too.
/// Seen red without `readable` set in `uploads::agreed` (`EncryptionChanged`).
#[test]
fn the_yes_to_a_missing_key_is_the_waiting_files_yes() {
    use rustket_ffi::{SendAvailability, UnencryptedReason::NoKey};
    let (mock, _rooms) = mock();
    mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    let gate = Gate::new();
    upload_routes(&mock, Some(held_media(&gate)));
    let r = reader(&mock, "e2e-files-no-key", false);
    room_says(&mock, false, 1);
    r.obs.wait_timeline("asked", asks_room_off);
    assert_eq!(agree_room_off(&r.room), Ok(()));
    let file = |name: &str, word: &str| {
        let p = host_file(name, &content(word, 3000));
        send_file(&r.room, &p, name, word).unwrap()
    };
    file("d1.bin", "first-one");
    file("d2.bin", "second-one");
    let waiting = file("d3.bin", "plainword");
    room_says(&mock, true, 2);
    r.obs.wait_timeline("asked for the key", |t| {
        matches!(
            t.header.send,
            SendAvailability::AskUnencrypted { why: NoKey, .. }
        )
    });
    gate.open();
    r.obs.wait_uploads("stopped", |u| {
        u.iter().any(|row| row.id == waiting && row.asks)
    });
    assert!(!traffic(&mock).contains("plainword"));
    let room = r.room.clone();
    let agreed = call("write_unencrypted", async move {
        room.write_unencrypted(NoKey).await
    });
    assert_eq!(agreed, Ok(()));
    wait_gone(&r, &waiting);
    assert!(traffic(&mock).contains("plainword"));
    r.room.detach();
}

/// A file that failed for another reason while the question was open does not
/// say that it waits for the answer, and the yes does not start it; a retry
/// the question refuses makes it wait for the yes. Seen red with `asks`
/// looking at the question only, and without `asks` set by a refused retry.
#[test]
fn only_a_file_the_question_stopped_waits_for_the_yes() {
    let (mock, _rooms) = mock();
    let gate = Gate::new();
    let broken = Reply::json(500, json!({"success": false, "error": "broken"}));
    upload_routes(&mock, Some(broken.held(&gate)));
    let r = reader(&mock, "e2e-files-other-end", true);
    room_says(&mock, false, 1);
    r.obs.wait_timeline("asked", asks_room_off);
    assert_eq!(agree_room_off(&r.room), Ok(()));
    let path = host_file("c1.bin", &content("plainword", 3000));
    let id = send_file(&r.room, &path, "c1.bin", "plainword").unwrap();
    mock.wait_request(|q| q.is("POST", &media_path()));
    let ask_again = |n: i64| {
        room_says(&mock, true, n);
        r.obs
            .wait_timeline("encrypts again", |t| t.header.encryption.marked);
        room_says(&mock, false, n + 1);
        r.obs.wait_timeline("asked again", asks_room_off);
    };
    ask_again(2);
    gate.open();
    r.obs
        .wait_uploads("failed", |u| failed(u).is_some_and(|f| f.id == id));
    let row = || r.room.uploads().into_iter().find(|u| u.id == id).unwrap();
    assert!(!row().asks);
    upload_routes(&mock, None);
    assert_eq!(agree_room_off(&r.room), Ok(()));
    assert!(matches!(row().state, UploadState::Failed { .. }));

    ask_again(4);
    assert_eq!(
        upload_op(&r.room, &id, true),
        Err(FfiError::EncryptionRequired)
    );
    assert!(row().asks);

    // The question goes unanswered: the row waits for nothing, until it is
    // asked again. Seen red with `asks` as it was when the file failed.
    // The state itself is read: the observer's last list may be an older one.
    room_says(&mock, true, 6);
    wait_until("asks no more", || !row().asks);
    room_says(&mock, false, 7);
    wait_until("asks again", || row().asks);
    assert_eq!(agree_room_off(&r.room), Ok(()));
    wait_gone(&r, &id);
    r.room.detach();
}

/// The header tells the three cases of an encrypted room apart without
/// guessing, and each is what `send_file` does: over the cells of the upload
/// table (room encrypted; `E2E_Enable`, the key, `E2E_Enable_Encrypt_Files`,
/// `E2E_Allow_Unencrypted_Messages`), each header's `files_go` equals what a
/// file sent then does (refused with nothing sent, encrypted, plain).
#[test]
fn the_header_tells_how_files_go() {
    let (mock, _rooms) = mock();
    upload_routes(&mock, None);
    let r = reader(&mock, "e2e-files-table", true);
    let locked = reader(&mock, "e2e-files-table-locked", false);
    // (who, setting changed, expected header: sending, upload, files_encrypted, outcome)
    type Cell = (
        &'static str,
        bool,
        Option<(&'static str, bool)>,
        SendEncryption,
        UploadAvailability,
        bool,
        FilesGo,
    );
    use SendEncryption as S;
    use UploadAvailability as U;
    let cells: [Cell; 8] = [
        (
            "cella",
            true,
            None,
            S::Encrypted,
            U::Allowed,
            true,
            FilesGo::Encrypted,
        ),
        (
            "cellf",
            true,
            Some(("E2E_Enable_Encrypt_Files", false)),
            S::Encrypted,
            U::Encrypted,
            false,
            FilesGo::Refused,
        ),
        (
            "cellb",
            true,
            Some(("E2E_Allow_Unencrypted_Messages", true)),
            S::Encrypted,
            U::Allowed,
            false,
            FilesGo::Plain,
        ),
        (
            "cellc",
            false,
            None,
            S::NotEncrypted,
            U::Allowed,
            false,
            FilesGo::Plain,
        ),
        (
            "celll",
            false,
            Some(("E2E_Allow_Unencrypted_Messages", false)),
            S::Off,
            U::Blocked,
            false,
            FilesGo::Refused,
        ),
        (
            "celle",
            true,
            Some(("E2E_Enable", false)),
            S::Agreed,
            U::Encrypted,
            false,
            FilesGo::Refused,
        ),
        (
            "cellu",
            true,
            Some(("E2E_Allow_Unencrypted_Messages", true)),
            S::Agreed,
            U::Allowed,
            false,
            FilesGo::Plain,
        ),
        (
            "cellg",
            true,
            Some(("E2E_Enable_Encrypt_Files", true)),
            S::Agreed,
            U::Allowed,
            false,
            FilesGo::Plain,
        ),
    ];
    for (word, ready, change, sending, upload, files_encrypted, outcome) in cells {
        if let Some((id, value)) = change {
            live_setting(&mock, id, value);
        }
        let who = if ready { &r } else { &locked };
        // Where the question comes up, nothing goes until the yes.
        let why = match word {
            "cellc" => Some(rustket_ffi::UnencryptedReason::NoKey),
            "celle" => Some(rustket_ffi::UnencryptedReason::ServerOff),
            _ => None,
        };
        if let Some(why) = why {
            let t = who.obs.wait_timeline(word, |t| {
                matches!(&t.header.send,
                    rustket_ffi::SendAvailability::AskUnencrypted { why: w, .. } if *w == why)
            });
            assert_eq!(files_go(&t.header), FilesGo::Refused, "{word}");
            assert_eq!(
                sent_how(&mock, who, "cellask", true),
                FilesGo::Refused,
                "{word}"
            );
            let room = who.room.clone();
            support::rooms::call("write_unencrypted", async move {
                room.write_unencrypted(why).await
            })
            .unwrap();
        }
        let t = who.obs.wait_timeline(word, |t| {
            let e = &t.header.encryption;
            e.encrypted
                && e.sending == sending
                && t.header.upload == upload
                && e.files_encrypted == files_encrypted
        });
        assert_eq!(files_go(&t.header), outcome, "{word}");
        // Where the room encrypts, or would, a readable file needs the yes of
        // its own; the yes to a switch-off names the files.
        if ["cellb", "cellc"].contains(&word) {
            assert_eq!(
                sent_how(&mock, who, "cellown", false),
                FilesGo::Refused,
                "{word}"
            );
        } else {
            assert_eq!(sent_how(&mock, who, word, false), outcome, "{word}");
        }
        let again = format!("{word}-agreed");
        assert_eq!(sent_how(&mock, who, &again, true), outcome, "{word}");
    }
    r.room.detach();
    locked.room.detach();
}

/// An unencrypted attachment of a decrypted payload that brings another
/// message's marked address under a second marker: one marker removed would
/// leave the first, and the row would open that other file.
#[test]
fn a_marker_under_a_marker_gives_no_address() {
    let (mock, rooms) = mock();
    let small = content("hedgewick-png", 20_000);
    let s_small = seal(&small);
    history(
        &rooms,
        vec![upload_message(
            "img-1",
            T0 + 1_000,
            &room_key(),
            &payload(
                "/file-upload/i1/aa",
                "p.png",
                "image/png",
                small.len(),
                &s_small,
            ),
        )],
    );
    mock.route(
        "GET",
        "/file-upload/i1/aa",
        Reply::bytes(200, "application/octet-stream", s_small.cipher.clone()),
    );
    let r = reader(&mock, "e2e-files-double-marker", true);
    let url = file_url(&r.row("img-1"));
    let doubled = format!("{url}{MARK}junk");
    let payload = json!({"msg": "see", "attachments": [
        {"type": "file", "title": "other.bin", "title_link": doubled},
    ]});
    support::rooms::push_message(
        &mock,
        upload_message("enc-d", T0 + 4_000, &room_key(), &payload),
    );
    let row = r.row("enc-d");
    assert!(
        !format!("{row:?}").contains(MARK),
        "an unencrypted attachment offers a marked address"
    );
    assert!(row.attachments.iter().all(|a| !a.encrypted));
    r.room.detach();
}

/// An unencrypted attachment of a decrypted payload whose address becomes a
/// marked one only when it is parsed (parsing drops tabs and line breaks)
/// gives no marked address. Seen red with the mark looked for only after
/// the parsing.
#[test]
fn a_mark_that_appears_when_parsed_gives_no_address() {
    let (mock, rooms) = mock();
    let small = content("hedgewick-png", 20_000);
    let s_small = seal(&small);
    history(
        &rooms,
        vec![upload_message(
            "img-1",
            T0 + 1_000,
            &room_key(),
            &payload(
                "/file-upload/i1/aa",
                "p.png",
                "image/png",
                small.len(),
                &s_small,
            ),
        )],
    );
    let r = reader(&mock, "e2e-files-parsed-marker", true);
    let url = file_url(&r.row("img-1"));
    for (i, gap) in ["\t", "\n", "\r"].into_iter().enumerate() {
        let split = url.replace(MARK, &format!("#rustket-{gap}e2e-"));
        assert_ne!(split, url);
        let id = format!("enc-{i}");
        let payload = json!({"msg": "see", "attachments": [
            {"type": "file", "title": "other.bin", "title_link": split},
            {"title": "other.png", "image_url": split},
        ]});
        support::rooms::push_message(
            &mock,
            upload_message(&id, T0 + 4_000 + i as i64, &room_key(), &payload),
        );
        let row = r.row(&id);
        assert!(!format!("{row:?}").contains(MARK), "{gap:?}");
        assert!(row.attachments.iter().all(|a| !a.encrypted), "{gap:?}");
    }
    r.room.detach();
}

/// An encrypted file whose confirm got no answer is found by its id, which
/// stands outside the encrypted content: one upload in all. Seen red without
/// the look.
#[test]
fn a_retry_looks_for_an_encrypted_file() {
    let (mock, _rooms) = mock();
    upload_routes(&mock, None);
    let posted = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let store = posted.clone();
    mock.route_fn("POST", &confirm_path(), move |req| {
        let now = iso(rocketchat::RcDate::now().timestamp_millis());
        store.lock().unwrap().push(json!({
            "_id": "m-up", "rid": ENC, "t": "e2e", "msg": "",
            "content": req.json()["content"], "ts": now, "_updatedAt": now,
            "u": {"_id": UID, "username": "alice", "name": "Alice"},
            "file": {"_id": "f-up", "name": "0123", "type": "application/octet-stream"},
        }));
        Reply::cut()
    });
    mock.route_fn("GET", "/api/v1/chat.syncMessages", move |_| {
        let updated = posted.lock().unwrap().clone();
        Reply::json(
            200,
            json!({"result": {"updated": updated, "deleted": []}, "success": true}),
        )
    });
    let r = reader(&mock, "e2e-files-look", true);
    r.obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    let path = host_file("notes.txt", b"plain bytes");
    let id = send_file(&r.room, &path, "notes.txt", "word").unwrap();
    let rows = r
        .obs
        .wait_uploads("failed", |u| failed(u).is_some_and(|u| u.id == id));
    assert!(failed(&rows).unwrap().maybe_sent);
    upload_op(&r.room, &id, true).unwrap();
    r.obs.wait_uploads("the row gone", <[UploadRow]>::is_empty);
    assert_eq!(mock.requests_to("POST", &media_path()).len(), 1);
    r.obs
        .wait_timeline("the message", |t| t.rows.iter().any(|r| r.id == "m-up"));
}

/// `chat.syncMessages` answering `updated`, the next one held by `gate`.
fn held_look(mock: &MockRc, gate: &Gate, updated: Value) {
    let reply = json!({"result": {"updated": updated, "deleted": []}, "success": true});
    let reply = Reply::json(200, reply).held(gate);
    mock.route("GET", "/api/v1/chat.syncMessages", reply);
}

/// The upload routes, but the confirms so far lose their answer; the row of a
/// file sent then.
fn unconfirmed(mock: &MockRc, r: &Reader, readable: bool) -> String {
    mock.route("POST", &confirm_path(), Reply::cut());
    let path = host_file("look.bin", &content("hedgewick-look", 5000));
    let name = "look-secret.bin";
    let id = send_file_as(&r.room, &path, name, "hedgewick-look", readable).unwrap();
    let rows = r
        .obs
        .wait_uploads("failed", |u| failed(u).is_some_and(|u| u.id == id));
    assert!(failed(&rows).unwrap().maybe_sent);
    id
}

/// The app suspended while the look for an encrypted file runs: it finds
/// nothing, and the file goes out again encrypted, under the key it took at the
/// suspension. Seen red with a suspension that passes over a file that looks
/// (it failed).
#[test]
fn a_look_over_a_suspension_keeps_the_rooms_key() {
    let (mock, _rooms) = mock();
    upload_routes(&mock, None);
    let r = reader(&mock, "e2e-files-look-away", true);
    r.obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    let id = unconfirmed(&mock, &r, false);
    let gate = Gate::new();
    held_look(&mock, &gate, json!([]));
    upload_routes(&mock, None);
    upload_op(&r.room, &id, true).unwrap();
    mock.wait_request(|q| q.is("GET", "/api/v1/chat.syncMessages"));
    suspend(&r);
    let connections = mock.ddp_connections();
    gate.open();
    wait_active(&r, 0);
    assert!(r.room.uploads().is_empty(), "{:?}", r.room.uploads());
    assert_eq!(mock.requests_to("POST", &media_path()).len(), 2);
    only_encrypted_confirms(&mock, 2);
    only_ciphertext(&mock, &["hedgewick", "-secret.bin"]);
    still_suspended(&mock, &r, connections);
    r.room.detach();
}

/// A file that went as it was, and is looked for when its room has come to
/// encrypt files: the suspension seals it, and it goes out encrypted. Seen red
/// as above.
#[test]
fn a_look_over_a_suspension_seals_a_file_accepted_plain() {
    let (mock, _rooms) = mock();
    mock.set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    mock.set_setting("E2E_Enable_Encrypt_Files", json!(false));
    upload_routes(&mock, None);
    let r = reader(&mock, "e2e-files-look-stricter", true);
    r.obs.wait_timeline("files plain", |t| {
        t.header.encryption.sending == SendEncryption::Encrypted
            && !t.header.encryption.files_encrypted
            && t.header.upload == UploadAvailability::Allowed
    });
    let id = unconfirmed(&mock, &r, true);
    live_setting(&mock, "E2E_Enable_Encrypt_Files", true);
    r.obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    let gate = Gate::new();
    held_look(&mock, &gate, json!([]));
    upload_routes(&mock, None);
    upload_op(&r.room, &id, true).unwrap();
    mock.wait_request(|q| q.is("GET", "/api/v1/chat.syncMessages"));
    suspend(&r);
    gate.open();
    wait_active(&r, 0);
    assert!(r.room.uploads().is_empty(), "{:?}", r.room.uploads());
    let media = mock.requests_to("POST", &media_path());
    assert_eq!(media.len(), 2);
    assert_eq!(uploaded_plain(&media[1]), content("hedgewick-look", 5000));
    let confirms = mock.requests_to("POST", &confirm_path());
    assert_eq!(
        (confirms.len(), &confirms[1].json()["t"]),
        (2, &json!("e2e"))
    );
    r.room.detach();
}

/// The first attempt's message turns up at the server while the encrypted file
/// goes out again: the look before the new confirm finds it. Seen red without
/// that look.
#[test]
fn an_encrypted_file_is_looked_for_before_its_second_confirm() {
    let (mock, _rooms) = mock();
    upload_routes(&mock, None);
    let r = reader(&mock, "e2e-files-look-late", true);
    r.obs
        .wait_timeline("files encrypted", |t| t.header.encryption.files_encrypted);
    let id = unconfirmed(&mock, &r, false);
    let gate = Gate::new();
    let open = Gate::new();
    open.open();
    held_look(&mock, &open, json!([]));
    upload_routes(&mock, Some(held_media(&gate)));
    upload_op(&r.room, &id, true).unwrap();
    wait_until("sent again", || {
        mock.requests_to("POST", &media_path()).len() == 2
    });
    let now = iso(rocketchat::RcDate::now().timestamp_millis());
    let first = &mock.requests_to("POST", &confirm_path())[0];
    let m = json!({
        "_id": "m-up", "rid": ENC, "t": "e2e", "msg": "",
        "content": first.json()["content"], "ts": now, "_updatedAt": now,
        "u": {"_id": UID, "username": "alice", "name": "Alice"},
        "file": {"_id": "f-up", "name": "0123", "type": "application/octet-stream"},
    });
    held_look(&mock, &open, json!([m]));
    gate.open();
    wait_gone(&r, &id);
    only_encrypted_confirms(&mock, 1);
    r.obs
        .wait_timeline("the message", |t| t.rows.iter().any(|r| r.id == "m-up"));
    assert!(part_files(&r.downloads()).is_empty());
    r.room.detach();
}
