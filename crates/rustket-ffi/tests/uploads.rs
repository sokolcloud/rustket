//! `Room.send_file` against the mock server of `support/mock_rc.rs`: the
//! refusals (nothing registered), an upload's row from `Waiting` to gone and
//! its message shown once, a thread's file, failures of either step with
//! retry and discard, cancel while running and while waiting, two at once,
//! the list of a handle opened later, the notice with no handle open, a
//! sign-out during an upload, the server's refusals as kinds, a file removed
//! or replaced before a retry, the room checks again at a start and a retry,
//! uploads of a room that went, nothing of the user's file in a log line;
//! the account's count and summary of its uploads, all of them cancelled at
//! once, uploads that go on while the app is suspended, and the look for a file
//! whose confirm got no answer.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rocketchat::RcDate;
use rustket_ffi::{
    AccountNotice, AccountPhase, Connection, ErrorKind, FailedUpload, FfiError, FileOptions,
    FileToSend, Refusal, Room, RoomClosedReason, SendAvailability, UploadAvailability, UploadRow,
    UploadState, UploadsSummary,
};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, Request, UID};
use support::rooms::*;

/// How long something that must not happen is waited for.
const WINDOW: Duration = Duration::from_millis(300);

/// What the mock's upload routes answer, per request in order.
#[derive(Default)]
struct Up {
    /// Gates of the next `rooms.media` requests (the answer is held).
    media_holds: Mutex<VecDeque<Gate>>,
    /// Answers of the next `rooms.media` requests instead of the stored file.
    media_fails: Mutex<VecDeque<Reply>>,
    /// Answers of the next `rooms.mediaConfirm` requests instead of the
    /// message.
    confirm_fails: Mutex<VecDeque<Reply>>,
    /// The same, but the message is posted.
    confirm_lost: Mutex<VecDeque<Reply>>,
    /// Every message the server made.
    posted: Mutex<Vec<Value>>,
    /// Gates and answers of the next looks ([`Up::looks`]).
    look_holds: Mutex<VecDeque<Gate>>,
    look_fails: Mutex<VecDeque<Reply>>,
    next: AtomicUsize,
}

const SYNC: &str = "/api/v1/chat.syncMessages";

fn media_path(rid: &str) -> String {
    format!("/api/v1/rooms.media/{rid}")
}

/// Before the file's id.
fn confirm_path(rid: &str) -> String {
    format!("/api/v1/rooms.mediaConfirm/{rid}/")
}

/// The id of the `n`th file stored in `rid`.
fn file_id(rid: &str, n: usize) -> String {
    format!("f-{rid}-{n}")
}

impl Up {
    /// The upload routes of `rids` on `mock`.
    fn install(mock: &MockRc, rids: &[&str]) -> Arc<Self> {
        let up = Arc::new(Self::default());
        for rid in rids {
            let (u, r) = (up.clone(), (*rid).to_owned());
            let files = AtomicUsize::new(0);
            mock.route_fn("POST", &media_path(rid), move |_| {
                let id = file_id(&r, files.fetch_add(1, Ordering::SeqCst));
                let reply = u
                    .media_fails
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| {
                        Reply::json(
                            200,
                            json!({"file": {"_id": id, "url": format!("/file-upload/{id}/x")},
                               "success": true}),
                        )
                    });
                match u.media_holds.lock().unwrap().pop_front() {
                    Some(g) => reply.held(&g),
                    None => reply,
                }
            });
            let (u, r) = (up.clone(), (*rid).to_owned());
            mock.route_prefix("POST", &confirm_path(rid), move |req| {
                if let Some(fail) = u.confirm_fails.lock().unwrap().pop_front() {
                    return fail;
                }
                let n = u.next.fetch_add(1, Ordering::SeqCst);
                let m = uploaded(&r, n, req);
                u.posted.lock().unwrap().push(m.clone());
                if let Some(lost) = u.confirm_lost.lock().unwrap().pop_front() {
                    return lost;
                }
                Reply::json(200, json!({"message": m, "success": true}))
            });
        }
        up
    }

    /// `chat.syncMessages` answers what was posted since the time asked for.
    fn looks(self: &Arc<Self>, mock: &MockRc) {
        let u = self.clone();
        mock.route_fn("GET", SYNC, move |r| {
            let rid = r.query_param("roomId").unwrap();
            let mut posted = u.posted.lock().unwrap().clone();
            let since = RcDate::parse_iso(&r.query_param("lastUpdate").unwrap());
            let at = |m: &Value| RcDate::parse_iso(m["_updatedAt"].as_str().unwrap());
            posted.retain(|m| m["rid"] == rid && at(m) > since);
            let fail = u.look_fails.lock().unwrap().pop_front();
            let reply = fail.unwrap_or_else(|| {
                Reply::json(
                    200,
                    json!({"result": {"updated": posted, "deleted": []}, "success": true}),
                )
            });
            match u.look_holds.lock().unwrap().pop_front() {
                Some(g) => reply.held(&g),
                None => reply,
            }
        });
    }

    fn hold(&self) -> Gate {
        let g = Gate::new();
        self.media_holds.lock().unwrap().push_back(g.clone());
        g
    }
}

/// The message the server makes of a confirmed file (REST dates).
fn uploaded(rid: &str, n: usize, req: &Request) -> Value {
    let body = req.json();
    let file = req.path.rsplit('/').next().unwrap();
    let now = RcDate::now().timestamp_millis();
    let mut m = json!({
        "_id": format!("m-up-{rid}-{n}"), "rid": rid,
        "msg": body["msg"].as_str().unwrap_or_default(),
        "ts": iso(now), "_updatedAt": iso(now),
        "u": {"_id": UID, "username": "alice", "name": "Alice"},
        "file": {"_id": file, "name": "x", "type": "text/plain"},
        "attachments": [{"title": "x", "type": "file", "title_link": format!("/file-upload/{file}/x"),
                          "description": body["description"]}],
    });
    if let Some(t) = body["tmid"].as_str() {
        m["tmid"] = json!(t);
    }
    m
}

/// The same message as DDP sends it.
fn live(m: &Value) -> Value {
    let mut m = m.clone();
    for key in ["ts", "_updatedAt"] {
        let ms = RcDate::parse_iso(m[key].as_str().unwrap())
            .unwrap()
            .timestamp_millis();
        m[key] = json!({ "$date": ms });
    }
    m
}

/// A file of `len` bytes named `name` in a fresh directory.
fn host_file(name: &str, len: usize) -> PathBuf {
    let dir = PathBuf::from(support::dirs("up-files").cache_dir);
    let p = dir.join(name);
    std::fs::write(&p, "u".repeat(len)).unwrap();
    p
}

fn file(path: &Path, name: &str) -> FileToSend {
    FileToSend {
        path: path.to_string_lossy().into_owned(),
        name: name.to_owned(),
        mime: None,
        width: None,
        height: None,
    }
}

fn send_file(room: &Arc<Room>, f: FileToSend, options: FileOptions) -> Result<String, FfiError> {
    let r = room.clone();
    call("send_file", async move { r.send_file(f, options).await })
}

fn plain(room: &Arc<Room>, path: &Path) -> Result<String, FfiError> {
    send_file(room, file(path, "notes.txt"), FileOptions::default())
}

fn cancel(room: &Arc<Room>, id: &str) -> Result<(), FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call("cancel_upload", async move { r.cancel_upload(id).await })
}

fn retry_up(room: &Arc<Room>, id: &str) -> Result<(), FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call("retry_upload", async move { r.retry_upload(id).await })
}

fn state_of(rows: &[UploadRow], id: &str) -> Option<UploadState> {
    rows.iter().find(|r| r.id == id).map(|r| r.state.clone())
}

fn failed_kind(rows: &[UploadRow], id: &str) -> Option<ErrorKind> {
    match state_of(rows, id) {
        Some(UploadState::Failed { error }) => Some(error.kind),
        _ => None,
    }
}

fn refused(refusal: Refusal) -> Result<String, FfiError> {
    Err(FfiError::Refused { refusal })
}

fn medias(s: &Setup, rid: &str) -> usize {
    s.mock.requests_to("POST", &media_path(rid)).len()
}

fn confirms(s: &Setup, rid: &str) -> Vec<Request> {
    let mut all = s.mock.requests();
    all.retain(|r| r.method == "POST" && r.path.starts_with(&confirm_path(rid)));
    all
}

fn open_main(s: &Setup) -> (Arc<Room>, Arc<RoomRec>) {
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    (room, obs)
}

/// Every refusal of `send_file` answers its kind with nothing registered: no
/// request, no row, no list with a row. Catches: a check after the
/// registration, a path or a name in an error text.
#[test]
fn refusals_register_nothing() {
    let s = setup_with("up-refusals", |m| {
        m.set_setting("FileUpload_MaxFileSize", json!(10));
        m.set_setting("Message_MaxAllowedSize", json!(20));
    });
    Up::install(&s.mock, &[MAIN, RO]);
    let (room, obs) = open_main(&s);
    let header = room.snapshot().header;
    assert_eq!(header.upload, UploadAvailability::Allowed);
    assert_eq!(header.upload_max_bytes, Some(10));
    let ok = host_file("secret-ok-7c1.txt", 5);
    let invalid = |r: Result<String, FfiError>| match r {
        Err(FfiError::InvalidArgument { reason }) => {
            assert!(!reason.contains("secret"), "{reason}");
        }
        other => panic!("expected InvalidArgument, got {other:?}"),
    };
    invalid(send_file(
        &room,
        file(Path::new(""), "a.txt"),
        FileOptions::default(),
    ));
    let missing = ok.with_file_name("secret-missing-7c1.txt");
    invalid(plain(&room, &missing));
    invalid(plain(&room, ok.parent().unwrap()));
    // A relative path, even to a file that exists (the package's manifest
    // in the tests' working directory).
    invalid(plain(&room, Path::new("Cargo.toml")));
    invalid(send_file(
        &room,
        file(&ok, &"n".repeat(5000)),
        FileOptions::default(),
    ));
    assert_eq!(
        plain(&room, &host_file("empty.txt", 0)),
        refused(Refusal::FileEmpty)
    );
    assert_eq!(
        plain(&room, &host_file("big.txt", 11)),
        refused(Refusal::FileTooLarge)
    );
    assert_eq!(
        send_file(&room, file(&ok, "pic.svg"), FileOptions::default()),
        refused(Refusal::FileTypeNotAllowed)
    );
    let mut svg = file(&ok, "pic.png");
    svg.mime = Some("image/svg+xml".into());
    assert_eq!(
        send_file(&room, svg, FileOptions::default()),
        refused(Refusal::FileTypeNotAllowed)
    );
    let text = |t: &str| FileOptions {
        text: Some(t.into()),
        ..Default::default()
    };
    assert_eq!(
        send_file(&room, file(&ok, "a.txt"), text("/leave secret")),
        refused(Refusal::CommandNotSent)
    );
    assert_eq!(
        send_file(&room, file(&ok, "a.txt"), text(&"x".repeat(21))),
        Err(FfiError::MessageTooLong { max: 20 })
    );
    let long_description = FileOptions {
        description: Some("d".repeat(21)),
        ..Default::default()
    };
    assert_eq!(
        send_file(&room, file(&ok, "a.txt"), long_description),
        Err(FfiError::MessageTooLong { max: 20 })
    );
    // A read-only room: the text send's answer.
    let ro_obs = RoomRec::new();
    let ro = open(&s.account, RO, &ro_obs).unwrap();
    assert_eq!(ro.snapshot().header.upload, UploadAvailability::Blocked);
    assert_eq!(plain(&ro, &ok), refused(Refusal::RoomNotWritable));
    std::thread::sleep(WINDOW);
    assert_eq!(medias(&s, MAIN) + medias(&s, RO), 0);
    assert!(room.uploads().is_empty() && ro.uploads().is_empty());
    assert!(
        obs.seen.lock().unwrap().uploads.iter().all(Vec::is_empty),
        "a list with a row"
    );
    // Signed out.
    let a = s.account.clone();
    assert_eq!(call("logout", async move { a.logout(false).await }), Ok(()));
    let again = RoomRec::new();
    assert!(open(&s.account, MAIN, &again).is_err());
    assert!(matches!(
        plain(&room, &ok),
        Err(FfiError::UnknownRoom | FfiError::NotSignedIn)
    ));
}

