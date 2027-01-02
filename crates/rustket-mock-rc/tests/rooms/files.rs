//! The scene `files`: its files, the uploads into it, and the controls of
//! both.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use rustket_ffi::{
    AttachmentContent, DownloadedFile, FileMedia, FileOptions, FileToSend, MessageRow, Refusal,
    Room, TransferListener, UploadState,
};
use sha2::{Digest as _, Sha256};

use super::reading::{Quiet, Raw, list};
use super::sending::{Socket, names};
use super::*;

const PICTURES: &str = "demo-pictures";
const FILES: &str = "demo-files";
const INBOX: &str = "demo-inbox";
const DIRECT: &str = "demo-no-uploads";
const BENCH: &[u8] = include_bytes!("../../src/files/bench.jpg");
const CUP: &[u8] = include_bytes!("../../src/files/cup-red.jpg");
const LARGE: usize = (8 << 20) + 1;
const SLOW: usize = 3 << 20;

/// A folder of the device; removed at the end.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("rustket-mock-files-{}-{n}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn file(&self, name: &str, mime: Option<&str>, bytes: &[u8]) -> FileToSend {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        FileToSend {
            path: path.to_str().unwrap().to_owned(),
            name: name.to_owned(),
            mime: mime.map(str::to_owned),
            width: None,
            height: None,
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Heard(Mutex<Vec<(u64, Option<u64>)>>);

impl TransferListener for Heard {
    fn on_progress(&self, done: u64, total: Option<u64>) -> Result<(), FfiError> {
        self.0.lock().unwrap().push((done, total));
        Ok(())
    }
}

impl App {
    fn thread_in(&self, rid: &str, tmid: &str) -> Arc<Room> {
        let (a, rid, tmid) = (self.account.clone(), rid.to_owned(), tmid.to_owned());
        on_app(async move { a.open_thread(rid, tmid, Arc::new(Quiet)).await }).unwrap()
    }

    fn download(
        &self,
        url: String,
        heard: Option<Arc<dyn TransferListener>>,
    ) -> Result<DownloadedFile, FfiError> {
        let a = self.account.clone();
        on_app(async move { a.download(url, None, None, heard).await })
    }
}

impl Program {
    fn uploads(&self, id: u64) -> Vec<Value> {
        list(&self.ok("GET", &format!("/__mock/uploads?id={id}"))["uploads"])
    }

    fn downloads(&self, id: u64, file: &str) -> u64 {
        let all = self.ok("GET", &format!("/__mock/downloads?id={id}"));
        let all = list(&all["downloads"]);
        let hit = all.iter().find(|d| d["file"] == file);
        hit.map_or(0, |d| d["count"].as_u64().unwrap())
    }
}

fn send(room: &Arc<Room>, file: FileToSend, text: &str, caption: &str) -> Result<String, FfiError> {
    let some = |t: &str| (!t.is_empty()).then(|| t.to_owned());
    let options = FileOptions {
        text: some(text),
        description: some(caption),
        ..FileOptions::default()
    };
    let room = room.clone();
    on_app(async move { room.send_file(file, options).await })
}

fn failure(room: &Arc<Room>, id: &str) -> ErrorKind {
    let failed = || {
        let row = room.uploads().into_iter().find(|u| u.id == id)?;
        match row.state {
            UploadState::Failed { error } => Some(error.kind),
            _ => None,
        }
    };
    wait("the failed upload", || failed().is_some());
    failed().unwrap()
}

fn row_of(room: &Arc<Room>, id: &str) -> MessageRow {
    let rows = room.snapshot().rows;
    rows.into_iter().find(|r| r.id == id).unwrap()
}

/// What is attached to `<rid>-<word>`.
fn attached(room: &Arc<Room>, word: &str) -> Vec<AttachmentContent> {
    let row = row_of(room, &format!("{}-{word}", room.snapshot().rid));
    row.attachments.into_iter().map(|a| a.content).collect()
}

/// The addresses of a picture: the shown one and the whole one.
fn picture(room: &Arc<Room>, word: &str) -> (String, String) {
    match attached(room, word).remove(0) {
        AttachmentContent::Image { url, full_url, .. } => (url, full_url),
        other => panic!("{word}: {other:?}"),
    }
}