/// Uploads off, and off in direct messages: the header says it and
/// `send_file` is refused `UploadsOff`. Catches: the direct-message rule
/// missing, a header that allows what the call refuses.
#[test]
fn uploads_off_are_refused() {
    let s = setup_with("up-off", |m| {
        m.set_setting("FileUpload_Enabled", json!(false))
    });
    Up::install(&s.mock, &[MAIN]);
    let (main_room, _obs) = open_main(&s);
    assert_eq!(main_room.snapshot().header.upload, UploadAvailability::Off);
    let ok = host_file("a.txt", 5);
    assert_eq!(plain(&main_room, &ok), refused(Refusal::UploadsOff));

    const DM: &str = "r-dm";
    let s = setup_with("up-off-dm", |m| {
        m.set_setting("FileUpload_Enabled_Direct", json!(false));
        let mut subs = subscriptions();
        subs.push(sub(DM, "d", 0, None));
        let mut rooms = rooms();
        rooms.push(room(DM, "d", json!({"usernames": ["alice", "bob"]})));
        m.route(
            "GET",
            "/api/v1/subscriptions.get",
            Reply::json(200, json!({"update": subs, "remove": [], "success": true})),
        );
        m.route(
            "GET",
            "/api/v1/rooms.get",
            Reply::json(200, json!({"update": rooms, "remove": [], "success": true})),
        );
    });
    Up::install(&s.mock, &[MAIN, DM]);
    let dm_obs = RoomRec::new();
    let dm = open(&s.account, DM, &dm_obs).unwrap();
    assert_eq!(
        dm.snapshot().header.upload,
        UploadAvailability::OffInDirectMessages
    );
    assert_eq!(plain(&dm, &ok), refused(Refusal::UploadsOff));
    let (main_room, _obs) = open_main(&s);
    assert_eq!(
        main_room.snapshot().header.upload,
        UploadAvailability::Allowed
    );
    std::thread::sleep(WINDOW);
    assert_eq!(medias(&s, DM), 0);
}

/// A file goes up: its row is listed before the answer, shows the whole file
/// sent while the server holds its answer, and leaves the list; both steps
/// carry what they should; the server's message shows once, also when the
/// stream brings it too. Catches: an answer before the row, a progress that
/// never reaches the end, a message shown twice, `msg` or `description`
/// lost, a `tmid` on a room's file.
#[test]
fn a_file_goes_up_and_shows_once() {
    let s = setup("up-happy");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, obs) = open_main(&s);
    obs.wait_timeline("the first page", first_page);
    let size = 300 * 1024;
    let path = host_file("report.txt", size);
    let gate = up.hold();
    let options = FileOptions {
        text: Some("  see the report  ".into()),
        description: Some(" numbers ".into()),
        readable: false,
    };
    let id = send_file(&room, file(&path, "report.txt"), options).unwrap();
    let rows = room.uploads();
    assert_eq!(rows.len(), 1, "listed before the answer");
    assert_eq!(
        (rows[0].id.as_str(), rows[0].name.as_str()),
        (id.as_str(), "report.txt")
    );
    assert_eq!(rows[0].size, size as u64);
    let media = s.mock.wait_request(|r| r.is("POST", &media_path(MAIN)));
    assert!(media.body.len() >= size, "{}", media.body.len());
    assert!(media.body.contains("filename=\"report.txt\""));
    let rows = obs.wait_uploads("the whole file sent", |u| {
        u.iter()
            .any(|r| r.state == UploadState::Uploading && r.sent == size as u64)
    });
    assert_eq!(rows.len(), 1);
    gate.open();
    obs.wait_uploads("the row gone", <[UploadRow]>::is_empty);
    let confirm = confirms(&s, MAIN);
    assert_eq!(confirm.len(), 1);
    let body = confirm[0].json();
    assert_eq!(body["msg"], "see the report");
    assert_eq!(body["description"], "numbers");
    assert!(
        body.get("tmid").is_none() && body.get("tshow").is_none(),
        "{body}"
    );
    let mid = format!("m-up-{MAIN}-0");
    obs.wait_timeline("the message", |t| is_sent(t, &mid));
    push_message(&s.mock, live(&uploaded(MAIN, 0, &confirm[0])));
    push_message(
        &s.mock,
        live_message(MAIN, "after-upload", T0 + 500_000, "next"),
    );
    let t = obs.wait_timeline("the next message", |t| row(t, "after-upload").is_some());
    assert_eq!(t.rows.iter().filter(|r| r.id == mid).count(), 1);
    assert!(room.uploads().is_empty());
}

/// A thread handle's file goes into the thread (`tmid`), and only the
/// thread's handle lists it. Catches: a thread's file posted to the room.
#[test]
fn a_thread_file_goes_into_the_thread() {
    let (s, _t) = thread_setup("up-thread");
    let mut p = message(THREADS, "p1", T0 + 200_000, (BOB, "bob"), "parent");
    p["tcount"] = json!(1);
    p["tlm"] = json!(iso(T0 + 201_000));
    p["replies"] = json!([BOB]);
    let mut r = message(THREADS, "p1-r0", T0 + 201_000, (BOB, "bob"), "reply");
    r["tmid"] = json!("p1");
    let mut history = s.rooms.history.lock().unwrap();
    let h = history.entry(THREADS.to_owned()).or_default();
    h.push((T0 + 200_000, p));
    h.push((T0 + 201_000, r));
    drop(history);
    let up = Up::install(&s.mock, &[THREADS]);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's first page", |t| row(t, "p1").is_some());
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    let gate = up.hold();
    let id = plain(&th, &host_file("t.txt", 10)).unwrap();
    assert_eq!(th.uploads().len(), 1);
    s.mock.wait_request(|r| r.is("POST", &media_path(THREADS)));
    std::thread::sleep(WINDOW);
    assert!(
        room.uploads().is_empty(),
        "the room lists the thread's file"
    );
    assert!(
        room_obs
            .seen
            .lock()
            .unwrap()
            .uploads
            .iter()
            .all(Vec::is_empty),
        "the room got the thread's file"
    );
    // The room handle does not know the thread's id.
    assert!(cancel(&room, &id).is_err());
    gate.open();
    obs.wait_uploads("the row gone", <[UploadRow]>::is_empty);
    let confirm = confirms(&s, THREADS);
    assert_eq!(confirm[0].json()["tmid"], "p1");
}

/// A failure of step 1 and of step 2: the row stays `Failed` with the kind,
/// `retry_upload` sends both steps again, `discard_upload` removes a failed
/// one; the server's refusals map to kinds. Nothing of the file reaches a
/// log line. Catches: a failed upload dropped, a retry of step 2 alone, a
/// refusal as `Other`, the name, text or path in a log line.
#[test]
fn failures_stay_for_retry_or_discard() {
    let logs = logs();
    let s = setup("up-fail");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, obs) = open_main(&s);
    let path = host_file("secret-dir-file.txt", 10);
    let options = FileOptions {
        text: Some("secret-text-41".into()),
        description: Some("secret-description-41".into()),
        readable: false,
    };
    // Step 1 fails (a server error).
    up.media_fails.lock().unwrap().push_back(Reply::json(
        500,
        json!({"success": false, "error": "broken"}),
    ));
    let id = send_file(&room, file(&path, "secret-name-41.txt"), options.clone()).unwrap();
    let rows = obs.wait_uploads("failed at step 1", |u| failed_kind(u, &id).is_some());
    assert_eq!(failed_kind(&rows, &id), Some(ErrorKind::Server));
    assert_eq!(medias(&s, MAIN), 1);
    assert!(confirms(&s, MAIN).is_empty());
    // Step 2 refuses: the server's code as a kind.
    up.confirm_fails.lock().unwrap().push_back(Reply::json(
        400,
        json!({"success": false, "error": "File exceeds allowed size of bytes [error-file-too-large]",
               "errorType": "error-file-too-large"}),
    ));
    retry_up(&room, &id).unwrap();
    let rows = obs.wait_uploads("failed at step 2", |u| {
        failed_kind(u, &id)
            == Some(ErrorKind::Refused {
                refusal: Refusal::FileTooLarge,
            })
    });
    assert_eq!(rows.len(), 1);
    assert_eq!(medias(&s, MAIN), 2, "a retry sends the file again");
    assert_eq!(confirms(&s, MAIN).len(), 1);
    // A retry that succeeds.
    retry_up(&room, &id).unwrap();
    obs.wait_uploads("the row gone", <[UploadRow]>::is_empty);
    assert_eq!((medias(&s, MAIN), confirms(&s, MAIN).len()), (3, 2));
    // Discard: a failed one goes (a waiting or running one stays:
    // `two_run_at_once_and_cancel_stops_either`).
    for (code, refusal) in [
        ("error-invalid-file-type", Refusal::FileTypeNotAllowed),
        ("error-file-upload-disabled", Refusal::UploadsOff),
        (
            "error-direct-message-file-upload-not-allowed",
            Refusal::UploadsOff,
        ),
        ("error-app-prevented", Refusal::NotAllowed),
    ] {
        up.media_fails.lock().unwrap().push_back(Reply::json(
            400,
            json!({"success": false, "error": format!("secret-name-41.txt [{code}]"), "errorType": code}),
        ));
        let id = send_file(&room, file(&path, "secret-name-41.txt"), options.clone()).unwrap();
        obs.wait_uploads(code, |u| {
            failed_kind(u, &id) == Some(ErrorKind::Refused { refusal })
        });
        room.discard_upload(id.clone());
        obs.wait_uploads("discarded", |u| state_of(u, &id).is_none());
    }
    assert_eq!(
        retry_up(&room, "upload-unknown"),
        Err(FfiError::InvalidArgument {
            reason: "no upload of this room or thread has this id".into()
        })
    );
    let lines = logs.flushed_since_start();
    assert!(lines.iter().any(|l| l.contains("uploading a file failed")));
    for secret in [
        "secret-name-41",
        "secret-text-41",
        "secret-description-41",
        "secret-dir-file",
    ] {
        assert!(!lines.iter().any(|l| l.contains(secret)), "{secret} logged");
    }
}