fn file(room: &Arc<Room>, word: &str) -> String {
    match attached(room, word).remove(0) {
        AttachmentContent::File { url, .. } => url,
        other => panic!("{word}: {other:?}"),
    }
}

fn read(file: &DownloadedFile) -> Vec<u8> {
    let bytes = std::fs::read(&file.path).unwrap();
    assert_eq!(file.size, bytes.len() as u64);
    bytes
}

fn no_such_file() -> FfiError {
    FfiError::Server {
        reason: "the server has no such file".into(),
    }
}

#[test]
fn every_picture_has_its_record() {
    let p = Program::start();
    let (app, _) = App::listed(&p.server("files").1);
    let room = app.open(PICTURES);
    assert_eq!(room.snapshot().rows.len(), 15);
    let (jpeg, png) = ("image/jpeg", "image/png");
    // The name, type and shown sides of each, and whether it has a thumbnail.
    for (word, name, mime, sides, thumb) in [
        ("landscape", "workbench.jpg", jpeg, Some((480, 300)), true),
        ("tall", "ladder.jpg", jpeg, Some((90, 360)), true),
        ("wide", "shelf.jpg", jpeg, Some((480, 77)), true),
        ("tiny", "dot.png", png, Some((8, 8)), false),
        ("no-sides", "cup.jpg", jpeg, None, false),
        ("wrong-sides", "red cup.jpg", jpeg, Some((300, 300)), false),
        ("caption", "my cup.jpg", jpeg, Some((400, 300)), false),
        ("gif", "clock.gif", "image/gif", Some((320, 240)), false),
        ("webp", "clock.webp", "image/webp", Some((240, 180)), false),
        ("broken", "door.jpg", jpeg, Some((400, 250)), false),
        ("svg", "table.png", png, Some((320, 200)), false),
        ("large", "scan.jpg", jpeg, Some((480, 300)), true),
        ("missing", "lamp.jpg", jpeg, Some((400, 300)), false),
    ] {
        let all = attached(&room, word);
        let [
            AttachmentContent::Image {
                url,
                full_url,
                width,
                height,
                mime: kind,
                size,
                name: title,
                caption,
            },
        ] = &all[..]
        else {
            panic!("{word}: {all:?}");
        };
        assert_eq!(title.as_deref(), Some(name));
        assert_eq!(kind.as_deref(), Some(mime), "{word}");
        assert_eq!(width.zip(*height), sides, "{word}");
        assert_eq!(url != full_url, thumb, "{word}");
        assert_eq!(caption.is_some(), word == "caption", "{word}");
        let whole = app.asset(full_url.clone());
        match word {
            "missing" => assert_eq!(whole.err(), Some(no_such_file())),
            "large" => {
                assert_eq!(*size, Some(LARGE as u64));
                assert!(matches!(whole.err(), Some(FfiError::Unsupported { .. })));
            }
            _ => {
                let whole = whole.unwrap();
                assert_eq!(*size, Some(whole.bytes.len() as u64), "{word}");
                assert_eq!(whole.content_type.as_deref(), Some(mime), "{word}");
            }
        }
        if thumb {
            assert!(
                app.asset(url.clone()).unwrap().bytes.len() < 20_000,
                "{word}"
            );
        }
    }
    assert_eq!(
        app.asset(picture(&room, "landscape").1).unwrap().bytes,
        BENCH
    );
    let two = attached(&room, "two");
    assert!(matches!(
        two[..],
        [
            AttachmentContent::Image { .. },
            AttachmentContent::Image { .. }
        ]
    ));
    // The picture stands in the quote.
    let quote = attached(&room, "quote");
    assert!(matches!(quote[0], AttachmentContent::Quote { .. }));
    let AttachmentContent::Image { url, .. } = &quote[1] else {
        panic!("{quote:?}");
    };
    assert_eq!(*url, picture(&room, "landscape").0);
}