/// A file removed before a retry fails again with `InvalidArgument` and no
/// request; the facade never touches the host's file. Catches: a retry that
/// sends something else, a facade that deletes the file.
#[test]
fn a_file_removed_before_a_retry_fails_again() {
    let s = setup("up-removed");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, obs) = open_main(&s);
    let path = host_file("gone.txt", 10);
    up.media_fails
        .lock()
        .unwrap()
        .push_back(Reply::json(500, json!({"success": false})));
    let id = plain(&room, &path).unwrap();
    obs.wait_uploads("failed", |u| failed_kind(u, &id).is_some());
    assert!(path.exists(), "the facade removed the host's file");
    std::fs::remove_file(&path).unwrap();
    retry_up(&room, &id).unwrap();
    obs.wait_uploads("failed again", |u| {
        failed_kind(u, &id) == Some(ErrorKind::InvalidArgument)
    });
    std::thread::sleep(WINDOW);
    assert_eq!(medias(&s, MAIN), 1);
}

/// Two uploads run at once, the third waits and starts once one ended; a
/// waiting one and a running one are cancelled. Catches: more than two at
/// once, a waiting one never started, a cancelled one that posts.
#[test]
fn two_run_at_once_and_cancel_stops_either() {
    let s = setup("up-two");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, obs) = open_main(&s);
    let path = host_file("q.txt", 10);
    let gates = [up.hold(), up.hold(), up.hold()];
    let ids: Vec<String> = (0..4).map(|_| plain(&room, &path).unwrap()).collect();
    wait_until("two requests", || medias(&s, MAIN) == 2);
    std::thread::sleep(WINDOW);
    assert_eq!(medias(&s, MAIN), 2, "a third ran at once");
    let rows = room.uploads();
    let states: Vec<UploadState> = ids.iter().map(|id| state_of(&rows, id).unwrap()).collect();
    assert_eq!(
        states,
        [
            UploadState::Uploading,
            UploadState::Uploading,
            UploadState::Waiting,
            UploadState::Waiting
        ]
    );
    // Discarding a running or a waiting one changes nothing.
    room.discard_upload(ids[1].clone());
    room.discard_upload(ids[2].clone());
    std::thread::sleep(WINDOW);
    let after = room.uploads();
    assert_eq!(
        ids.iter()
            .map(|id| state_of(&after, id))
            .collect::<Vec<_>>(),
        states.into_iter().map(Some).collect::<Vec<_>>(),
        "a discard removed a running or waiting one"
    );
    // The fourth (waiting) is cancelled: it never asks.
    cancel(&room, &ids[3]).unwrap();
    // The first (running) is cancelled: its answer posts nothing.
    cancel(&room, &ids[0]).unwrap();
    // The third starts in its place.
    wait_until("the third's request", || medias(&s, MAIN) == 3);
    let rows = obs.wait_uploads("two left", |u| u.len() == 2);
    assert_eq!(state_of(&rows, &ids[1]), Some(UploadState::Uploading));
    gates[0].open();
    gates[1].open();
    gates[2].open();
    obs.wait_uploads("all gone", <[UploadRow]>::is_empty);
    std::thread::sleep(WINDOW);
    assert_eq!(medias(&s, MAIN), 3, "the cancelled waiting one asked");
    assert_eq!(
        confirms(&s, MAIN).len(),
        2,
        "the cancelled running one posted"
    );
    assert_eq!(
        cancel(&room, &ids[0]),
        Err(FfiError::InvalidArgument {
            reason: "no upload of this room or thread has this id".into()
        })
    );
}

/// An upload outlives its handle: a handle opened later lists it at once;
/// one that fails with no handle open raises `UploadFailed` once and waits,
/// failed, for the next handle. Catches: uploads that end with the handle,
/// a late handle without the list, a missing or repeated notice.
#[test]
fn uploads_outlive_the_handle() {
    let s = setup("up-outlive");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, _obs) = open_main(&s);
    let gate = up.hold();
    let id = plain(&room, &host_file("o.txt", 10)).unwrap();
    s.mock.wait_request(|r| r.is("POST", &media_path(MAIN)));
    room.detach();
    let obs = RoomRec::new();
    let later = open(&s.account, MAIN, &obs).unwrap();
    assert_eq!(
        state_of(&later.uploads(), &id),
        Some(UploadState::Uploading),
        "listed when the handle is opened"
    );
    let first = obs.wait("the first list", |s| s.uploads.first().cloned());
    assert_eq!(state_of(&first, &id), Some(UploadState::Uploading));
    later.detach();
    // It fails with no handle open: one notice.
    up.confirm_fails
        .lock()
        .unwrap()
        .push_back(Reply::json(500, json!({"success": false})));
    gate.open();
    s.rec.wait("the notice", |seen| {
        seen.notices
            .iter()
            .any(|n| {
                *n == AccountNotice::UploadFailed {
                    rid: MAIN.into(),
                    tmid: None,
                }
            })
            .then_some(())
    });
    std::thread::sleep(WINDOW);
    let notices = s.rec.seen.lock().unwrap().notices.clone();
    assert_eq!(
        notices
            .iter()
            .filter(|n| matches!(n, AccountNotice::UploadFailed { .. }))
            .count(),
        1
    );
    let obs = RoomRec::new();
    let again = open(&s.account, MAIN, &obs).unwrap();
    assert!(failed_kind(&again.uploads(), &id).is_some());
}

/// A sign-out during an upload stops it: the step-1 answer that comes later
/// posts nothing, and the next sign-in starts with no uploads. Catches: an
/// upload that goes on with the old session.
#[test]
fn sign_out_stops_the_uploads() {
    let s = setup("up-signout");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, obs) = open_main(&s);
    let gate = up.hold();
    plain(&room, &host_file("s.txt", 10)).unwrap();
    s.mock.wait_request(|r| r.is("POST", &media_path(MAIN)));
    let a = s.account.clone();
    assert_eq!(call("logout", async move { a.logout(false).await }), Ok(()));
    obs.wait("closed", |seen| (!seen.closed.is_empty()).then_some(()));
    gate.open();
    std::thread::sleep(WINDOW);
    assert!(confirms(&s, MAIN).is_empty(), "posted after the sign-out");
    sign_in(&s.account, &s.rec);
    let obs = RoomRec::new();
    let again = open(&s.account, MAIN, &obs).unwrap();
    assert!(again.uploads().is_empty());
    assert!(
        obs.wait("the first list", |s| s.uploads.first().cloned())
            .is_empty()
    );
}

/// More than 50 unfinished uploads are refused `TooManyUploads`. Catches: an
/// unbounded list.
#[test]
fn fifty_unfinished_at_most() {
    let s = setup("up-fifty");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, obs) = open_main(&s);
    let path = host_file("f.txt", 10);
    for _ in 0..50 {
        up.media_fails
            .lock()
            .unwrap()
            .push_back(Reply::json(500, json!({"success": false})));
    }
    for _ in 0..50 {
        plain(&room, &path).unwrap();
    }
    assert_eq!(plain(&room, &path), refused(Refusal::TooManyUploads));
    let failed = |u: &[UploadRow]| {
        u.len() == 50
            && u.iter()
                .all(|r| matches!(r.state, UploadState::Failed { .. }))
    };
    Steps::new(50, || medias(&s, MAIN)).wait_until("fifty failed", || {
        obs.seen
            .lock()
            .unwrap()
            .uploads
            .last()
            .is_some_and(|u| failed(u))
    });
    let rows = obs.wait_uploads("the failed rows", failed);
    room.discard_upload(rows[0].id.clone());
    obs.wait_uploads("one discarded", |u| u.len() == 49);
    up.media_fails.lock().unwrap().clear();
    plain(&room, &path).unwrap();
}

/// `send_file` answers once the row is listed: right after each call,
/// `uploads()` of that handle holds its id (the first two held by the
/// server, the others waiting). Catches: an answer before the list is
/// published.
#[test]
fn send_file_answers_after_the_row_is_listed() {
    let s = setup("up-listed");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, _obs) = open_main(&s);
    let gates = [up.hold(), up.hold()];
    let path = host_file("l.txt", 10);
    for _ in 0..10 {
        let id = plain(&room, &path).unwrap();
        assert!(
            state_of(&room.uploads(), &id).is_some(),
            "not listed when send_file answered"
        );
    }
    for g in &gates {
        g.open();
    }
}

/// An end-to-end encrypted room refuses a file as it refuses a text, with
/// nothing registered. Catches: an upload that skips the encryption check.
#[test]
fn an_encrypted_room_refuses_a_file() {
    let s = setup_with("up-enc", |m| m.set_setting("E2E_Enable", json!(true)));
    Up::install(&s.mock, &[ENC]);
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    assert_eq!(room.snapshot().header.upload, UploadAvailability::Blocked);
    let p = host_file("e.txt", 5);
    assert_eq!(plain(&room, &p), Err(FfiError::EncryptionRequired));
    std::thread::sleep(WINDOW);
    assert_eq!(medias(&s, ENC), 0);
    assert!(room.uploads().is_empty());
}

/// A thread handle refuses a file whose parent is gone (`MessageGone`) and,
/// once threads are turned off, `ThreadsOff`; nothing registered. Catches:
/// an upload that skips the thread's checks.
#[test]
fn a_thread_handle_refuses_a_file_when_the_thread_cannot_take_it() {
    let (s, t) = thread_setup("up-thread-refused");
    let mut p = message(THREADS, "p1", T0 + 200_000, (BOB, "bob"), "parent");
    p["tcount"] = json!(1);
    p["tlm"] = json!(iso(T0 + 201_000));
    p["replies"] = json!([BOB]);
    let mut r = message(THREADS, "p1-r0", T0 + 201_000, (BOB, "bob"), "reply");
    r["tmid"] = json!("p1");
    let mut history = s.rooms.history.lock().unwrap();
    let h = history.entry(THREADS.to_owned()).or_default();
    h.push((T0 + 200_000, p));
    h.push((T0 + 201_000, r));
    drop(history);
    Up::install(&s.mock, &[THREADS]);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's first page", |t| row(t, "p1").is_some());
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the thread's first page", |t| row(t, "p1-r0").is_some());
    let file = host_file("t.txt", 10);
    // The parent is deleted (its fetch afterwards refused).
    t.message_reply.lock().unwrap().insert(
        "p1".into(),
        Reply::raw(403, "text/html", "<html>proxy</html>"),
    );
    s.mock.stream(
        "stream-notify-room",
        &format!("{THREADS}/deleteMessage"),
        json!([{"_id": "p1"}]),
    );
    obs.wait_timeline("the parent gone", |t| {
        t.thread.as_ref().is_some_and(|i| i.parent_error.is_some())
    });
    assert_eq!(plain(&th, &file), refused(Refusal::MessageGone));
    // Threads turned off on the server.
    s.mock.stream(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": "Threads_enabled", "value": false}]),
    );
    room_obs.wait_timeline("threads off", |t| !t.header.threads);
    assert_eq!(plain(&th, &file), refused(Refusal::ThreadsOff));
    std::thread::sleep(WINDOW);
    assert_eq!(medias(&s, THREADS), 0);
    assert!(th.uploads().is_empty() && room.uploads().is_empty());
}