#[test]
fn every_file_has_its_record() {
    let p = Program::start();
    let (app, _) = App::listed(&p.server("files").1);
    let room = app.open(FILES);
    // Without the reply, which is in the thread.
    assert_eq!(room.snapshot().rows.len(), 13);
    let unknown = "application/octet-stream";
    let (pdf, other) = ("application/pdf", FileMedia::Other);
    for (word, name, mime, kind) in [
        ("pdf", "plan.pdf", pdf, other),
        ("text", "friday.txt", "text/plain", other),
        ("csv", "boxes.csv", "text/csv", other),
        ("html", "invitation.html", "text/html", other),
        ("zip", "papers.zip", "application/zip", other),
        ("audio", "bell.mp3", "audio/mpeg", FileMedia::Audio),
        ("video", "ball.mp4", "video/mp4", FileMedia::Video),
        ("unknown", "lathe.bin", unknown, other),
        ("long-name", "", pdf, other),
        ("slow", "model.bin", unknown, other),
        ("empty", "empty.txt", "text/plain", other),
        ("missing", "receipt.pdf", pdf, other),
    ] {
        let all = attached(&room, word);
        let [
            AttachmentContent::File {
                url,
                name: title,
                mime: said,
                size,
                media,
                caption,
            },
        ] = &all[..]
        else {
            panic!("{word}: {all:?}");
        };
        let title = title.as_deref().unwrap();
        if word == "long-name" {
            assert!(
                !title.contains('\u{202e}') && title.chars().count() > 100,
                "{title}"
            );
        } else {
            assert_eq!(title, name);
        }
        // The app takes a type only from a message that says one.
        assert!(
            said.as_deref().is_none_or(|said| said == mime),
            "{word}: {said:?}"
        );
        assert_eq!(*media, kind, "{word}");
        assert_eq!(caption.is_some(), word == "pdf", "{word}");
        let whole = app.download(url.clone(), None);
        if word == "missing" {
            assert_eq!(whole.err(), Some(no_such_file()));
            continue;
        }
        let whole = whole.unwrap();
        assert_eq!(whole.content_type.as_deref(), Some(mime), "{word}");
        let bytes = read(&whole);
        assert_eq!(size.unwrap_or(0), bytes.len() as u64, "{word}");
        match word {
            "pdf" | "long-name" => assert!(bytes.starts_with(b"%PDF-")),
            "slow" => assert_eq!(bytes.len(), SLOW),
            "empty" => assert!(bytes.is_empty()),
            _ => {}
        }
    }
    let thread = app.thread_in(FILES, "demo-files-thread");
    wait("the reply", || {
        let rows = thread.snapshot().rows;
        rows.iter().any(|r| r.id == "demo-files-thread-r1")
    });
    let bytes = app.asset(file(&thread, "thread-r1")).unwrap().bytes;
    assert_eq!(bytes, include_bytes!("../../src/files/boxes.csv"));
}

/// What is too large to be shown is there to be saved; the bytes of a file
/// are for those who may read its room.
#[test]
fn a_file_is_served_as_the_server_serves_it() {
    let p = Program::start();
    let (id, url) = p.server("files");
    let (app, _) = App::listed(&url);
    let room = app.open(PICTURES);
    let large = picture(&room, "large").1;
    let shown = app.asset(large.clone());
    assert!(matches!(shown, Err(FfiError::Unsupported { .. })));
    let bytes = read(&app.download(large, None).unwrap());
    assert_eq!(bytes.len(), LARGE);
    assert!(bytes.starts_with(BENCH) && bytes.ends_with(&[0]));
    assert_eq!(p.downloads(id, "demo-pictures-large-file"), 2);
    assert_eq!(p.downloads(id, "demo-pictures-tall-file"), 0);

    // Text files, which `http` can read.
    let path = "/file-upload/demo-files-text-file/friday.txt";
    let raw = Raw::new(&url);
    let who = &raw.who;
    let ask = |path: &str, headers: &[(&str, &str)]| http(&url, "GET", path, headers, "").unwrap();
    let text = include_str!("../../src/files/notes.txt");
    let headers = [(who[0].0, who[0].1.as_str()), (who[1].0, who[1].1.as_str())];
    assert_eq!(ask(path, &headers), (200, text.to_owned()));
    let query = format!("{path}?rc_uid={}&rc_token={}", who[0].1, who[1].1);
    assert_eq!(ask(&query, &[]).0, 200);
    let cookie = format!("a=b; rc_uid={}; rc_token={}", who[0].1, who[1].1);
    assert_eq!(ask(path, &[("Cookie", &cookie)]).0, 200);
    assert_eq!(ask(path, &[]), (403, String::new()));
    assert_eq!(
        ask(&format!("{path}?rc_uid={}&rc_token=x", who[0].1), &[]).0,
        403
    );
    assert_eq!(ask("/file-upload/nothing/friday.txt", &[]).0, 404);
}