/// Sixty `send_file` calls at once: exactly fifty are registered, the files
/// being looked at counted with the registered ones. Catches: checks in
/// flight not counted (more than fifty would be registered).
#[test]
fn checks_in_flight_count_toward_the_fifty() {
    let s = setup("up-sixty");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, _obs) = open_main(&s);
    let gates = [up.hold(), up.hold()];
    let p = host_file("s.txt", 5);
    let threads: Vec<_> = (0..60)
        .map(|_| {
            let room = room.clone();
            let p = p.clone();
            std::thread::spawn(move || plain(&room, &p))
        })
        .collect();
    let results: Vec<_> = threads.into_iter().map(join_within).collect();
    let ok = results.iter().filter(|r| r.is_ok()).count();
    let too_many = results
        .iter()
        .filter(|r| **r == refused(Refusal::TooManyUploads))
        .count();
    for g in &gates {
        g.open();
    }
    assert_eq!((ok, too_many), (50, 10));
}

/// A failure while a handle of the room is open raises no notice: the row
/// shows it. Catches: a notice raised for every failure.
#[test]
fn no_notice_while_a_handle_is_open() {
    let s = setup("up-notice");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, obs) = open_main(&s);
    up.media_fails
        .lock()
        .unwrap()
        .push_back(Reply::json(500, json!({"success": false})));
    let id = plain(&room, &host_file("n.txt", 5)).unwrap();
    obs.wait_uploads("failed", |u| failed_kind(u, &id).is_some());
    std::thread::sleep(WINDOW);
    let notices = s.rec.seen.lock().unwrap().notices.clone();
    assert!(
        !notices
            .iter()
            .any(|n| matches!(n, AccountNotice::UploadFailed { .. })),
        "{notices:?}"
    );
}

/// `retry_upload` runs the room checks of `send_file`: a room that became
/// read-only refuses it, the row then says that refusal (not the old
/// failure), no notice is raised and nothing is sent. Catches: a retry
/// without the room checks; a refused retry that leaves the row's old
/// failure (`Server`).
#[test]
fn a_retry_in_a_room_that_became_read_only_is_refused() {
    let s = setup("up-retry-ro");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, obs) = open_main(&s);
    up.media_fails
        .lock()
        .unwrap()
        .push_back(Reply::json(500, json!({"success": false})));
    let id = plain(&room, &host_file("r.txt", 5)).unwrap();
    obs.wait_uploads("failed", |u| failed_kind(u, &id).is_some());
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", room_event(MAIN, json!({"ro": true}))]),
    );
    obs.wait_timeline("read-only", |t| {
        t.header.upload == UploadAvailability::Blocked
    });
    assert_eq!(failed_kind(&room.uploads(), &id), Some(ErrorKind::Server));
    assert_eq!(
        retry_up(&room, &id),
        Err(FfiError::Refused {
            refusal: Refusal::RoomNotWritable
        })
    );
    // Answered after the state that shows it was published.
    assert_eq!(
        failed_kind(&room.uploads(), &id),
        Some(ErrorKind::Refused {
            refusal: Refusal::RoomNotWritable
        })
    );
    std::thread::sleep(WINDOW);
    assert_eq!(medias(&s, MAIN), 1);
    let notices = s.rec.seen.lock().unwrap().notices.clone();
    assert!(
        !notices
            .iter()
            .any(|n| matches!(n, AccountNotice::UploadFailed { .. })),
        "{notices:?}"
    );
}

/// A thread's failed upload retried after threads were turned off: the
/// retry is refused `ThreadsOff`, the thread's row says that refusal (not
/// the old failure) once the answer is there, and nothing is sent. Catches:
/// a refused retry in a thread that leaves the row's old failure (`Server`).
#[test]
fn a_retry_in_a_thread_turned_off_is_refused_and_said_on_the_row() {
    let (s, _t) = thread_setup("up-retry-thread-off");
    let mut p = message(THREADS, "p1", T0 + 200_000, (BOB, "bob"), "parent");
    p["tcount"] = json!(1);
    p["tlm"] = json!(iso(T0 + 201_000));
    p["replies"] = json!([BOB]);
    let mut r = message(THREADS, "p1-r0", T0 + 201_000, (BOB, "bob"), "reply");
    r["tmid"] = json!("p1");
    let mut history = s.rooms.history.lock().unwrap();
    let h = history.entry(THREADS.to_owned()).or_default();
    h.push((T0 + 200_000, p));
    h.push((T0 + 201_000, r));
    drop(history);
    let up = Up::install(&s.mock, &[THREADS]);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's first page", |t| row(t, "p1").is_some());
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the thread's first page", |t| row(t, "p1-r0").is_some());
    up.media_fails
        .lock()
        .unwrap()
        .push_back(Reply::json(500, json!({"success": false})));
    let id = plain(&th, &host_file("t.txt", 10)).unwrap();
    obs.wait_uploads("failed", |u| failed_kind(u, &id).is_some());
    assert_eq!(failed_kind(&th.uploads(), &id), Some(ErrorKind::Server));
    s.mock.stream(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": "Threads_enabled", "value": false}]),
    );
    room_obs.wait_timeline("threads off", |t| !t.header.threads);
    assert_eq!(
        retry_up(&th, &id),
        Err(FfiError::Refused {
            refusal: Refusal::ThreadsOff
        })
    );
    // Answered after the state that shows it was published.
    assert_eq!(
        failed_kind(&th.uploads(), &id),
        Some(ErrorKind::Refused {
            refusal: Refusal::ThreadsOff
        })
    );
    std::thread::sleep(WINDOW);
    assert_eq!(medias(&s, THREADS), 1);
    assert!(room.uploads().is_empty());
}

/// `cancel_upload` on a failed row removes it, as `discard_upload` does.
/// Catches: a cancel that refuses or keeps a failed row.
#[test]
fn cancel_removes_a_failed_upload() {
    let s = setup("up-cancel-failed");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, obs) = open_main(&s);
    up.media_fails
        .lock()
        .unwrap()
        .push_back(Reply::json(500, json!({"success": false})));
    let id = plain(&room, &host_file("c.txt", 5)).unwrap();
    obs.wait_uploads("failed", |u| failed_kind(u, &id).is_some());
    assert_eq!(cancel(&room, &id), Ok(()));
    assert!(state_of(&room.uploads(), &id).is_none());
    assert!(cancel(&room, &id).is_err());
}

/// A waiting upload is checked again when its turn comes: the room became
/// end-to-end encrypted (and, separately, uploads were turned off) while it
/// waited behind two running ones; once those end, its row is `Failed` with
/// that kind and it never reaches the server. Catches: a start without the
/// room checks (the file would go up in plain text).
#[test]
fn a_waiting_upload_is_checked_again_at_its_start() {
    for encrypted in [true, false] {
        let s = setup_with(
            if encrypted {
                "up-wait-enc"
            } else {
                "up-wait-off"
            },
            |m| m.set_setting("E2E_Enable", json!(true)),
        );
        let up = Up::install(&s.mock, &[MAIN]);
        let (room, obs) = open_main(&s);
        obs.wait_timeline("the first page", first_page);
        let gates = [up.hold(), up.hold()];
        let path = host_file("w.txt", 10);
        let ids: Vec<String> = (0..3).map(|_| plain(&room, &path).unwrap()).collect();
        wait_until("two requests", || medias(&s, MAIN) == 2);
        if encrypted {
            s.mock.stream(
                "stream-notify-user",
                &format!("{UID}/rooms-changed"),
                json!(["updated", room_event(MAIN, json!({"encrypted": true}))]),
            );
            obs.wait_timeline("encrypted", |t| {
                matches!(t.header.send, SendAvailability::EncryptionRequired { .. })
            });
        } else {
            s.mock.stream(
                "stream-notify-all",
                "public-settings-changed",
                json!(["updated", {"_id": "FileUpload_Enabled", "value": false}]),
            );
            obs.wait_timeline("uploads off", |t| {
                t.header.upload == UploadAvailability::Off
            });
        }
        assert_eq!(
            state_of(&room.uploads(), &ids[2]),
            Some(UploadState::Waiting)
        );
        for g in &gates {
            g.open();
        }
        let expected = if encrypted {
            ErrorKind::EncryptionRequired
        } else {
            ErrorKind::Refused {
                refusal: Refusal::UploadsOff,
            }
        };
        let rows = obs.wait_uploads("the third failed", |u| failed_kind(u, &ids[2]).is_some());
        assert_eq!(failed_kind(&rows, &ids[2]), Some(expected), "{encrypted}");
        std::thread::sleep(WINDOW);
        assert_eq!(medias(&s, MAIN), 2, "the third was sent");
    }
}

/// The uploads of a room the account no longer has stop and go: the
/// running ones are aborted (their answers post nothing), the waiting ones
/// never start, the closed handle's list is empty, and they no longer count
/// toward the fifty. Catches: uploads of a gone room kept, started, or
/// counted.
#[test]
fn uploads_of_a_room_that_went_stop() {
    let s = setup("up-gone");
    let up = Up::install(&s.mock, &[QUIET, MAIN]);
    let quiet_obs = RoomRec::new();
    let quiet = open(&s.account, QUIET, &quiet_obs).unwrap();
    let (main_room, _main_obs) = open_main(&s);
    let gates = [up.hold(), up.hold()];
    let path = host_file("g.txt", 10);
    for _ in 0..50 {
        plain(&quiet, &path).unwrap();
    }
    wait_until("two requests", || medias(&s, QUIET) == 2);
    assert_eq!(plain(&main_room, &path), refused(Refusal::TooManyUploads));
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["removed", sub_event(QUIET)]),
    );
    quiet_obs.wait("on_closed", |s| s.closed.first().copied());
    assert_eq!(quiet_obs.closed(), [RoomClosedReason::Gone]);
    assert!(quiet.uploads().is_empty());
    // No longer counted: a file of another room is taken and runs.
    let id = plain(&main_room, &path).unwrap();
    // `uploads()` holds the row once `send_file` answered, so "gone" means
    // posted.
    wait_until("the row gone", || {
        state_of(&main_room.uploads(), &id).is_none()
    });
    assert_eq!(medias(&s, MAIN), 1);
    for g in &gates {
        g.open();
    }
    std::thread::sleep(WINDOW);
    assert_eq!(
        medias(&s, QUIET),
        2,
        "a waiting upload of the gone room started"
    );
    assert!(confirms(&s, QUIET).is_empty(), "an aborted upload posted");
}