/// Half of a held file is there, also for an app that was held up itself, and
/// the rest comes when it is let go or never; its length is said unless the
/// storage compresses.
#[test]
fn a_held_file_shows_its_progress() {
    let p = Program::start();
    let (id, url) = p.server("files");
    let (app, _) = App::listed(&url);
    let room = app.open(FILES);
    let slow = file(&room, "slow");
    let start = || {
        let heard = Arc::new(Heard::default());
        let (account, url, listener) = (app.account.clone(), slow.clone(), heard.clone());
        let thread = std::thread::spawn(move || {
            let call = account.download(url, None, None, Some(listener));
            futures::executor::block_on(call)
        });
        let half = (SLOW / 2) as u64;
        wait("the first half", || {
            let last = heard.0.lock().unwrap().last().map_or(0, |h| h.0);
            (half - (10 << 10)..=half).contains(&last)
        });
        assert!(!thread.is_finished());
        let total = heard.0.lock().unwrap().last().unwrap().1;
        (thread, total)
    };
    p.answer(id, "file", "hold");
    let (thread, total) = start();
    assert_eq!(total, Some(SLOW as u64));
    p.answer(id, "file", "cut");
    let broken = join(thread);
    assert!(
        matches!(broken, Err(FfiError::Network { .. })),
        "{broken:?}"
    );

    p.setting(id, "FileUpload_Storage_Type", "GridFS");
    p.answer(id, "file", "hold");
    let (thread, total) = start();
    assert_eq!(total, None);
    p.answer(id, "file", "ok");
    assert_eq!(read(&join(thread).unwrap()).len(), SLOW);
    assert_eq!(p.downloads(id, "demo-files-slow-file"), 2);

    for how in ["not-found", "error", "limit", "cut"] {
        p.answer(id, "file", how);
        assert!(app.asset(slow.clone()).is_err(), "{how}");
    }
    p.answer(id, "file", "ok");
    assert_eq!(app.asset(slow).unwrap().bytes.len(), SLOW);
}

/// Waits until the uploads of the room are over and gives the rows that came.
fn arrived(room: &Arc<Room>, before: &[String], count: usize) -> Vec<MessageRow> {
    let new = || {
        let mut rows = room.snapshot().rows;
        rows.retain(|r| !before.contains(&r.id));
        rows
    };
    wait("the file's message", || {
        room.uploads().is_empty() && new().len() >= count
    });
    let rows = new();
    assert_eq!(rows.len(), count);
    rows
}

fn known(room: &Arc<Room>) -> Vec<String> {
    let rows = room.snapshot().rows;
    rows.into_iter().map(|r| r.id).collect()
}

#[test]
fn a_file_sent_arrives_once_with_its_picture() {
    let p = Program::start();
    let (id, url) = p.server("files");
    let (app, _) = App::listed(&url);
    let folder = Folder::new();
    let room = app.open(INBOX);
    let before = known(&room);
    let bench = folder.file("Maya at home.jpg", None, BENCH);
    send(&room, bench, "Look at this", "The bench").unwrap();
    let row = arrived(&room, &before, 1).remove(0);
    let AttachmentContent::Image {
        url: shown,
        full_url,
        width,
        height,
        name,
        caption,
        ..
    } = &row.attachments[0].content
    else {
        panic!("{row:?}");
    };
    assert_eq!((*width, *height), (Some(480), Some(300)));
    assert_eq!(name.as_deref(), Some("Maya at home.jpg"));
    assert!(caption.is_some() && shown != full_url);
    assert_eq!(app.asset(shown.clone()).unwrap().bytes, BENCH);
    assert_eq!(app.asset(full_url.clone()).unwrap().bytes, BENCH);

    let tmid = "demo-inbox-thread";
    let thread = app.thread_in(INBOX, tmid);
    wait("the thread", || {
        thread
            .snapshot()
            .rows
            .iter()
            .any(|r| r.id == "demo-inbox-thread-r1")
    });
    let in_thread = known(&thread);
    send(&thread, folder.file("cup.jpg", None, CUP), "", "").unwrap();
    let reply = arrived(&thread, &in_thread, 1).remove(0);
    assert_eq!(reply.tmid.as_deref(), Some(tmid));
    // The room shows the first file still once, and not the reply.
    arrived(&room, &before, 1);
    // The smaller picture that the server made is not in the list of its files.
    let listed = Raw::new(&url).ok(&format!("channels.files?roomId={INBOX}&name=home"));
    assert_eq!(listed["total"], 1);

    let all = p.uploads(id);
    assert_eq!(all.len(), 2);
    let digest = |bytes: &[u8]| -> String {
        let sum = Sha256::digest(bytes);
        sum.iter().map(|b| format!("{b:02x}")).collect()
    };
    for (entry, bytes, name, text, caption, tmid) in [
        (&all[0], BENCH, 16, 12, 9, Value::Null),
        (&all[1], CUP, 7, 0, 0, json!(tmid)),
    ] {
        assert_eq!(entry["rid"], INBOX);
        assert_eq!(entry["size"], bytes.len());
        assert_eq!(entry["sha256"], digest(bytes));
        assert_eq!(entry["sentMime"], "image/jpeg");
        assert_eq!(entry["mime"], "image/jpeg");
        assert_eq!(entry["nameLength"], name);
        assert_eq!(
            (&entry["textLength"], &entry["captionLength"]),
            (&json!(text), &json!(caption))
        );
        assert_eq!(entry["tmid"], tmid);
        assert_eq!(
            (&entry["confirms"], &entry["confirmed"]),
            (&json!(1), &json!(true))
        );
    }
    let said = json!(all).to_string().to_lowercase();
    for word in ["maya", "home", "cup", "look", "bench"] {
        assert!(!said.contains(word), "{word} in {said}");
    }

    // What can be done with a message can be done with this one, too.
    let raw = Raw::new(&url);
    let kept = || {
        raw.messages(INBOX)
            .into_iter()
            .find(|m| m["_id"] == *row.id)
    };
    let (r, mid) = (room.clone(), row.id.clone());
    on_app(async move { r.react(mid, ":tada:".into(), true).await }).unwrap();
    assert!(kept().unwrap()["reactions"].is_object());
    let (r, mid) = (room.clone(), row.id.clone());
    on_app(async move { r.edit(mid, "Look here".into(), None).await }).unwrap();
    let edited = kept().unwrap();
    assert_eq!(edited["msg"], "Look here");
    assert_eq!(edited["attachments"][0]["image_alt"], "The bench");
    let (r, mid) = (room.clone(), row.id.clone());
    on_app(async move { r.delete_message(mid).await }).unwrap();
    wait("the deleted row", || known(&room) == before);
    assert!(kept().is_none());
    assert_eq!(app.asset(full_url.clone()).err(), Some(no_such_file()));
}

/// The body of a form with one file.
pub fn form(name: &str, mime: &str, text: &str) -> String {
    format!(
        "--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\
         Content-Type: {mime}\r\n\r\n{text}\r\n--b--\r\n"
    )
}

impl Raw {
    pub fn media(&self, rid: &str, body: &str) -> (u16, Value) {
        self.try_media(rid, body).unwrap()
    }

    /// `None` when the connection broke off.
    fn try_media(&self, rid: &str, body: &str) -> Option<(u16, Value)> {
        let [id, token] = &self.who;
        let headers = [
            (id.0, id.1.as_str()),
            (token.0, token.1.as_str()),
            ("Content-Type", "multipart/form-data; boundary=b"),
        ];
        let path = format!("/api/v1/rooms.media/{rid}");
        let (status, body) = http(&self.url, "POST", &path, &headers, body)?;
        Some((status, serde_json::from_str(&body).unwrap()))
    }
}