/// The file is looked at again before an upload starts: a path that became
/// a FIFO or a directory before a retry fails the row `InvalidArgument` at
/// once (never an open that waits) and frees its running slot. Catches: an
/// open before the look (the row would hang `Uploading` on a FIFO).
#[cfg(unix)]
#[test]
fn a_file_replaced_by_a_fifo_or_a_directory_fails_at_its_start() {
    let s = setup("up-fifo");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, obs) = open_main(&s);
    for fifo in [true, false] {
        let p = host_file(if fifo { "fifo.txt" } else { "dir.txt" }, 5);
        up.media_fails
            .lock()
            .unwrap()
            .push_back(Reply::json(500, json!({"success": false})));
        let id = plain(&room, &p).unwrap();
        obs.wait_uploads("failed", |u| failed_kind(u, &id).is_some());
        std::fs::remove_file(&p).unwrap();
        if fifo {
            let made = std::process::Command::new("mkfifo")
                .arg(&p)
                .status()
                .unwrap();
            assert!(made.success());
        } else {
            std::fs::create_dir(&p).unwrap();
        }
        let medias_before = medias(&s, MAIN);
        retry_up(&room, &id).unwrap();
        obs.wait_uploads("failed again", |u| {
            failed_kind(u, &id) == Some(ErrorKind::InvalidArgument)
        });
        assert_eq!(medias(&s, MAIN), medias_before, "{fifo}");
        room.discard_upload(id.clone());
        obs.wait_uploads("discarded", |u| state_of(u, &id).is_none());
    }
    // Both slots are free: two files run at once.
    let gates = [up.hold(), up.hold()];
    let ok = host_file("ok.txt", 5);
    let before = medias(&s, MAIN);
    plain(&room, &ok).unwrap();
    plain(&room, &ok).unwrap();
    wait_until("two requests", || medias(&s, MAIN) == before + 2);
    for g in &gates {
        g.open();
    }
}

fn summary(s: &Setup) -> UploadsSummary {
    s.account.uploads_summary()
}

/// Waits for the published count of the account's uploads; the summary says
/// the same by then.
fn wait_active(s: &Setup, n: u32) {
    wait_until("the count of the uploads", || {
        s.account.state().uploads_active == n
    });
    assert_eq!(summary(s).active, n);
}

fn cancel_uploads(s: &Setup) -> Result<(), FfiError> {
    let a = s.account.clone();
    call("cancel_uploads", async move { a.cancel_uploads().await })
}

fn suspend(s: &Setup) {
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    assert_eq!(s.account.state().phase, AccountPhase::Suspended);
}

/// `uploads_active` and `uploads_summary` through every end: posted, failed,
/// a refused and an accepted retry, cancelled while running and while
/// waiting, a room that went, a sign-out, a removed server. The count is there
/// when `send_file` answers; the last failure names its place; a sign-out
/// forgets it and keeps the number of failures. Catches: an end that leaves
/// the count above 0 (a host would keep the phone awake), a state published
/// before the summary, a cancel counted as a failure.
#[test]
fn the_uploads_summary_follows_every_end() {
    let s = setup("up-summary");
    let up = Up::install(&s.mock, &[MAIN, QUIET]);
    let (room, obs) = open_main(&s);
    let quiet_obs = RoomRec::new();
    let quiet = open(&s.account, QUIET, &quiet_obs).unwrap();
    let path = host_file("n.txt", 100);
    assert_eq!(summary(&s), UploadsSummary::default());

    // Posted.
    let gate = up.hold();
    plain(&room, &path).unwrap();
    assert_eq!(s.account.state().uploads_active, 1);
    wait_until("the bytes on the wire counted", || {
        let u = summary(&s);
        (u.active, u.sent, u.total) == (1, 100, 100)
    });
    gate.open();
    wait_active(&s, 0);
    let u = summary(&s);
    assert_eq!((u.sent, u.total, u.failures), (0, 0, 0));

    // Failed, then posted by a retry.
    let error = || Reply::json(500, json!({"success": false}));
    up.media_fails.lock().unwrap().push_back(error());
    let id = plain(&room, &path).unwrap();
    obs.wait_uploads("failed", |u| failed_kind(u, &id).is_some());
    let u = summary(&s);
    assert_eq!((u.active, u.total, u.failures), (0, 0, 1));
    let place = FailedUpload {
        rid: MAIN.into(),
        tmid: None,
    };
    assert_eq!(u.last_failure, Some(place));
    let gate = up.hold();
    assert_eq!(retry_up(&room, &id), Ok(()));
    assert_eq!(s.account.state().uploads_active, 1);
    gate.open();
    wait_active(&s, 0);
    assert_eq!(summary(&s).failures, 1);

    // Two running and one waiting: the waiting one cancelled, then a running
    // one.
    let gates = [up.hold(), up.hold()];
    let mut at_main = medias(&s, MAIN);
    let a = plain(&room, &path).unwrap();
    let b = plain(&room, &path).unwrap();
    let c = plain(&room, &path).unwrap();
    assert_eq!(s.account.state().uploads_active, 3);
    // Here and below: a gate is taken before its upload is stopped, so that
    // none is left, open, for a later one.
    at_main += 2;
    wait_until("both at the server", || medias(&s, MAIN) == at_main);
    assert_eq!(summary(&s).total, 300);
    assert_eq!(cancel(&room, &c), Ok(()));
    assert_eq!(s.account.state().uploads_active, 2);
    assert_eq!(cancel(&room, &a), Ok(()));
    assert_eq!(s.account.state().uploads_active, 1);
    assert_eq!(cancel(&room, &b), Ok(()));
    assert_eq!(s.account.state().uploads_active, 0);
    assert_eq!(summary(&s).total, 0);
    gates.iter().for_each(Gate::open);

    // Its room went.
    let gate = up.hold();
    plain(&quiet, &path).unwrap();
    assert_eq!(s.account.state().uploads_active, 1);
    wait_until("it at the server", || medias(&s, QUIET) == 1);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["removed", sub_event(QUIET)]),
    );
    wait_active(&s, 0);
    gate.open();
    assert_eq!(summary(&s).failures, 1, "a cancel or a gone room counted");

    // Signed out.
    let gate = up.hold();
    plain(&room, &path).unwrap();
    assert_eq!(s.account.state().uploads_active, 1);
    wait_until("it at the server", || medias(&s, MAIN) == at_main + 1);
    let a = s.account.clone();
    assert_eq!(call("logout", async move { a.logout(false).await }), Ok(()));
    assert_eq!(s.account.state().uploads_active, 0);
    let u = summary(&s);
    assert_eq!((u.active, u.sent, u.total), (0, 0, 0));
    assert_eq!((u.failures, u.last_failure), (1, None));
    gate.open();

    // The server removed.
    sign_in(&s.account, &s.rec);
    let (room, _obs) = open_main(&s);
    let gate = up.hold();
    plain(&room, &path).unwrap();
    assert_eq!(s.account.state().uploads_active, 1);
    let (rk, sid) = (s.rk.clone(), s.account.server_id());
    assert_eq!(
        call("remove_server", async move { rk.remove_server(sid).await }),
        Ok(())
    );
    assert_eq!(s.account.state().uploads_active, 0);
    assert_eq!(summary(&s).active, 0);
    gate.open();
}

/// `cancel_uploads` stops the running and the waiting uploads of every room
/// in one step: no waiting one starts in the place of a stopped one, nothing
/// is posted, the failed one stays and can be sent again; called with
/// nothing to stop it is `Ok`. The lists and the state show it when it
/// answers. Catches: a cancel one by one (the third would start).
#[test]
fn cancel_uploads_ends_only_the_unfinished() {
    let s = setup("up-cancel-all");
    let up = Up::install(&s.mock, &[MAIN, QUIET]);
    let (room, obs) = open_main(&s);
    let quiet = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    let path = host_file("n.txt", 100);
    assert_eq!(cancel_uploads(&s), Ok(()));
    up.media_fails
        .lock()
        .unwrap()
        .push_back(Reply::json(500, json!({"success": false})));
    let failed = plain(&room, &path).unwrap();
    obs.wait_uploads("failed", |u| failed_kind(u, &failed).is_some());
    let gates = [up.hold(), up.hold()];
    plain(&room, &path).unwrap();
    plain(&quiet, &path).unwrap();
    plain(&room, &path).unwrap();
    plain(&quiet, &path).unwrap();
    wait_until("two at the server", || {
        medias(&s, MAIN) + medias(&s, QUIET) == 3
    });
    assert_eq!(s.account.state().uploads_active, 4);
    assert_eq!(cancel_uploads(&s), Ok(()));
    assert_eq!(s.account.state().uploads_active, 0);
    assert_eq!(summary(&s).failures, 1);
    let rows = room.uploads();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(failed_kind(&rows, &failed), Some(ErrorKind::Server));
    assert!(quiet.uploads().is_empty());
    gates.iter().for_each(Gate::open);
    std::thread::sleep(WINDOW);
    assert_eq!(medias(&s, MAIN) + medias(&s, QUIET), 3, "a waiting started");
    assert!(confirms(&s, MAIN).is_empty() && confirms(&s, QUIET).is_empty());
    assert_eq!(retry_up(&room, &failed), Ok(()));
    wait_active(&s, 0);
    assert_eq!(confirms(&s, MAIN).len(), 1);
}

/// `cancel_uploads` beside `send_file`s and a retry from other threads:
/// whichever comes first, every file is either gone or posted once, no row
/// is left unfinished and the count ends at 0.
#[test]
fn cancel_uploads_beside_sends_and_a_retry_leaves_nothing_active() {
    let s = setup("up-cancel-race");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, obs) = open_main(&s);
    let path = host_file("n.txt", 100);
    up.media_fails
        .lock()
        .unwrap()
        .push_back(Reply::json(500, json!({"success": false})));
    let send = move |room: &Arc<Room>, n: usize| {
        let options = FileOptions {
            text: Some(format!("file {n}")),
            ..Default::default()
        };
        send_file(room, file(&path, "notes.txt"), options)
    };
    let failed = send(&room, 8).unwrap();
    obs.wait_uploads("failed", |u| failed_kind(u, &failed).is_some());
    let mut threads: Vec<_> = (0..8)
        .map(|n| {
            let (room, send) = (room.clone(), send.clone());
            std::thread::spawn(move || send(&room, n).map(|_| ()))
        })
        .collect();
    let (r, id) = (room.clone(), failed.clone());
    threads.push(std::thread::spawn(move || retry_up(&r, &id)));
    for _ in 0..4 {
        assert_eq!(cancel_uploads(&s), Ok(()));
    }
    for t in threads {
        assert_eq!(join_within(t), Ok(()));
    }
    wait_active(&s, 0);
    let left = room.uploads();
    assert!(left.iter().all(|u| u.id == failed), "{left:?}");
    let mut posted: Vec<String> = confirms(&s, MAIN)
        .iter()
        .map(|c| c.json()["msg"].as_str().unwrap().to_owned())
        .collect();
    let all = posted.len();
    posted.sort();
    posted.dedup();
    assert_eq!(posted.len(), all, "a file posted twice");
    assert_eq!(summary(&s).failures, 1);
}

/// Plain uploads, running and waiting, finish while the app is suspended:
/// no session is opened for them and the account stays `Suspended`; the
/// published count reaches 0 there.
#[test]
fn plain_uploads_finish_while_suspended() {
    let s = setup("up-away");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, _obs) = open_main(&s);
    let path = host_file("n.txt", 100);
    let gates = [up.hold(), up.hold()];
    for _ in 0..4 {
        plain(&room, &path).unwrap();
    }
    wait_until("two at the server", || medias(&s, MAIN) == 2);
    suspend(&s);
    let connections = s.mock.ddp_connections();
    assert_eq!(s.account.state().uploads_active, 4);
    gates.iter().for_each(Gate::open);
    wait_active(&s, 0);
    assert!(room.uploads().is_empty());
    assert_eq!(confirms(&s, MAIN).len(), 4);
    assert_eq!(s.account.state().phase, AccountPhase::Suspended);
    assert_eq!(s.mock.ddp_connections(), connections, "a session started");
}

/// A room that begins to encrypt while the app is suspended, unseen by the
/// account, gets no file sent as it is, where the server allows readable
/// messages too; one that stays plain gets it. The room is read once per file,
/// and with a live session not at all. Seen red without the read.
#[test]
fn a_room_that_encrypts_during_a_suspension_gets_no_plain_file() {
    let s = setup("up-away-encrypts");
    s.mock.set_setting("E2E_Enable", json!(true));
    s.mock
        .set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    let up = Up::install(&s.mock, &[MAIN, QUIET]);
    let reads = |rid: &str| {
        let all = s.mock.requests_to("GET", "/api/v1/rooms.info");
        all.iter()
            .filter(|r| r.query_param("roomId").as_deref() == Some(rid))
            .count()
    };
    let (room, obs) = open_main(&s);
    let quiet = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    let path = host_file("n.txt", 100);
    plain(&room, &path).unwrap();
    wait_active(&s, 0);
    assert_eq!((confirms(&s, MAIN).len(), reads(MAIN)), (1, 0));
    let gates = [up.hold(), up.hold()];
    let options = FileOptions {
        text: Some("hedgewick text".into()),
        ..Default::default()
    };
    let id = send_file(&room, file(&path, "n.txt"), options).unwrap();
    plain(&quiet, &path).unwrap();
    wait_until("both at the server", || {
        medias(&s, MAIN) + medias(&s, QUIET) == 3
    });
    suspend(&s);
    s.mock.route_fn("GET", "/api/v1/rooms.info", |r| {
        let rid = r.query_param("roomId").unwrap();
        let encrypted = rid == MAIN;
        Reply::json(
            200,
            json!({"room": {"_id": rid, "t": "c", "encrypted": encrypted}, "success": true}),
        )
    });
    gates.iter().for_each(Gate::open);
    wait_active(&s, 0);
    let changed = ErrorKind::Refused {
        refusal: Refusal::EncryptionChanged,
    };
    obs.wait_uploads("failed", |u| failed_kind(u, &id) == Some(changed.clone()));
    assert_eq!((confirms(&s, MAIN).len(), reads(MAIN)), (1, 1));
    assert_eq!((confirms(&s, QUIET).len(), reads(QUIET)), (1, 1));
    let sent = s.mock.requests();
    assert!(sent.iter().all(|r| !r.body.contains("hedgewick")));
}

/// `rooms.info` of a server that limits it: `Some` is refused naming that many
/// milliseconds, else the room is encrypted or not, or cannot be read.
#[derive(Clone, Copy)]
enum Says {
    Limited(i64),
    Encrypted(bool),
    Broken,
}

/// Answers `rooms.info` by what `says` holds for the room.
fn room_says(s: &Setup, says: impl Fn(&str) -> Says + Send + Sync + 'static) {
    s.mock.route_fn("GET", "/api/v1/rooms.info", move |r| {
        let rid = r.query_param("roomId").unwrap();
        match says(&rid) {
            Says::Limited(ms) => Reply::rate_limited(ms),
            Says::Encrypted(e) => Reply::json(
                200,
                json!({"room": {"_id": rid, "t": "c", "encrypted": e}, "success": true}),
            ),
            Says::Broken => Reply::json(500, json!({"success": false, "error": "broken"})),
        }
    });
}

/// `rooms.info` requests so far.
fn reads(s: &Setup) -> usize {
    s.mock.requests_to("GET", "/api/v1/rooms.info").len()
}

/// The connection is gone and stays so.
fn cut(s: &Setup) {
    s.mock.refuse_websocket(true);
    s.mock.kill();
    wait_until("the connection gone", || {
        s.account.state().connection != Connection::Online
    });
}

/// A file that waits while the account loses its session (suspended, or the
/// connection gone) gets its turn by the room as the server has it then: of
/// one that is encrypted by now, or cannot be read, neither bytes nor name
/// leave the device, at a retry neither. A room that could not be read sends
/// it at a retry once it is plain there. Seen red without the question before
/// the file.
#[test]
fn a_waiting_file_starts_by_the_room_of_the_server_without_a_session() {
    for (suspended, encrypts) in [(true, true), (true, false), (false, true), (false, false)] {
        let s = setup(&format!("up-late-{suspended}-{encrypts}"));
        s.mock.set_setting("E2E_Enable", json!(true));
        s.mock
            .set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
        let up = Up::install(&s.mock, &[MAIN, QUIET]);
        let (room, obs) = open_main(&s);
        let quiet = open(&s.account, QUIET, &RoomRec::new()).unwrap();
        let path = host_file("n.txt", 100);
        let gates = [up.hold(), up.hold()];
        for _ in &gates {
            plain(&quiet, &path).unwrap();
        }
        wait_until("two at the server", || medias(&s, QUIET) == 2);
        let secret = host_file("hedgewick.txt", 100);
        std::fs::write(&secret, "hedgewick bytes").unwrap();
        let id = send_file(
            &room,
            file(&secret, "hedgewick.txt"),
            FileOptions::default(),
        )
        .unwrap();
        let (first, kind) = if encrypts {
            let refusal = Refusal::EncryptionChanged;
            (Says::Encrypted(true), ErrorKind::Refused { refusal })
        } else {
            (Says::Broken, ErrorKind::Server)
        };
        let main = Arc::new(Mutex::new(first));
        let says = main.clone();
        room_says(&s, move |rid| match rid {
            MAIN => *says.lock().unwrap(),
            _ => Says::Encrypted(false),
        });
        if suspended {
            suspend(&s);
        } else {
            cut(&s);
        }
        gates.iter().for_each(Gate::open);
        let nothing_left = || {
            assert_eq!(medias(&s, MAIN), 0);
            let sent = s.mock.requests();
            assert!(sent.iter().all(|r| !r.body.contains("hedgewick")));
        };
        obs.wait_uploads("refused", |u| failed_kind(u, &id) == Some(kind.clone()));
        nothing_left();
        // The count of failures is there before the row says so.
        let before = summary(&s).failures;
        retry_up(&room, &id).unwrap();
        wait_until("failed again", || {
            summary(&s).failures == before + 1
                && failed_kind(&room.uploads(), &id).as_ref() == Some(&kind)
        });
        nothing_left();
        if !encrypts {
            *main.lock().unwrap() = Says::Encrypted(false);
            retry_up(&room, &id).unwrap();
            wait_active(&s, 0);
            wait_until("sent", || room.uploads().is_empty());
            assert_eq!((medias(&s, MAIN), confirms(&s, MAIN).len()), (1, 1));
        }
        wait_until("the others sent", || confirms(&s, QUIET).len() == 2);
    }
}

/// The server allows ten reads of a room at a time and names when the next
/// may come: every file goes all the same, two of them at the server when the
/// app is suspended, also where others used most of the reads. The question
/// before a file costs at most one read per file started together (two) beside
/// the one before each confirm. Seen red without the kept word (the reads) and
/// without the wait (files fail).
#[test]
fn the_servers_limit_of_reads_fails_no_file() {
    for (files, used) in [(6, 0), (8, 0), (10, 0), (10, 8)] {
        let case = format!("{files} files, {used} used");
        let s = setup(&format!("up-limit-{files}-{used}"));
        let up = Up::install(&s.mock, &[MAIN]);
        let (room, _obs) = open_main(&s);
        let path = host_file("n.txt", 100);
        let gates = [up.hold(), up.hold()];
        for _ in 0..files {
            plain(&room, &path).unwrap();
        }
        wait_until("two at the server", || medias(&s, MAIN) == 2);
        suspend(&s);
        // The reads allowed so far, those refused, and until when.
        let window = Arc::new(Mutex::new((used, 0, None::<Instant>)));
        let w = window.clone();
        room_says(&s, move |_| {
            const NEXT: Duration = Duration::from_millis(200);
            let mut w = w.lock().unwrap();
            if w.2.is_some_and(|t| t <= Instant::now()) {
                (w.0, w.2) = (0, None);
            }
            if w.0 < 10 {
                w.0 += 1;
                return Says::Encrypted(false);
            }
            w.1 += 1;
            let next = *w.2.get_or_insert_with(|| Instant::now() + NEXT);
            let left = next.saturating_duration_since(Instant::now());
            Says::Limited(i64::try_from(left.as_millis()).unwrap())
        });
        let start = Instant::now();
        gates.iter().for_each(Gate::open);
        wait_active(&s, 0);
        assert!(room.uploads().is_empty(), "{case}: {:?}", room.uploads());
        assert_eq!(confirms(&s, MAIN).len(), files, "{case}");
        let refused = window.lock().unwrap().1;
        assert!(used == 0 || refused > 0, "{case}: nothing was limited");
        // A kept word serves for 10 s: on a machine slower than that there
        // are more reads.
        if start.elapsed() < Duration::from_secs(10) {
            let n = reads(&s) - refused;
            assert!((files..=files + 2).contains(&n), "{case}: {n} reads");
        }
    }
}