/// The server refuses by itself, and the app says why.
#[test]
fn files_are_refused_in_the_order_of_the_server() {
    let p = Program::start();
    let (id, url) = p.server("files");
    let raw = Raw::new(&url);
    let exe = form("setup.exe", "application/octet-stream", "MZ");
    let refused = |rid: &str, body: &str| {
        let (status, body) = raw.media(rid, body);
        assert_eq!((status, &body["success"]), (400, &json!(false)));
        body["errorType"].as_str().unwrap_or_default().to_owned()
    };
    assert_eq!(raw.media("demo-nowhere", &exe).0, 403);
    assert_eq!(refused(INBOX, "--b--\r\n"), "error-no-file");
    let direct = "error-direct-message-file-upload-not-allowed";
    assert_eq!(refused(DIRECT, &exe), direct);
    assert_eq!(refused("demo-dm-leo", &exe), direct);
    assert_eq!(refused(INBOX, &exe), "error-invalid-file-type");
    let empty = form("a.txt", "text/plain", "");
    assert_eq!(refused(INBOX, &empty), "file-too-small");
    let rubbish = form("a.jpg", "image/jpeg", "no picture");
    assert_eq!(refused(INBOX, &rubbish), "ufs: cannot upload file");
    let bitmap = form("a.bmp", "application/octet-stream", "BM");
    assert_eq!(refused(INBOX, &bitmap), "ufs: cannot upload file");
    p.setting(id, "FileUpload_MaxFileSize", "0");
    assert_eq!(refused(DIRECT, &exe), direct);
    assert_eq!(refused(INBOX, &exe), "error-file-too-large");
    assert_eq!(refused(INBOX, &empty), "file-too-small");
    p.setting(id, "FileUpload_MaxFileSize", "5242880");
    p.setting(id, "FileUpload_Enabled", "false");
    assert_eq!(refused(DIRECT, &exe), "error-file-upload-disabled");
    p.setting(id, "FileUpload_MaxFileSize", "1");
    assert_eq!(refused(DIRECT, &exe), "error-file-too-large");
    p.setting(id, "FileUpload_MaxFileSize", "-1");
    for (key, value) in [
        ("FileUpload_Enabled", "true"),
        ("FileUpload_Enabled_Direct", "true"),
        ("FileUpload_MediaTypeBlackList", ""),
        ("FileUpload_MediaTypeWhiteList", "application/*"),
    ] {
        p.setting(id, key, value);
    }
    assert_eq!(raw.media(DIRECT, &exe).0, 200);
    let text = form("a.txt", "text/plain", "one");
    assert_eq!(refused(DIRECT, &text), "error-invalid-file-type");
    for wrong in [
        "FileUpload_MaxFileSize&value=x",
        "FileUpload_Storage_Type&value=S3",
    ] {
        let path = format!("/__mock/setting?id={id}&key={wrong}");
        assert_eq!(p.call("POST", &path).0, 400);
    }
    // Only the one that was taken has an id.
    let all = p.uploads(id);
    let ids: Vec<_> = all.iter().filter(|u| u["file"].is_string()).collect();
    assert_eq!((all.len(), ids.len()), (14, 1));
}

#[test]
fn the_app_says_why_a_file_was_refused() {
    let p = Program::start();
    let (id, url) = p.server("files");
    let (app, _) = App::listed(&url);
    let folder = Folder::new();
    let inbox = app.open(INBOX);
    let refusal = |room: &Arc<Room>, file: FileToSend| match send(room, file, "", "") {
        Ok(id) => failure(room, &id),
        Err(e) => match e {
            FfiError::Refused { refusal, .. } => ErrorKind::Refused { refusal },
            other => panic!("{other:?}"),
        },
    };
    let refused = |refusal| ErrorKind::Refused { refusal };
    let large = folder.file("large.bin", None, &vec![1; (5 << 20) + 1]);
    assert_eq!(refusal(&inbox, large), refused(Refusal::FileTooLarge));
    // The app's own check knows the type only when it is told; else the
    // server refuses.
    let exe = "application/x-msdownload";
    let told = folder.file("setup.exe", Some(exe), b"MZ");
    assert_eq!(refusal(&inbox, told), refused(Refusal::FileTypeNotAllowed));
    assert_eq!(p.uploads(id).len(), 0);
    let untold = folder.file("setup.exe", None, b"MZ");
    assert_eq!(
        refusal(&inbox, untold),
        refused(Refusal::FileTypeNotAllowed)
    );
    let all = p.uploads(id);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0]["sentMime"], "application/octet-stream");
    assert_eq!(all[0]["mime"], "application/x-msdos-program");
    let direct = app.open(DIRECT);
    let cup = || folder.file("cup.jpg", None, CUP);
    let kind = refusal(&direct, cup());
    assert!(matches!(kind, ErrorKind::Refused { .. }), "{kind:?}");
    // A word goes there.
    let r = direct.clone();
    on_app(async move { r.send("Hello".into(), Default::default()).await }).unwrap();
    wait("the word", || direct.snapshot().rows.len() == 3);
    p.setting(id, "FileUpload_Enabled", "false");
    wait("uploads off", || {
        matches!(
            send(&inbox, cup(), "", ""),
            Err(FfiError::Refused {
                refusal: Refusal::UploadsOff,
                ..
            })
        )
    });
}