/// A file whose question waits for the server's limit ends as one that waits
/// for the answer: cancelled, all cancelled, signed out, its room left; the
/// room is read no more and nothing of the file leaves. Seen red with a task
/// that outlives its row.
#[test]
fn a_file_waiting_for_the_limit_ends_with_its_row() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum End {
        Cancel,
        CancelAll,
        SignOut,
        Leave,
    }
    for end in [End::Cancel, End::CancelAll, End::SignOut, End::Leave] {
        let s = setup(&format!("up-limit-{end:?}"));
        let _up = Up::install(&s.mock, &[MAIN]);
        let (room, obs) = open_main(&s);
        room_says(&s, |_| Says::Limited(100));
        if end == End::Leave {
            // Connected again without the stream that brings the rooms.
            s.mock
                .refuse_subs(|f| f["params"][0] == format!("{UID}/rooms-changed"));
            let before = s.mock.ddp_connections();
            s.mock.kill();
            wait_until("connected again", || {
                s.mock.ddp_connections() > before
                    && s.account.state().connection == Connection::Online
            });
        } else {
            suspend(&s);
        }
        let id = plain(&room, &host_file("n.txt", 100)).unwrap();
        wait_until("it waits", || reads(&s) >= 2);
        assert_eq!(state_of(&room.uploads(), &id), Some(UploadState::Uploading));
        match end {
            End::Cancel => assert_eq!(cancel(&room, &id), Ok(())),
            End::CancelAll => assert_eq!(cancel_uploads(&s), Ok(())),
            End::SignOut => {
                let a = s.account.clone();
                call("logout", async move { a.logout(false).await }).unwrap();
            }
            End::Leave => {
                s.mock.stream(
                    "stream-notify-user",
                    &format!("{UID}/subscriptions-changed"),
                    json!(["removed", sub_event(MAIN)]),
                );
                obs.wait("on_closed", |s| s.closed.first().copied());
            }
        }
        assert!(room.uploads().is_empty(), "{end:?}");
        // One may have been on its way; a task that goes on would read again
        // after 0.2 and 0.6 s.
        let before = reads(&s);
        std::thread::sleep(5 * WINDOW);
        assert!(reads(&s) <= before + 1, "{end:?}: still reading");
        assert_eq!(medias(&s, MAIN), 0, "{end:?}");
        assert_eq!(summary(&s).active, 0, "{end:?}");
    }
}

/// A file whose question waits for the server's limit goes on once the account
/// is live again, before it leaves and before its confirm, and the room is not
/// read again. Seen red with a wait that asks nobody.
#[test]
fn a_file_waiting_for_the_limit_goes_on_with_the_session() {
    for confirm in [false, true] {
        let s = setup(&format!("up-limit-live-{confirm}"));
        let up = Up::install(&s.mock, &[MAIN]);
        let (room, _obs) = open_main(&s);
        room_says(&s, |_| Says::Limited(50_000));
        let path = host_file("n.txt", 100);
        if confirm {
            let gate = up.hold();
            plain(&room, &path).unwrap();
            wait_until("at the server", || medias(&s, MAIN) == 1);
            suspend(&s);
            gate.open();
        } else {
            suspend(&s);
            plain(&room, &path).unwrap();
        }
        wait_until("it waits", || reads(&s) == 1);
        assert_eq!(medias(&s, MAIN), usize::from(confirm));
        s.rk.resume();
        wait_until("sent", || confirms(&s, MAIN).len() == 1);
        wait_active(&s, 0);
        assert!(room.uploads().is_empty(), "{:?}", room.uploads());
        assert_eq!((medias(&s, MAIN), reads(&s)), (1, 1), "{confirm}");
    }
}

/// A file whose question waits for the server's limit fails once an event says
/// that its room is encrypted, and the room is not read again. Seen red with a
/// wait that asks nobody.
#[test]
fn a_file_waiting_for_the_limit_fails_once_its_room_encrypts() {
    let s = setup("up-limit-encrypts");
    s.mock.set_setting("E2E_Enable", json!(true));
    s.mock
        .set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
    let _up = Up::install(&s.mock, &[MAIN]);
    let (room, obs) = open_main(&s);
    room_says(&s, |_| Says::Limited(50_000));
    // Connected again, the rooms' stream back, without that of the
    // subscriptions.
    s.mock
        .refuse_subs(|f| f["params"][0] == format!("{UID}/subscriptions-changed"));
    let before = s.mock.ddp_connections();
    s.mock.kill();
    s.mock.wait_ddp(|n, f| {
        n >= before && f["msg"] == "sub" && f["params"][0] == format!("{UID}/rooms-changed")
    });
    wait_until("connected again", || {
        s.account.state().connection == Connection::Online
    });
    let id = plain(&room, &host_file("n.txt", 100)).unwrap();
    wait_until("it waits", || reads(&s) == 1);
    assert_eq!(state_of(&room.uploads(), &id), Some(UploadState::Uploading));
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", room_event(MAIN, json!({"encrypted": true}))]),
    );
    obs.wait_uploads("refused", |u| {
        failed_kind(u, &id) == Some(ErrorKind::EncryptionRequired)
    });
    assert_eq!((medias(&s, MAIN), reads(&s)), (0, 1));
}

/// An answer about a room that comes after one asked for later goes by the
/// stricter of the two: of two files at the server when the app is suspended,
/// the first read's answer comes after the second's, and its file is not
/// confirmed, whichever of the two says "encrypted". Seen red with either
/// answer alone.
#[test]
fn an_older_answer_about_a_room_confirms_no_file() {
    for later_encrypted in [true, false] {
        let s = setup(&format!("up-older-answer-{later_encrypted}"));
        s.mock.set_setting("E2E_Enable", json!(true));
        s.mock
            .set_setting("E2E_Allow_Unencrypted_Messages", json!(true));
        let up = Up::install(&s.mock, &[MAIN]);
        let (room, _obs) = open_main(&s);
        let path = host_file("n.txt", 100);
        let gates = [up.hold(), up.hold()];
        let ids = gates.each_ref().map(|_| plain(&room, &path).unwrap());
        wait_until("two at the server", || medias(&s, MAIN) == 2);
        suspend(&s);
        let first = Gate::new();
        let (held, n) = (first.clone(), AtomicUsize::new(0));
        s.mock.route_fn("GET", "/api/v1/rooms.info", move |_| {
            let later = n.fetch_add(1, Ordering::SeqCst) > 0;
            let encrypted = later == later_encrypted;
            let reply = Reply::json(
                200,
                json!({"room": {"_id": MAIN, "t": "c", "encrypted": encrypted}, "success": true}),
            );
            if later { reply } else { reply.held(&held) }
        });
        let changed = Some(ErrorKind::Refused {
            refusal: Refusal::EncryptionChanged,
        });
        let failed = || {
            let rows = room.uploads();
            ids.iter()
                .filter(|id| failed_kind(&rows, id) == changed)
                .count()
        };
        // The later answer refuses its file or has it confirmed.
        let (refused, confirmed) = if later_encrypted { (1, 0) } else { (0, 1) };
        gates[0].open();
        wait_until("the first read", || reads(&s) == 1);
        gates[1].open();
        wait_until("the later answer decides", || {
            (failed(), confirms(&s, MAIN).len()) == (refused, confirmed)
        });
        first.open();
        wait_active(&s, 0);
        wait_until("the older one refuses", || failed() == refused + 1);
        assert_eq!((confirms(&s, MAIN).len(), reads(&s)), (confirmed, 2));
    }
}

/// The summary names no file: not its name, path, text or description, also
/// after a failure.
#[test]
fn the_summary_names_nothing() {
    let s = setup("up-summary-names");
    let up = Up::install(&s.mock, &[MAIN]);
    let (room, obs) = open_main(&s);
    let path = host_file("hedgewick-path.txt", 100);
    let options = || FileOptions {
        text: Some("hedgewick text".into()),
        description: Some("hedgewick description".into()),
        readable: false,
    };
    up.media_fails
        .lock()
        .unwrap()
        .push_back(Reply::json(500, json!({"error": "hedgewick-server"})));
    let id = send_file(&room, file(&path, "hedgewick-name.txt"), options()).unwrap();
    obs.wait_uploads("failed", |u| failed_kind(u, &id).is_some());
    let gate = up.hold();
    send_file(&room, file(&path, "hedgewick-name.txt"), options()).unwrap();
    let u = summary(&s);
    assert_eq!((u.active, u.failures), (1, 1));
    assert!(!format!("{u:?}").contains("hedgewick"), "{u:?}");
    gate.open();
    wait_active(&s, 0);
}

// --- a confirm without an answer -------------------------------------------

fn bad_gateway() -> Reply {
    Reply::raw(502, "text/html", "<html></html>")
}

fn looks(s: &Setup) -> usize {
    s.mock.requests_to("GET", SYNC).len()
}

/// An account whose upload routes also answer looks, with [`MAIN`] open.
fn look_setup(name: &str) -> (Setup, Arc<Up>, Arc<Room>, Arc<RoomRec>) {
    let s = setup(name);
    let up = Up::install(&s.mock, &[MAIN]);
    up.looks(&s.mock);
    let (room, obs) = open_main(&s);
    obs.wait_timeline("the first page", first_page);
    (s, up, room, obs)
}

/// A file whose confirm fails; whether its row says that it may be there.
fn unconfirmed(room: &Arc<Room>, obs: &Arc<RoomRec>, name: &str) -> (String, bool) {
    let id = plain(room, &host_file(name, 5)).unwrap();
    let rows = obs.wait_uploads("failed", |u| failed_kind(u, &id).is_some());
    let maybe = rows.iter().find(|r| r.id == id).unwrap().maybe_sent;
    (id, maybe)
}

/// A confirm whose answer was lost: the row says that the file may be there,
/// and a retry looks for its message by the server's time. There, the upload
/// ends without a second one, else it goes out again: one message in all,
/// also with one of somebody else's that names the same file. Seen red without
/// the look (two uploads of a posted file), without the author's check, and
/// with the device's clock.
#[test]
fn a_retry_looks_for_a_file_that_may_be_there() {
    for (case, there) in [("cut", true), ("gateway", true), ("cut", false)] {
        let (s, up, room, obs) = look_setup(&format!("up-look-{case}-{there}"));
        let lost = match case {
            "cut" => Reply::cut(),
            _ => bad_gateway(),
        };
        if there {
            up.confirm_lost.lock().unwrap().push_back(lost);
        } else {
            up.confirm_fails.lock().unwrap().push_back(lost);
        }
        let (id, maybe) = unconfirmed(&room, &obs, "a.txt");
        assert!(maybe, "{case} {there}");
        if !there {
            let mut other = uploaded(MAIN, 77, &confirms(&s, MAIN)[0]);
            other["u"] = json!({"_id": BOB, "username": "bob"});
            up.posted.lock().unwrap().push(other);
        }
        retry_up(&room, &id).unwrap();
        obs.wait_uploads("the row gone", <[UploadRow]>::is_empty);
        assert_eq!(medias(&s, MAIN), if there { 1 } else { 2 }, "{case}");
        let t = obs.wait_timeline("the message", |t| is_sent(t, &format!("m-up-{MAIN}-0")));
        let own = t.rows.iter().filter(|r| r.id.starts_with("m-up-")).count();
        assert_eq!(own, 1);
        let look = &s.mock.requests_to("GET", SYNC)[0];
        let since = look.query_param("lastUpdate").unwrap();
        assert_eq!(since, iso(T0 - 1_000_000 - 30_000));
        // The second attempt looks again before its confirm.
        assert_eq!(looks(&s), if there { 1 } else { 2 });
    }
}