/// The answer of the confirm is lost: the message is there once, whatever the
/// app does about it.
#[test]
fn a_lost_confirm_leaves_one_message() {
    let p = Program::start();
    let (id, url) = p.server("files");
    let (app, _) = App::listed(&url);
    let folder = Folder::new();
    let room = app.open(INBOX);
    let before = known(&room);
    p.answer(id, "confirm", "lost");
    send(&room, folder.file("cup.jpg", None, CUP), "", "").unwrap();
    wait("the message", || known(&room).len() > before.len());
    wait("the end of the upload", || {
        let all = room.uploads();
        all.iter()
            .all(|u| matches!(u.state, UploadState::Failed { .. }))
    });
    // The thread's reply is not in the room.
    let raw = Raw::new(&url);
    assert_eq!(raw.messages(INBOX).len(), before.len() + 2);
    let all = p.uploads(id);
    assert_eq!((all.len(), &all[0]["confirmed"]), (1, &json!(true)));
}

/// Each answer of both steps, asked without the app; and a second confirm.
#[test]
fn the_two_steps_answer_on_command() {
    let p = Program::start();
    let (id, url) = p.server("files");
    p.echo(id, "before");
    let raw = Raw::new(&url);
    let text = form("a.txt", "text/plain", "one\r\ntwo");
    let mut socket = Socket::new(&p, id, &raw);
    socket.heard();
    for (how, status) in [
        ("not-found", 404),
        ("error", 500),
        ("refused", 400),
        ("limit", 429),
    ] {
        p.answer(id, "media", how);
        let path = format!("rooms.media/{INBOX}");
        assert_eq!(raw.post(&path, &json!({})).unwrap().0, status, "{how}");
    }
    p.answer(id, "media", "ok");
    let (status, media) = raw.media(INBOX, &text);
    assert_eq!(status, 200);
    let file = media["file"]["_id"].as_str().unwrap().to_owned();
    assert_eq!(media["file"]["url"], format!("/file-upload/{file}/a.txt"));
    let count = raw.messages(INBOX).len();
    let path = format!("rooms.mediaConfirm/{INBOX}/{file}");
    let body = json!({"msg": "one", "description": "*two*"});
    for (how, status) in [
        ("not-found", Some(404)),
        ("error", Some(500)),
        ("refused", Some(400)),
        ("limit", Some(429)),
        ("cut", None),
    ] {
        p.answer(id, "confirm", how);
        assert_eq!(raw.post(&path, &body).map(|r| r.0), status, "{how}");
    }
    assert_eq!(raw.messages(INBOX).len(), count, "nothing was done");
    p.answer(id, "confirm", "ok");
    assert!(socket.heard().is_empty());
    let (status, first) = raw.post(&path, &body).unwrap();
    assert_eq!(status, 200);
    let m = &first["message"];
    assert_eq!(
        (&m["msg"], &m["attachments"][0]["description"]),
        (&json!("one"), &json!("*two*"))
    );
    assert_eq!(m["files"][0]["size"], 8);
    let told = socket.heard();
    let row = format!("room-messages __my_messages__ {INBOX} none");
    assert_eq!(names(&told).iter().filter(|n| **n == row).count(), 1);
    // As on the server: another message, and the first is the answer.
    let (_, second) = raw.post(&path, &body).unwrap();
    assert_eq!(second["message"]["_id"], m["_id"]);
    assert_eq!(raw.messages(INBOX).len(), count + 2);
    assert_eq!(p.uploads(id)[0]["confirms"], 7);

    let wrong = format!("rooms.mediaConfirm/{INBOX}/nothing");
    let (status, answer) = raw.post(&wrong, &body).unwrap();
    assert_eq!(
        (status, &answer["errorType"]),
        (400, &json!("invalid-file"))
    );
    // Nor in another room than its own.
    let other = format!("rooms.mediaConfirm/{FILES}/{file}");
    assert_eq!(raw.post(&other, &body).unwrap().0, 400);
    let nowhere = format!("rooms.mediaConfirm/demo-nowhere/{file}");
    assert_eq!(raw.post(&nowhere, &body).unwrap().0, 403);
    let long = json!({"description": "x".repeat(5001)});
    let (_, answer) = raw.post(&path, &long).unwrap();
    assert_eq!(answer["errorType"], "error-message-size-exceeded");
}