/// A room whose last message is ahead of the server's clock (it came from
/// another server): the look asks by the server's own time and finds the file.
/// Seen red with that message's time taken.
#[test]
fn a_look_goes_by_the_servers_clock() {
    let (s, up, room, obs) = look_setup("up-look-clock");
    let lm = RcDate::now().timestamp_millis() + 300_000;
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!([
            "updated",
            room_event(MAIN, json!({"lm": {"$date": lm}, "topic": "ahead"}))
        ]),
    );
    obs.wait_timeline("the room's change", |t| {
        t.header.topic.as_deref() == Some("ahead")
    });
    up.confirm_lost.lock().unwrap().push_back(Reply::cut());
    let (id, maybe) = unconfirmed(&room, &obs, "a.txt");
    assert!(maybe);
    retry_up(&room, &id).unwrap();
    obs.wait_uploads("the row gone", <[UploadRow]>::is_empty);
    assert_eq!((looks(&s), medias(&s, MAIN)), (1, 1));
}

/// The message of the first attempt turns up while the file goes out again,
/// after a look that found nothing: by the stream it ends the upload, else a
/// second look before the new confirm finds it. One confirm and one message in
/// all. Seen red with the first attempt forgotten, and each half without its
/// own part.
#[test]
fn a_file_that_arrives_during_its_retry_is_not_posted_twice() {
    for told in [true, false] {
        let (s, up, room, obs) = look_setup(&format!("up-look-late-{told}"));
        up.confirm_fails.lock().unwrap().push_back(Reply::cut());
        let (id, _) = unconfirmed(&room, &obs, "a.txt");
        let gate = up.hold();
        retry_up(&room, &id).unwrap();
        wait_until("sent again", || medias(&s, MAIN) == 2);
        let m = uploaded(MAIN, 0, &confirms(&s, MAIN)[0]);
        up.posted.lock().unwrap().push(m.clone());
        if told {
            push_message(&s.mock, live(&m));
            obs.wait_uploads("the row gone", <[UploadRow]>::is_empty);
        }
        gate.open();
        obs.wait_uploads("the row gone", <[UploadRow]>::is_empty);
        obs.wait_timeline("the message", |t| is_sent(t, &format!("m-up-{MAIN}-0")));
        if told {
            std::thread::sleep(WINDOW);
        }
        assert_eq!(confirms(&s, MAIN).len(), 1, "{told}");
        assert_eq!(looks(&s), if told { 1 } else { 2 });
    }
}

/// Of two attempts the second one's answer is lost as well: its own file is
/// looked for. Two uploads, one message. A second look that fails posts
/// nothing. Seen red with a failed second look passed over.
#[test]
fn a_retry_looks_for_the_file_of_every_attempt() {
    let (s, up, room, obs) = look_setup("up-look-second");
    up.confirm_fails.lock().unwrap().push_back(Reply::cut());
    let (id, _) = unconfirmed(&room, &obs, "a.txt");
    let again = |medias_so_far: usize, confirmed: usize| {
        let lists = obs.seen.lock().unwrap().uploads.len();
        retry_up(&room, &id).unwrap();
        wait_until("the attempt's end", || {
            obs.seen.lock().unwrap().uploads[lists..]
                .iter()
                .any(|u| failed_kind(u, &id).is_some())
        });
        assert!(room.uploads()[0].maybe_sent);
        assert_eq!(medias(&s, MAIN), medias_so_far);
        assert_eq!(confirms(&s, MAIN).len(), confirmed);
    };
    let nothing = json!({"result": {"updated": [], "deleted": []}, "success": true});
    let fails = [Reply::json(200, nothing), bad_gateway()];
    up.look_fails.lock().unwrap().extend(fails);
    again(2, 1);
    up.confirm_lost.lock().unwrap().push_back(Reply::cut());
    again(3, 2);
    retry_up(&room, &id).unwrap();
    obs.wait_uploads("the row gone", <[UploadRow]>::is_empty);
    assert_eq!((medias(&s, MAIN), confirms(&s, MAIN).len()), (3, 2));
    assert_eq!(up.posted.lock().unwrap().len(), 1);
}

/// The same for a thread's file: its message is a reply.
#[test]
fn a_retry_looks_for_a_threads_file() {
    let (s, _t) = thread_setup("up-look-thread");
    let mut p = message(THREADS, "p1", T0 + 200_000, (BOB, "bob"), "parent");
    p["tcount"] = json!(1);
    p["tlm"] = json!(iso(T0 + 201_000));
    let mut history = s.rooms.history.lock().unwrap();
    history
        .entry(THREADS.to_owned())
        .or_default()
        .push((T0 + 200_000, p));
    drop(history);
    let up = Up::install(&s.mock, &[THREADS]);
    up.looks(&s.mock);
    let room_obs = RoomRec::new();
    let _room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's first page", |t| row(t, "p1").is_some());
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    up.confirm_lost.lock().unwrap().push_back(Reply::cut());
    let (id, maybe) = unconfirmed(&th, &obs, "t.txt");
    assert!(maybe);
    retry_up(&th, &id).unwrap();
    obs.wait_uploads("the row gone", <[UploadRow]>::is_empty);
    assert_eq!(medias(&s, THREADS), 1);
    obs.wait_timeline("the reply", |t| is_sent(t, &format!("m-up-{THREADS}-0")));
}

/// A look that fails sends nothing and leaves the question open. A failure of
/// the first step and a clear refusal of the second open none: nothing is
/// looked for. Seen red with a failed look taken for "not there".
#[test]
fn a_look_that_fails_sends_nothing() {
    let (s, up, room, obs) = look_setup("up-look-fails");
    up.confirm_lost.lock().unwrap().push_back(bad_gateway());
    let (id, maybe) = unconfirmed(&room, &obs, "a.txt");
    assert!(maybe);
    let refused = Reply::json(400, json!({"success": false, "error": "no"}));
    for (n, fail) in [Reply::cut(), refused.clone()].into_iter().enumerate() {
        up.look_fails.lock().unwrap().push_back(fail);
        let lists = obs.seen.lock().unwrap().uploads.len();
        retry_up(&room, &id).unwrap();
        wait_until("the look's end", || {
            obs.seen.lock().unwrap().uploads[lists..]
                .iter()
                .any(|u| failed_kind(u, &id).is_some())
        });
        assert!(room.uploads()[0].maybe_sent, "{n}");
        assert_eq!((looks(&s), medias(&s, MAIN)), (n + 1, 1));
    }
    retry_up(&room, &id).unwrap();
    obs.wait_uploads("the row gone", <[UploadRow]>::is_empty);
    assert_eq!(medias(&s, MAIN), 1);

    let looked = looks(&s);
    for (fails, fail) in [
        (&up.media_fails, bad_gateway()),
        (&up.confirm_fails, refused),
    ] {
        fails.lock().unwrap().push_back(fail);
        let (id, maybe) = unconfirmed(&room, &obs, "b.txt");
        assert!(!maybe);
        retry_up(&room, &id).unwrap();
        obs.wait_uploads("the row gone", |u| state_of(u, &id).is_none());
    }
    assert_eq!(looks(&s), looked);
}

/// The message comes by the stream while the row stands failed: the row goes,
/// nothing is asked. Somebody else's with the file's id leaves it. Seen red
/// without `uploads::arrived`.
#[test]
fn a_file_that_arrives_by_itself_takes_its_row_along() {
    let (s, up, room, obs) = look_setup("up-arrives");
    up.confirm_lost.lock().unwrap().push_back(Reply::cut());
    let (id, _) = unconfirmed(&room, &obs, "a.txt");
    let m = up.posted.lock().unwrap()[0].clone();
    let mut other = m.clone();
    other["_id"] = json!("others");
    other["u"] = json!({"_id": BOB, "username": "bob"});
    push_message(&s.mock, live(&other));
    obs.wait_timeline("the other's", |t| row(t, "others").is_some());
    assert!(state_of(&room.uploads(), &id).is_some());
    push_message(&s.mock, live(&m));
    obs.wait_uploads("the row gone", <[UploadRow]>::is_empty);
    assert_eq!((looks(&s), medias(&s, MAIN)), (0, 1));
}

/// A look runs as an upload does: two at once, a third file waits; a cancel
/// ends it, and it goes on through a suspension. Seen red with looks that do
/// not count.
#[test]
fn a_look_counts_as_running() {
    let (s, up, room, obs) = look_setup("up-look-runs");
    let mut ids = Vec::new();
    for name in ["a.txt", "b.txt"] {
        up.confirm_fails.lock().unwrap().push_back(Reply::cut());
        ids.push(unconfirmed(&room, &obs, name).0);
    }
    let gates = [Gate::new(), Gate::new()];
    up.look_holds.lock().unwrap().extend(gates.clone());
    for id in &ids {
        retry_up(&room, id).unwrap();
    }
    let rows = room.uploads();
    assert!(
        rows.iter()
            .all(|r| r.state == UploadState::Uploading && !r.maybe_sent)
    );
    wait_until("both looks", || looks(&s) == 2);
    let third = plain(&room, &host_file("c.txt", 5)).unwrap();
    assert_eq!(
        state_of(&room.uploads(), &third),
        Some(UploadState::Waiting)
    );
    // The first is cancelled: the third takes its place.
    up.media_fails.lock().unwrap().push_back(bad_gateway());
    cancel(&room, &ids[0]).unwrap();
    obs.wait_uploads("the third failed", |u| failed_kind(u, &third).is_some());
    assert!(state_of(&room.uploads(), &ids[0]).is_none());
    assert_eq!(medias(&s, MAIN), 3);
    suspend(&s);
    for g in &gates {
        g.open();
    }
    // Nothing is there: the second goes out, suspended or not.
    wait_until("the second sent", || {
        state_of(&room.uploads(), &ids[1]).is_none()
    });
    assert_eq!(medias(&s, MAIN), 4);
}

/// The look comes before the questions of the room: one that takes nothing any
/// more still ends an upload whose message is there, and refuses the file
/// itself only once it is not. Seen red with the room asked first.
#[test]
fn a_look_does_not_ask_the_room() {
    for there in [true, false] {
        let (s, up, room, obs) = look_setup(&format!("up-look-ro-{there}"));
        let which = if there {
            &up.confirm_lost
        } else {
            &up.confirm_fails
        };
        which.lock().unwrap().push_back(Reply::cut());
        let (id, _) = unconfirmed(&room, &obs, "a.txt");
        s.mock.stream(
            "stream-notify-user",
            &format!("{UID}/rooms-changed"),
            json!(["updated", room_event(MAIN, json!({"ro": true}))]),
        );
        obs.wait_timeline("read-only", |t| {
            t.header.upload == UploadAvailability::Blocked
        });
        retry_up(&room, &id).unwrap();
        if there {
            obs.wait_uploads("the row gone", <[UploadRow]>::is_empty);
        } else {
            let refusal = Refusal::RoomNotWritable;
            let rows = obs.wait_uploads("refused", |u| {
                failed_kind(u, &id) == Some(ErrorKind::Refused { refusal })
            });
            assert!(!rows[0].maybe_sent);
        }
        assert_eq!(medias(&s, MAIN), 1);
    }
}