/// The first step cut, lost and held, and the second held: what was done is
/// done before the answer.
#[test]
fn a_step_is_done_before_its_answer() {
    let p = Program::start();
    let (id, url) = p.server("files");
    let raw = Raw::new(&url);
    let text = form("a.txt", "text/plain", "one");
    p.answer(id, "media", "cut");
    assert!(raw.try_media(INBOX, &text).is_none());
    p.answer(id, "media", "lost");
    assert!(raw.try_media(INBOX, &text).is_none());
    let all = p.uploads(id);
    let ids: Vec<_> = all.iter().map(|u| u["file"].is_string()).collect();
    assert_eq!(ids, [false, true], "cut does nothing, lost keeps the file");

    for end in ["ok", "lost"] {
        p.answer(id, "media", "hold");
        let (before, (url, text)) = (p.uploads(id).len(), (url.clone(), text.clone()));
        let call = std::thread::spawn(move || Raw::new(&url).try_media(INBOX, &text));
        wait("the kept file", || {
            let all = p.uploads(id);
            all.len() > before && all[before]["file"].is_string()
        });
        assert!(!call.is_finished());
        p.answer(id, "media", end);
        let answer = join(call);
        assert_eq!(answer.is_some(), end == "ok", "{end}");
        if let Some((status, answer)) = answer {
            assert_eq!(status, 200);
            assert_eq!(answer["file"]["_id"], p.uploads(id)[before]["file"]);
        }
    }

    let file = p.uploads(id)[1]["file"].as_str().unwrap().to_owned();
    let count = raw.messages(INBOX).len();
    p.answer(id, "confirm", "hold");
    let (address, path) = (url.clone(), format!("rooms.mediaConfirm/{INBOX}/{file}"));
    let call = std::thread::spawn(move || Raw::new(&address).post(&path, &json!({"msg": "one"})));
    wait("the message", || raw.messages(INBOX).len() == count + 1);
    assert!(!call.is_finished());
    assert_eq!(p.uploads(id)[1]["confirmed"], true);
    p.answer(id, "confirm", "ok");
    let (status, answer) = join(call).unwrap();
    assert_eq!(
        (status, &answer["message"]["file"]["_id"]),
        (200, &json!(file))
    );
}

/// The file of a deleted message goes, but not while the message has replies.
#[test]
fn a_deleted_message_with_replies_leaves_its_file() {
    let p = Program::start();
    let (id, url) = p.server("files");
    let raw = Raw::new(&url);
    let text = form("a.txt", "text/plain", "one");
    for replies in [false, true] {
        let (_, media) = raw.media(INBOX, &text);
        let file = media["file"]["_id"].as_str().unwrap();
        let path = format!("rooms.mediaConfirm/{INBOX}/{file}");
        let (_, done) = raw.post(&path, &json!({})).unwrap();
        let message = done["message"]["_id"].as_str().unwrap();
        if replies {
            let reply = format!("do=reply&rid={INBOX}&tmid={message}&from=leo&text=Good");
            p.ok("POST", &format!("/__mock/rooms?id={id}&{reply}"));
        }
        let status = || {
            let headers = [&raw.who[0], &raw.who[1]].map(|(k, v)| (*k, v.as_str()));
            let path = format!("/file-upload/{file}/a.txt");
            http(&url, "GET", &path, &headers, "").unwrap().0
        };
        assert_eq!(status(), 200);
        let gone = json!({"roomId": INBOX, "msgId": message, "asUser": true});
        assert_eq!(raw.post("chat.delete", &gone).unwrap().0, 200);
        assert_eq!(status(), if replies { 200 } else { 404 });
    }
}
