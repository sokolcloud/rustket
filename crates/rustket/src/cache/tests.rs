use std::sync::{Arc, Mutex};

use iced::futures::StreamExt;
use rocketchat::ServerUrl;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use rustket_core::e2e::E2eManager;

use super::*;

mod kept_drafts;
mod text_kept;

/// A blip at the due time of an unattended message (scheduled, written
/// offline) is tried again with a growing wait; a refusal is not.
#[test]
fn transient_send_failures_are_tried_again() {
    let blip = rocketchat::Error::Timeout("chat.sendMessage");
    let refused = rocketchat::Error::Api {
        status: 400,
        error: Some("error-not-allowed".into()),
        error_type: None,
        message: None,
        details: None,
    };
    assert!(retries(&blip, 0));
    assert!(retries(&blip, MAX_SEND_TRIES - 1));
    assert!(!retries(&blip, MAX_SEND_TRIES), "given up");
    assert!(!retries(&refused, 0));
    assert_eq!(retry_delay_ms(1, &blip), 15_000);
    assert_eq!(retry_delay_ms(2, &blip), 30_000);
    assert_eq!(retry_delay_ms(30, &blip), 300_000);
    for (asked, waits) in [(60, 60_000), (600, 600_000), (36_000, 600_000)] {
        let limited = rocketchat::Error::RateLimited {
            retry_after: Some(Duration::from_secs(asked)),
            message: None,
        };
        assert_eq!(retry_delay_ms(1, &limited), waits);
    }
}

type Log = Arc<Mutex<Vec<(String, String)>>>;

/// A local HTTP server answering with `answer(path, body)` (status,
/// JSON) and logging every request in order.
async fn stub(answer: fn(&str, &str) -> (u16, String)) -> (ServerUrl, Log) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log: Log = Arc::default();
    let log2 = log.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let log = log2.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                    match sock.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let len = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while buf.len() < head_end + len {
                    match sock.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let path = head
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                let body = String::from_utf8_lossy(&buf[head_end..head_end + len]).to_string();
                let (status, json) = answer(&path, &body);
                log.lock().unwrap().push((path, body));
                let resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                    json.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    (
        ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap(),
        log,
    )
}

fn answer(path: &str, body: &str) -> (u16, String) {
    let fail = (400, r#"{"success":false,"error":"boom"}"#.to_owned());
    if path.contains("chat.sendMessage") {
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        let m = &v["message"];
        if m["_id"] == "bad" {
            return fail;
        }
        let msg = serde_json::json!({"_id": m["_id"], "rid": m["rid"], "msg": m["msg"]});
        return (
            200,
            serde_json::json!({"success": true, "message": msg}).to_string(),
        );
    }
    if path.contains("chat.syncMessages") {
        return (
            200,
            r#"{"success":true,"result":{"updated":[],"deleted":[{"_id":"gone"}]}}"#.to_owned(),
        );
    }
    fail
}

fn queued(id: &str, rid: &str, ms: i64, check_deleted: bool) -> QueuedSend {
    QueuedSend {
        message: RcMessage {
            id: id.into(),
            rid: rid.into(),
            msg: format!("text {id}"),
            ts: RcDate::from_millis(ms),
            ..Default::default()
        },
        enc: None,
        check_deleted,
        by_user: false,
    }
}

/// Closing the cache (suspension by the policy) aborts the send of
/// queued messages: no further queued message is posted.
#[test]
fn close_aborts_the_queued_send() {
    let mut s = thread_server();
    let (_task, handle) = Task::<Message>::future(std::future::pending()).abortable();
    s.cache.sending.insert("m".into(), handle.clone());
    crate::room::composer::outbox_start(&s.id, "a", "m", 0);
    close(&mut s);
    assert!(!crate::room::composer::outbox_sending(&s.id, "m"));
    assert!(handle.is_aborted());
    assert!(s.cache.sending.is_empty());
}

fn thread_server() -> ServerState {
    let entry = rustket_core::config::ServerEntry {
        id: rustket_core::ServerId("s-cache-threads".into()),
        url: "http://localhost:3000".into(),
        ..Default::default()
    };
    let mut s = ServerState::from_entry(&entry, &Default::default()).unwrap();
    s.workspace
        .set_thread_config(rustket_core::config::ThreadsMode::UnreadKept, [("a", "k")]);
    s
}

fn go_live(s: &mut ServerState) {
    s.workspace.apply_initial(rustket_core::sync::InitialData {
        me: rocketchat::models::User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        },
        subscriptions: vec![rocketchat::models::Subscription {
            id: "sub-a".into(),
            rid: "a".into(),
            name: "a".into(),
            open: true,
            lr: RcDate::from_millis(10),
            ..Default::default()
        }],
        next_since: RcDate::from_millis(1),
        ..Default::default()
    });
}

fn thread_parent(id: &str, tcount: u64) -> RcMessage {
    RcMessage {
        id: id.into(),
        rid: "a".into(),
        ts: RcDate::from_millis(1),
        tlm: RcDate::from_millis(10),
        tcount: Some(tcount),
        replies: Some(vec!["me".into()]),
        updated_at: RcDate::from_millis(tcount as i64),
        ..Default::default()
    }
}

fn collect(
    s: &mut ServerState,
    full: bool,
    at: Instant,
) -> Option<rustket_core::cache::CachedThreads> {
    if full && live(&s.workspace) {
        s.cache.core.rewrite_all();
    }
    let threads = |ws: &Workspace| crate::workspace::threads::cached_threads(ws, &s.threads);
    s.cache
        .core
        .collect(&s.workspace, at, Some(&threads))
        .threads
}

/// A signed-in server with unencrypted room `a`, its outbox restored.
fn room_a_server() -> ServerState {
    let mut s = thread_server();
    s.workspace.apply_initial(rustket_core::sync::InitialData {
        me: rocketchat::models::User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        },
        subscriptions: vec![rocketchat::models::Subscription {
            id: "sub-a".into(),
            rid: "a".into(),
            name: "a".into(),
            open: true,
            ..Default::default()
        }],
        rooms: vec![rocketchat::models::Room {
            id: "a".into(),
            name: Some("a".into()),
            ..Default::default()
        }],
        next_since: RcDate::from_millis(1),
        ..Default::default()
    });
    s.cache.outbox_restored = true;
    s
}

#[test]
fn poll_reactions_survive_a_restart_with_the_outbox() {
    use crate::room::composer::{poll_reactions_restore, poll_reactions_take};
    let mut s = room_a_server();
    let m = s.workspace.new_local_message("a", "poll", None, false);
    let id = m.id.clone();
    s.workspace.add_pending(m);
    poll_reactions_restore(&s.id, &id, &[":one:".into(), ":two:".into()]);
    let mut batch = Batch::default();
    collect_outbox(&mut s, &mut batch);
    let entries = batch.outbox.expect("written");
    assert_eq!(entries[0].reactions, [":one:", ":two:"]);
    // The process ends: the in-memory registry is gone.
    assert!(poll_reactions_take(&s.id, &id).is_some());
    let mut s2 = thread_server();
    let mut stored = entries;
    // Only option reactions come back from the file.
    stored[0].reactions.push(":skull:".into());
    restore_outbox(&mut s2, stored);
    assert_eq!(
        poll_reactions_take(&s2.id, &id),
        Some(vec![":one:", ":two:"])
    );
}

#[test]
fn scheduled_messages_are_persisted_restored_and_queued_when_due() {
    use rustket_core::scheduled::MISSED_GRACE_MS;
    let mut s = room_a_server();
    let m = s
        .workspace
        .new_local_message("a", "later text", None, false);
    let id = m.id.clone();
    s.workspace.schedule_message(m, 5_000);
    let mut batch = Batch::default();
    collect_outbox(&mut s, &mut batch);
    let entries = batch.outbox.expect("written");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].send_at, Some(5_000));
    assert!(!entries[0].queued);
    // Unchanged: not written again; an edited text is.
    let mut batch = Batch::default();
    collect_outbox(&mut s, &mut batch);
    assert!(batch.outbox.is_none());
    s.workspace.set_scheduled_text(&id, "edited");
    let mut batch = Batch::default();
    collect_outbox(&mut s, &mut batch);
    assert_eq!(batch.outbox.unwrap()[0].message.msg, "edited");
    // A restart puts it back in the queue, not in the timeline.
    let mut s2 = thread_server();
    restore_outbox(&mut s2, entries);
    assert_eq!(s2.workspace.scheduled().len(), 1);
    assert_eq!(s2.workspace.outbox_items().count(), 0);
    assert!(!s2.cache.is_queued(&id));
    // Not connected: within the grace time it waits, later it is missed.
    assert!(tick_scheduled(&mut s2, 5_000).is_empty());
    assert_eq!(s2.workspace.scheduled().len(), 1);
    assert_eq!(
        tick_scheduled(&mut s2, 5_001 + MISSED_GRACE_MS),
        Vec::<String>::new(),
        "signed out: nothing happens"
    );
    // Sent now: a queued outbox entry, waiting for the connection.
    let e = s2.workspace.take_scheduled_now(&id, 9_000).unwrap();
    enqueue_scheduled(&mut s2, e.message);
    assert!(s2.cache.is_queued(&id));
    assert!(s2.workspace.scheduled().is_empty());
    let item = s2.workspace.outbox_items().next().unwrap();
    assert!(matches!(item.state, DeliveryState::Failed { .. }));
    // Queued, it stays known as a scheduled one across a restart (its
    // final failure goes back to the scheduled ones).
    s2.cache.outbox_restored = true;
    let mut batch = Batch::default();
    collect_outbox(&mut s2, &mut batch);
    let entries = batch.outbox.expect("written");
    assert!(entries[0].queued && entries[0].scheduled && entries[0].send_at.is_none());
    let mut s3 = thread_server();
    restore_outbox(&mut s3, entries);
    assert!(s3.cache.is_queued(&id) && s3.cache.scheduled.contains(&id));
}

#[test]
fn thread_data_is_written_live_and_throttled() {
    let mut s = thread_server();
    let t0 = Instant::now();
    let min = |m: u64| t0 + Duration::from_secs(m * 60);
    assert!(collect(&mut s, true, t0).is_none(), "not live yet");
    go_live(&mut s);
    assert!(collect(&mut s, false, t0).is_some(), "first live pass");
    assert!(collect(&mut s, false, min(5)).is_none(), "nothing changed");
    s.workspace
        .apply_thread_parents(vec![thread_parent("k", 1)]);
    let at = min(5);
    assert_eq!(collect(&mut s, false, at).unwrap().parents.len(), 1);
    s.workspace
        .apply_thread_parents(vec![thread_parent("k", 2)]);
    assert!(collect(&mut s, false, at).is_none(), "throttled");
    assert!(collect(&mut s, true, at).is_some(), "a full write");
    // A change marked after this pass took the pending changes (the
    // thread config is applied after the cache pass) is still seen.
    s.workspace.take_changes();
    s.workspace.set_thread_config(
        rustket_core::config::ThreadsMode::UnreadKept,
        [("a", "k"), ("a", "k2")],
    );
    s.workspace.take_changes();
    assert!(collect(&mut s, false, min(7)).is_some());
    assert!(collect(&mut s, false, min(9)).is_none());
}

#[test]
fn quitting_writes_the_thread_data_once_live() {
    let mut s = thread_server();
    assert!(quit_batch(&s).threads.is_none());
    go_live(&mut s);
    s.workspace
        .apply_thread_parents(vec![thread_parent("k", 1)]);
    let b = quit_batch(&s);
    let t = b.threads.unwrap();
    assert_eq!(t.parents.len(), 1);
    assert!(b.interrupted_uploads.is_none());
}

/// Quitting records the running uploads (reported at the next start as
/// cut by the quit); a suspension does not: the app names them at once.
#[test]
fn a_suspension_does_not_record_running_uploads() {
    let entry = rustket_core::config::ServerEntry {
        id: rustket_core::ServerId("s-cache-suspend-uploads".into()),
        url: "http://localhost:3000".into(),
        ..Default::default()
    };
    let mut s = ServerState::from_entry(&entry, &Default::default()).unwrap();
    s.workspace.apply_room(Change::Inserted, room("R1"));
    s.workspace
        .apply_subscription(Change::Inserted, sub("R1", 0));
    let handle = crate::room::upload::register_pending(s.id.as_str(), "report.pdf");
    assert_eq!(
        quit_batch(&s).interrupted_uploads,
        Some(vec!["report.pdf".to_owned()])
    );
    assert!(suspend_batch(&s).interrupted_uploads.is_none());
    crate::room::upload::cancel_server(s.id.as_str());
    assert!(handle.is_aborted());
}

/// While it cannot be said that a room never was encrypted its new text is not
/// written down; what is on the disk already stays, and a yes ends it.
#[test]
fn an_unread_memory_writes_no_new_text_and_deletes_none() {
    use rustket_core::e2e::memory::{Saved, Why};
    let mut s = room_a_server();
    let ws = &mut s.workspace;
    ws.apply_room(Change::Updated, room("a"));
    let m = msg("m", "a", 1);
    let written = |ws: &Workspace| [false, true].map(|disk| persistable(ws, &m, disk));
    ws.restore_encryption_memory("me", Some(Saved::default()));
    assert_eq!(written(ws), [true, true]);
    ws.restore_encryption_memory("me", None);
    assert_eq!(written(ws), [false, true]);
    assert!(ws.agree_to_readable("a", Why::RoomOff));
    assert_eq!(written(ws), [true, true]);
    let seen = Saved {
        rooms: ["a".to_owned()].into(),
        ..Saved::default()
    };
    ws.restore_encryption_memory("me", Some(seen));
    assert_eq!(written(ws), [false, false], "it was encrypted");
}

/// What was scheduled is on the disk, and a member leaves a sign that the room
/// was encrypted: the row stays until the answer, edited or not, and after it.
/// Once the room was seen encrypted it goes.
#[test]
fn a_sign_takes_no_scheduled_message_off_the_disk() {
    use rustket_core::e2e::memory::{Saved, Why};
    let mut s = room_a_server();
    s.workspace
        .restore_encryption_memory("me", Some(Saved::default()));
    let private = |encrypted: bool, key_id: Option<&str>| Room {
        t: rocketchat::models::RoomType::Private,
        encrypted: Some(encrypted),
        e2e_key_id: key_id.map(str::to_owned),
        ..room("a")
    };
    s.workspace
        .apply_room(Change::Updated, private(false, None));
    let schedule = |s: &mut ServerState, text: &str| {
        let m = s.workspace.new_local_message("a", text, None, false);
        let id = m.id.clone();
        s.workspace.schedule_message(m, i64::MAX);
        id
    };
    let id = schedule(&mut s, "typed for tomorrow");
    // The rows that stand on the disk after a look, and whether it scrubs.
    let mut rows: Vec<String> = Vec::new();
    let mut look = |s: &mut ServerState| {
        let mut batch = Batch::default();
        collect_outbox(s, &mut batch);
        if let Some(new) = batch.outbox {
            rows = new.into_iter().map(|e| e.message.msg).collect();
        }
        (rows.clone(), batch.scrub)
    };
    let stays = |text: &str| (vec![text.to_owned()], false);
    assert_eq!(look(&mut s), stays("typed for tomorrow"));
    s.workspace
        .apply_room(Change::Updated, private(false, Some("k")));
    let asked = rustket_core::e2e::outgoing::blocked(&s.workspace, "a");
    assert_eq!(
        asked,
        rustket_core::e2e::outgoing::Blocked::Ask(Why::RoomOff)
    );
    assert_eq!(look(&mut s), stays("typed for tomorrow"));
    assert!(s.workspace.set_scheduled_text(&id, "edited"));
    assert_eq!(look(&mut s), stays("edited"));
    let new = schedule(&mut s, "scheduled under the question");
    assert_eq!(look(&mut s), stays("edited"), "a new one waits");
    assert!(s.workspace.agree_to_readable("a", Why::RoomOff));
    assert_eq!(look(&mut s).0.len(), 2);
    let _ = s.workspace.remove_scheduled(&new);
    assert_eq!(look(&mut s), stays("edited"));
    s.workspace
        .apply_room(Change::Updated, private(true, Some("k")));
    assert_eq!(look(&mut s), (Vec::new(), true));
}

/// After a write that failed the outbox is written again. What it held before
/// may be on the disk: a message under a question stays there, and one whose
/// room is encrypted by then is scrubbed off it.
#[test]
fn a_failed_write_forgets_no_message_on_the_disk() {
    use rustket_core::e2e::memory::Saved;
    let private = |encrypted: bool, key_id: Option<&str>| Room {
        t: rocketchat::models::RoomType::Private,
        encrypted: Some(encrypted),
        e2e_key_id: key_id.map(str::to_owned),
        ..room("a")
    };
    for encrypted in [false, true] {
        let mut s = room_a_server();
        s.workspace
            .restore_encryption_memory("me", Some(Saved::default()));
        s.workspace
            .apply_room(Change::Updated, private(false, None));
        let waiting = s.workspace.new_local_message("a", "typed", None, false);
        s.workspace.add_pending(waiting);
        let later = s.workspace.new_local_message("a", "for later", None, false);
        s.workspace.schedule_message(later, i64::MAX);
        let look = |s: &mut ServerState| {
            let mut batch = Batch::default();
            collect_outbox(s, &mut batch);
            let rows = batch.outbox.expect("a write").into_iter();
            let texts: Vec<String> = rows.map(|e| e.message.msg).collect();
            (texts, batch.scrub)
        };
        let both = vec!["typed".to_owned(), "for later".to_owned()];
        assert_eq!(look(&mut s), (both.clone(), false));
        s.cache.write_all_again();
        s.workspace
            .apply_room(Change::Updated, private(encrypted, Some("k")));
        let then = if encrypted { Vec::new() } else { both };
        assert_eq!(look(&mut s), (then, encrypted));
    }
}

/// An upload cut by quitting is reported without the file's name where the
/// room is, was or may be encrypted; the name is not in the database either.
#[tokio::test]
async fn an_encrypted_upload_leaves_no_name() {
    let mut e = Env::new();
    e.open().await;
    let ws = e.ws();
    for rid in ["plain", "enc", "was", "half"] {
        ws.apply_subscription(Change::Inserted, sub(rid, 0));
    }
    ws.apply_room(Change::Inserted, room("plain"));
    for rid in ["enc", "was"] {
        ws.apply_room(
            Change::Inserted,
            Room {
                encrypted: Some(true),
                ..room(rid)
            },
        );
    }
    ws.apply_room(Change::Updated, room("was"));
    assert!(ws.agree_to_readable("was", rustket_core::e2e::memory::Why::RoomOff));
    let sid = e.s().id.clone();
    for rid in ["plain", "enc", "was", "half", "unknown"] {
        let _ =
            crate::room::upload::register_pending_in(sid.as_str(), rid, &format!("name-{rid}.pdf"));
    }
    let mut names = quit_batch(e.s()).interrupted_uploads.unwrap();
    on_quit(&mut e.app);
    crate::room::upload::cancel_server(sid.as_str());
    names.sort();
    let nameless = t!("room_composer.upload.nameless").into_owned();
    let mut want = vec![nameless; 4];
    want.push("name-plain.pdf".into());
    want.sort();
    assert_eq!(names, want);
    let mut kept = e.db().take_interrupted_uploads().unwrap();
    kept.sort();
    assert_eq!(kept, want);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_message_is_looked_up_when_it_may_be_there() {
    let (server, log) = stub(answer).await;
    let tls = crate::session::tls_for(&[]).unwrap();
    let rest = RestClient::new(server, &tls).unwrap();
    let items = vec![
        queued("a", "R1", 1_000, false),
        queued("bad", "R1", 2_000, false),
        queued("gone", "R3", 5_000_000, true),
    ];
    let mut results = Vec::new();
    for q in items {
        results.push(send_one(rest.clone(), q).await);
    }
    let got: Vec<(&str, &str)> = results
        .iter()
        .map(|r| {
            let o = match &r.outcome {
                Outcome::Sent(_) => "sent",
                Outcome::Deleted => "deleted",
                Outcome::Failed(_) => "failed",
            };
            (r.id.as_str(), o)
        })
        .collect();
    assert_eq!(
        got,
        vec![("a", "sent"), ("bad", "failed"), ("gone", "deleted")]
    );
    let calls: Vec<String> = log
        .lock()
        .unwrap()
        .iter()
        .map(|(path, body)| {
            let endpoint = path.split('?').next().unwrap_or_default().to_owned();
            match serde_json::from_str::<serde_json::Value>(body) {
                Ok(v) if v["message"]["_id"].is_string() => {
                    format!("{endpoint} {}", v["message"]["_id"].as_str().unwrap())
                }
                _ => endpoint,
            }
        })
        .collect();
    assert_eq!(
        calls,
        vec![
            "/api/v1/chat.sendMessage a",
            "/api/v1/chat.sendMessage bad",
            // A failed send checks whether the message exists.
            "/api/v1/chat.getMessage",
            // Possibly delivered before quitting: looked up, then the
            // deletions; never sent again.
            "/api/v1/chat.getMessage",
            "/api/v1/chat.syncMessages",
        ]
    );
}

// --- The write, seed and open rules, through `after_update`, `update` and
// a real cache on disk (they move into the core; these tests stay). ---

use rocketchat::models::{Paginated, Room, Subscription, User, UserRef};
use rustket_core::cache::{CacheDb, CachedState};
use rustket_core::secrets::{MemoryStore, SecretBackend, SwitchableStore};
use rustket_core::sync::InitialData;
use rustket_core::workspace::Change;

const UID: &str = "me";
/// Longest wait for the cache worker in these tests.
const WAIT: Duration = Duration::from_secs(10);

/// An app with one server signed in as [`UID`], caching under a temporary
/// directory. Its first update asked for the cache to be opened
/// (`ServerCache::is_opening`); the tests open it themselves ([`Env::open`]).
struct Env {
    tmp: tempfile::TempDir,
    app: App,
    sid: ServerId,
    /// The server's cache directory.
    dir: PathBuf,
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_dir = tmp.path().join("config");
        let mut cfg = rustket_core::config::AppConfig::default();
        crate::legal::accept_terms(&mut cfg);
        let mut entry = rustket_core::config::ServerEntry::new("http://localhost:3000", "Local");
        entry.user_id = Some(UID.into());
        let sid = cfg.add_server(entry);
        cfg.active_server = Some(sid.clone());
        cfg.save(&cfg_dir).unwrap();
        let base = tmp.path().join("offline");
        let (mut app, _) = App::new(crate::app::Flags {
            config_dir: Some(cfg_dir),
            cache_dir: Some(tmp.path().join("images")),
            offline_cache: Some(base.clone()),
            secrets: crate::app::SecretsMode::Memory,
            ..Default::default()
        });
        let _ = app.update(Message::SecretsReady(crate::message::SecretsReady {
            store: Arc::new(SwitchableStore::new(
                Box::new(MemoryStore::new()),
                SecretBackend::Memory,
                None,
            )),
            tokens: vec![(sid.clone(), Some("tok".into()))],
            unreadable: vec![],
            refused: false,
            notices: vec![],
            proxy: Default::default(),
        }));
        let dir = server_dir(&base, &sid);
        let e = Self { tmp, app, sid, dir };
        assert!(e.s().cache.is_opening(), "the first update asked to open");
        e
    }

    fn s(&self) -> &ServerState {
        &self.app.servers[&self.sid]
    }

    fn sm(&mut self) -> &mut ServerState {
        self.app.servers.get_mut(&self.sid).unwrap()
    }

    fn ws(&mut self) -> &mut Workspace {
        &mut self.sm().workspace
    }

    /// One cache pass of the server, as `App::after_update` runs it (before
    /// it takes the workspace's changes).
    fn pass(&mut self) -> Task<Message> {
        let s = self.app.servers.get_mut(&self.sid).unwrap();
        after_update(s, &self.app.offline, None)
    }

    /// A pass, then the changes are taken (what the app does next).
    fn pass_and_take(&mut self) {
        let _ = self.pass();
        self.ws().take_changes();
    }

    /// The seeds a pass asks for (its changes are then taken).
    async fn seeds(&mut self) -> Vec<Msg> {
        let task = self.pass();
        self.ws().take_changes();
        outputs(task)
            .await
            .into_iter()
            .filter_map(|m| match m {
                Message::Cache(m @ Msg::Timeline(..)) => Some(m),
                _ => None,
            })
            .collect()
    }

    /// The open the first update asked for arrives.
    async fn open(&mut self) {
        let r = CacheHandle::open(self.dir.clone(), UID.into(), None).await;
        let _ = self.opened(UID, r.map_err(|e| e.to_string()));
        assert!(self.s().cache.is_open());
    }

    fn opened(&mut self, user: &str, r: Result<Opened, String>) -> Task<Message> {
        update(
            &mut self.app,
            Msg::Opened(self.sid.clone(), user.into(), Box::new(r)),
        )
    }

    fn handle(&self) -> CacheHandle {
        self.s().cache.handle().unwrap().clone()
    }

    /// Waits until the writes queued so far are in the file.
    fn flush(&self) {
        assert!(self.handle().flush_blocking(WAIT), "queued writes done");
    }

    /// A second connection to the server's cache file.
    fn db(&self) -> CacheDb {
        CacheDb::open(&self.dir, UID).unwrap().0
    }

    fn stored(&self) -> CachedState {
        self.db().load_state().unwrap()
    }

    fn stored_unread(&self, rid: &str) -> Option<u64> {
        self.stored()
            .subscriptions
            .iter()
            .find(|s| s.rid == rid)
            .map(|s| s.unread)
    }

    fn stored_ids(&self, key: &TimelineKey) -> Option<Vec<String>> {
        self.db()
            .load_timeline(key)
            .unwrap()
            .map(|t| t.messages.into_iter().map(|m| m.id).collect())
    }

    fn stored_keys(&self) -> Vec<TimelineKey> {
        self.db().timeline_keys().unwrap()
    }

    /// Writes `rows` as the stored timeline of `key`, around the rules.
    fn write_stray(&self, key: TimelineKey, rows: &[&str]) {
        let rid = key.rid.clone();
        self.handle().write(Batch {
            timelines: vec![CachedTimeline {
                key,
                parent: None,
                messages: rows.iter().map(|id| msg(id, &rid, 5)).collect(),
            }],
            ..Default::default()
        });
        self.flush();
    }
}

/// Runs `task` to its end and returns the messages it produced.
async fn outputs(task: Task<Message>) -> Vec<Message> {
    let Some(s) = iced_runtime::task::into_stream(task) else {
        return Vec::new();
    };
    tokio::time::timeout(WAIT, s.collect::<Vec<_>>())
        .await
        .expect("the task ends")
        .into_iter()
        .filter_map(|a| match a {
            iced_runtime::Action::Output(m) => Some(m),
            _ => None,
        })
        .collect()
}

/// Waits until `ok` holds (polling), at most [`WAIT`].
async fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let until = Instant::now() + WAIT;
    while !ok() {
        assert!(Instant::now() < until, "timed out waiting: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn sub(rid: &str, unread: u64) -> Subscription {
    Subscription {
        id: format!("s-{rid}"),
        rid: rid.into(),
        name: rid.into(),
        open: true,
        unread,
        ..Default::default()
    }
}

fn room(rid: &str) -> Room {
    Room {
        id: rid.into(),
        name: Some(rid.into()),
        ..Default::default()
    }
}

fn msg(id: &str, rid: &str, ms: i64) -> RcMessage {
    RcMessage {
        id: id.into(),
        rid: rid.into(),
        msg: format!("text {id}"),
        ts: RcDate::from_millis(ms),
        u: UserRef {
            id: "U2".into(),
            username: Some("bob".into()),
            name: None,
        },
        ..Default::default()
    }
}

fn reply(id: &str, rid: &str, tmid: &str, ms: i64) -> RcMessage {
    RcMessage {
        tmid: Some(tmid.into()),
        ..msg(id, rid, ms)
    }
}

fn parent(id: &str, rid: &str, ms: i64) -> RcMessage {
    RcMessage {
        tcount: Some(1),
        tlm: RcDate::from_millis(ms + 1),
        ..msg(id, rid, ms)
    }
}

/// The initial load: subscribed rooms `rids`.
fn load_initial(ws: &mut Workspace, rids: &[&str]) {
    ws.apply_initial(InitialData {
        me: User {
            id: UID.into(),
            username: Some(UID.into()),
            ..Default::default()
        },
        subscriptions: rids.iter().map(|r| sub(r, 0)).collect(),
        rooms: rids.iter().map(|r| room(r)).collect(),
        next_since: RcDate::from_millis(1),
        ..Default::default()
    });
}

/// Opens room `rid` and gives it its first page.
fn first_page(ws: &mut Workspace, rid: &str, page: Vec<RcMessage>) {
    ws.open_room(rid);
    let (cursor, ticket) = ws.begin_load_older_ticket(rid).unwrap();
    assert!(ws.finish_load_older_ticket(rid, ticket, cursor, Ok(page)));
    assert!(ws.timeline(rid).unwrap().pagination.loaded);
}

/// Opens thread `tmid` of `rid` and gives it its first page.
fn thread_page(ws: &mut Workspace, rid: &str, tmid: &str, page: Vec<RcMessage>) {
    ws.open_thread(rid, tmid);
    let (_, ticket) = ws.begin_load_thread_ticket(tmid).unwrap();
    let page = Paginated {
        count: page.len() as u64,
        total: page.len() as u64,
        raw_len: page.len(),
        items: page,
        ..Default::default()
    };
    assert!(ws.finish_load_thread_ticket(tmid, ticket, Ok(page)));
    assert!(ws.thread(tmid).unwrap().pagination.loaded);
}

/// Writes `state` and `timelines` into the cache of [`UID`] in `dir` (a
/// cache left by an earlier run).
fn earlier_run(
    dir: &std::path::Path,
    user: &str,
    state: CachedState,
    timelines: Vec<CachedTimeline>,
) {
    let (mut db, _) = CacheDb::open(dir, user).unwrap();
    db.write(Batch {
        full: Some(Box::new(state)),
        timelines,
        ..Default::default()
    })
    .unwrap();
}

fn cached_rooms(rids: &[&str]) -> CachedState {
    CachedState {
        me: Some(User {
            id: UID.into(),
            username: Some(UID.into()),
            ..Default::default()
        }),
        subscriptions: rids.iter().map(|r| sub(r, 0)).collect(),
        rooms: rids.iter().map(|r| room(r)).collect(),
        ..Default::default()
    }
}

/// The app runs the cache pass before it takes the workspace's changes:
/// documents follow the changes the pass still sees. A change taken before
/// the pass is not written (until it changes again or a full write).
#[tokio::test(flavor = "multi_thread")]
async fn documents_are_written_from_the_changes_the_app_has_not_taken_yet() {
    let mut e = Env::new();
    e.open().await;
    load_initial(e.ws(), &["a", "b"]);
    let _ = e.app.update(Message::Noop);
    e.flush();
    assert_eq!(e.stored_unread("b"), Some(0), "the first live pass");
    e.ws().apply_subscription(Change::Updated, sub("b", 5));
    let _ = e.app.update(Message::Noop);
    e.flush();
    assert_eq!(e.stored_unread("b"), Some(5));
    // Taken before the app's next update: its pass does not see it.
    e.ws().apply_subscription(Change::Updated, sub("b", 7));
    e.ws().take_changes();
    e.ws().apply_subscription(Change::Updated, sub("a", 3));
    let _ = e.app.update(Message::Noop);
    e.flush();
    assert_eq!(e.stored_unread("a"), Some(3), "the pass ran and wrote");
    assert_eq!(
        e.stored_unread("b"),
        Some(5),
        "a taken change is not written"
    );
}

/// Loaded timelines of joined rooms (and loaded threads, with their parent)
/// are written when their epoch or version changed since their last write;
/// pending messages stay out; an unloaded timeline and a previewed room (no
/// subscription) are never written.
#[tokio::test(flavor = "multi_thread")]
async fn timelines_are_written_again_only_when_their_instance_or_version_changed() {
    let mut e = Env::new();
    e.open().await;
    load_initial(e.ws(), &["a", "b", "c"]);
    e.pass_and_take();
    let a = TimelineKey::room("a");
    let b = TimelineKey::room("b");
    let ws = e.ws();
    first_page(
        ws,
        "a",
        vec![msg("m1", "a", 10_000), parent("t1", "a", 11_000)],
    );
    let pending = ws.new_local_message("a", "pending text", None, false);
    ws.add_pending(pending);
    thread_page(ws, "a", "t1", vec![reply("r1", "a", "t1", 12_000)]);
    // Opened without its first page; a realtime message shows in it.
    ws.open_room("c");
    ws.apply_message(msg("c1", "c", 13_000));
    assert_eq!(ws.timeline("c").unwrap().messages().count(), 1);
    // Previewed: no subscription.
    first_page(ws, "p", vec![msg("p1", "p", 14_000)]);
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_ids(&a).unwrap(), ["m1", "t1"], "pending excluded");
    let thread = e
        .db()
        .load_timeline(&TimelineKey::thread("a", "t1"))
        .unwrap()
        .unwrap();
    assert_eq!(thread.parent.map(|p| p.id).as_deref(), Some("t1"));
    assert!(thread.messages.iter().any(|m| m.id == "r1"));
    let keys = e.stored_keys();
    assert!(!keys.contains(&TimelineKey::room("c")), "not loaded");
    assert!(!keys.contains(&TimelineKey::room("p")), "previewed");

    // Changed, same instance and version: not written again (the rows
    // written around the rules stay).
    e.write_stray(a.clone(), &["stray"]);
    let before = e
        .s()
        .workspace
        .timeline("a")
        .map(|t| (t.epoch(), t.version()));
    e.ws().open_room("a");
    assert!(e.s().workspace.pending_changes().timelines.contains("a"));
    assert_eq!(
        e.s()
            .workspace
            .timeline("a")
            .map(|t| (t.epoch(), t.version())),
        before
    );
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_ids(&a).unwrap(), ["stray"]);

    // A new message (version): written again.
    e.ws().apply_message(msg("m2", "a", 30_000));
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_ids(&a).unwrap(), ["m1", "t1", "m2"]);

    // Reset: not loaded, so not written; its new first page is.
    e.ws().reset_room_timelines("a");
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_ids(&a).unwrap(), ["m1", "t1", "m2"]);
    first_page(e.ws(), "a", vec![msg("m9", "a", 40_000)]);
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_ids(&a).unwrap(), ["m9"]);

    // Another instance at the same version (closed and opened again):
    // written again.
    first_page(e.ws(), "b", vec![msg("b1", "b", 10_000)]);
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_ids(&b).unwrap(), ["b1"]);
    let first = e
        .s()
        .workspace
        .timeline("b")
        .map(|t| (t.epoch(), t.version()))
        .unwrap();
    e.write_stray(b.clone(), &["stray"]);
    e.ws().close_room("b");
    first_page(e.ws(), "b", vec![msg("b1", "b", 10_000)]);
    let second = e
        .s()
        .workspace
        .timeline("b")
        .map(|t| (t.epoch(), t.version()))
        .unwrap();
    assert!(
        first.0 != second.0 && first.1 == second.1,
        "{first:?} {second:?}"
    );
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_ids(&b).unwrap(), ["b1"]);
}

/// A cache opened after the initial load (and one cleared in Settings)
/// is written in full at the next pass: every document and every loaded
/// room timeline. Loaded thread timelines are not part of a full write: they
/// are written when they change (today's behaviour, kept on purpose).
#[tokio::test(flavor = "multi_thread")]
async fn a_full_write_takes_documents_and_room_timelines_but_not_thread_timelines() {
    let mut e = Env::new();
    let ws = e.ws();
    load_initial(ws, &["a"]);
    first_page(
        ws,
        "a",
        vec![msg("m1", "a", 10_000), parent("t1", "a", 11_000)],
    );
    thread_page(ws, "a", "t1", vec![reply("r1", "a", "t1", 12_000)]);
    ws.take_changes();
    e.open().await;
    let thread = TimelineKey::thread("a", "t1");
    for round in ["opened after the initial load", "cleared"] {
        assert!(e.s().workspace.pending_changes().is_empty());
        e.pass_and_take();
        e.flush();
        assert_eq!(e.stored_unread("a"), Some(0), "{round}");
        assert!(e.stored().me.is_some(), "{round}");
        assert_eq!(
            e.stored_ids(&TimelineKey::room("a")).unwrap(),
            ["m1", "t1"],
            "{round}"
        );
        assert!(!e.stored_keys().contains(&thread), "{round}");
        // Settings → Storage → Clear: written again in full.
        e.handle().clear().await.unwrap();
        assert!(e.stored().subscriptions.is_empty() && e.stored_keys().is_empty());
        let _ = update(&mut e.app, Msg::Cleared(Ok(())));
    }
}

/// Until the workspace holds data the server delivered in this session (no
/// initial load yet, or the cache is what is shown), a pass writes no
/// documents and no timelines; the outbox is written.
#[tokio::test(flavor = "multi_thread")]
async fn before_the_initial_load_only_the_outbox_is_written() {
    // No initial load yet.
    let mut e = Env::new();
    e.open().await;
    let ws = e.ws();
    ws.apply_subscription(Change::Inserted, sub("a", 0));
    ws.apply_room(Change::Inserted, room("a"));
    first_page(ws, "a", vec![msg("m1", "a", 10_000)]);
    let pending = ws.new_local_message("a", "offline text", None, false);
    ws.add_pending(pending);
    e.pass_and_take();
    e.flush();
    let stored = e.stored();
    assert!(stored.subscriptions.is_empty() && stored.rooms.is_empty() && stored.me.is_none());
    assert!(e.stored_keys().is_empty());
    let outbox = e.db().load_outbox().unwrap();
    assert_eq!(outbox.len(), 1, "the pass ran and wrote");
    assert_eq!(outbox[0].message.msg, "offline text");

    // The cache is shown.
    let mut e = Env::new();
    earlier_run(
        &e.dir,
        UID,
        cached_rooms(&["a"]),
        vec![CachedTimeline {
            key: TimelineKey::room("a"),
            parent: None,
            messages: vec![msg("c1", "a", 5_000)],
        }],
    );
    e.open().await;
    assert!(e.s().workspace.from_cache());
    let ws = e.ws();
    // A sync time without the initial load (only a delta sets it so):
    // the cache is still what is shown.
    ws.apply_delta(rustket_core::sync::DeltaData {
        next_since: RcDate::from_millis(1),
        ..Default::default()
    });
    assert!(ws.last_sync().is_some() && ws.from_cache());
    ws.apply_subscription(Change::Updated, sub("a", 9));
    first_page(ws, "a", vec![msg("m1", "a", 10_000)]);
    let pending = ws.new_local_message("a", "offline text", None, false);
    ws.add_pending(pending);
    e.pass_and_take();
    e.flush();
    assert_eq!(e.stored_unread("a"), Some(0));
    assert_eq!(e.stored_ids(&TimelineKey::room("a")).unwrap(), ["c1"]);
    assert_eq!(
        e.db().load_outbox().unwrap().len(),
        1,
        "the pass ran and wrote"
    );
}

/// Later's data is written once live, when it changed, at most every
/// minute (right away with a full write); after the first write only the
/// messages that changed and the ids gone.
#[test]
fn later_is_written_when_changed_at_most_every_minute_and_as_a_delta() {
    let later = |s: &mut ServerState, full: bool, now: Instant| {
        if full && live(&s.workspace) {
            s.cache.core.rewrite_all();
        }
        s.cache.core.collect(&s.workspace, now, None).later
    };
    let ids = |l: &rustket_core::cache::CachedLater| {
        let mut ids: Vec<String> = l.messages.iter().map(|m| m.id.clone()).collect();
        ids.sort();
        ids
    };
    let mut s = thread_server();
    s.workspace.set_later_tracking(true);
    let t0 = Instant::now();
    let at = |secs: u64| t0 + Duration::from_secs(secs);
    assert!(later(&mut s, true, at(0)).is_none(), "not live");
    go_live(&mut s);
    s.workspace
        .set_message_starred(&msg("m1", "a", 1_000), true);
    let l = later(&mut s, false, at(0)).unwrap();
    assert!(!l.delta);
    assert_eq!(ids(&l), ["m1"]);
    assert!(later(&mut s, false, at(120)).is_none(), "unchanged");
    s.workspace
        .set_message_starred(&msg("m2", "a", 2_000), true);
    let l = later(&mut s, false, at(120)).unwrap();
    assert!(l.delta);
    assert_eq!(ids(&l), ["m2"]);
    assert!(l.removed.is_empty());
    s.workspace
        .set_message_starred(&msg("m3", "a", 3_000), true);
    assert!(later(&mut s, false, at(150)).is_none(), "within a minute");
    let l = later(&mut s, false, at(180)).unwrap();
    assert!(l.delta);
    assert_eq!(ids(&l), ["m3"]);
    s.workspace
        .set_message_starred(&msg("m1", "a", 1_000), false);
    let l = later(&mut s, false, at(240)).unwrap();
    assert!(l.delta);
    assert!(l.messages.is_empty());
    assert_eq!(l.removed, ["m1"]);
    let l = later(&mut s, true, at(241)).unwrap();
    assert!(!l.delta, "a full write");
    assert_eq!(ids(&l), ["m2", "m3"]);
}

/// While the cache is shown or the server is not connected, a timeline
/// opened without its first page (in the changes the pass sees, not seeded)
/// asks for its cached rows, once per timeline instance; rows for an older
/// instance seed nothing.
#[tokio::test(flavor = "multi_thread")]
async fn opened_timelines_ask_for_their_cached_rows_once_per_instance() {
    let mut e = Env::new();
    earlier_run(
        &e.dir,
        UID,
        cached_rooms(&["a", "b", "c"]),
        vec![
            CachedTimeline {
                key: TimelineKey::room("a"),
                parent: None,
                messages: vec![msg("c1", "a", 5_000), msg("c2", "a", 6_000)],
            },
            CachedTimeline {
                key: TimelineKey::thread("a", "t1"),
                parent: Some(parent("t1", "a", 4_000)),
                messages: vec![reply("r1", "a", "t1", 7_000)],
            },
        ],
    );
    e.open().await;
    assert!(e.s().workspace.from_cache());
    e.ws().take_changes();
    let seeded = |e: &Env, rid: &str| e.s().workspace.timeline(rid).unwrap().has_seeded();

    e.ws().open_room("a");
    e.ws().open_thread("a", "t1");
    let asked = e.seeds().await;
    assert_eq!(asked.len(), 2);
    for m in asked {
        let _ = update(&mut e.app, m);
    }
    let ids: Vec<&str> = e
        .s()
        .workspace
        .timeline("a")
        .unwrap()
        .messages()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(ids, ["c1", "c2"]);
    let t = e.s().workspace.thread("t1").unwrap();
    assert!(t.has_seeded());
    assert!(t.messages().any(|m| m.id == "r1"));
    // Seeded: not asked again.
    e.ws().open_room("a");
    assert!(e.seeds().await.is_empty());
    // Nothing cached: asked once for this instance.
    e.ws().open_room("b");
    assert_eq!(e.seeds().await.len(), 1);
    e.ws().open_room("b");
    assert!(e.seeds().await.is_empty(), "once per instance");
    // Only what the pass sees changed.
    e.ws().open_room("c");
    e.ws().take_changes();
    assert!(e.seeds().await.is_empty());
    // A new instance asks again; rows for the old one seed nothing.
    e.ws().close_room("a");
    e.ws().open_room("a");
    let old = e.seeds().await;
    assert_eq!(old.len(), 1);
    e.ws().close_room("a");
    e.ws().open_room("a");
    for m in old {
        let _ = update(&mut e.app, m);
    }
    assert!(!seeded(&e, "a"), "an older instance's rows");
    let asked = e.seeds().await;
    assert_eq!(asked.len(), 1);
    for m in asked {
        let _ = update(&mut e.app, m);
    }
    assert!(seeded(&e, "a"));

    // Live and connected they are asked too, not for a room without a
    // subscription; so they are when disconnected again.
    load_initial(e.ws(), &["a", "b", "c"]);
    e.ws().apply_connection(ConnectionState::Connected);
    assert!(!e.s().workspace.from_cache());
    e.ws().take_changes();
    e.ws().close_room("b");
    e.ws().open_room("b");
    assert_eq!(e.seeds().await.len(), 1, "connected");
    e.ws().open_room("not-mine");
    assert!(e.seeds().await.is_empty(), "not a member");
    e.ws().apply_connection(ConnectionState::Disconnected);
    e.ws().close_room("b");
    e.ws().open_room("b");
    assert_eq!(e.seeds().await.len(), 1, "disconnected");
}

/// Connected, no more saved rows are shown than a page brings.
#[tokio::test(flavor = "multi_thread")]
async fn a_live_room_gets_a_page_of_saved_rows() {
    let mut l = Live::new(&[]).await;
    for (live, count) in [(true, 50), (false, 80)] {
        l.e.ws().close_room("a");
        if !live {
            l.connection(ConnectionState::Disconnected);
        }
        assert_eq!(online(l.e.s()), live);
        l.e.ws().open_room("a");
        let messages = (0..80).map(|i| msg(&format!("m{i}"), "a", 5_000 + i));
        l.seed(messages.collect());
        let t = l.e.s().workspace.timeline("a").unwrap();
        assert_eq!(t.len(), count);
        assert_eq!(t.newest().unwrap().id, "m79");
    }
}

/// An encrypted room's saved rows are read in the very update that brings
/// them, as offline: with the key as their text, without it locked.
#[tokio::test(flavor = "multi_thread")]
async fn saved_rows_of_an_encrypted_room_are_shown_as_offline() {
    for connected in [false, true] {
        let mut l = Live::new(&[]).await;
        let mgr = start_encrypting(&mut l, false).await;
        let good = {
            let content = mgr.encrypt_outgoing("a", "the text").unwrap().content;
            let mut m = msg("good", "a", 5_000);
            m.t = Some("e2e".into());
            m.msg = String::new();
            m.content = Some(content);
            m
        };
        // Not what its key opens.
        let mut foreign = good.clone();
        foreign.id = "foreign".into();
        foreign.content.as_mut().unwrap()["ciphertext"] = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into();
        l.e.ws().close_room("a");
        if !connected {
            l.connection(ConnectionState::Disconnected);
        }
        l.e.ws().open_room("a");
        l.seed(vec![good, foreign]);
        let t = l.e.s().workspace.timeline("a").unwrap();
        assert!(t.shows_cached(), "{connected}");
        let shown = |id: &str| &t.get(id).unwrap().message;
        assert_eq!(shown("good").msg, "the text", "{connected}");
        assert!(crate::e2e::shown::is_decrypted(shown("good")));
        assert!(crate::e2e::shown::undecrypted(shown("foreign")));
    }
}

/// An open that arrives for another account, or after the account signed
/// out, is dropped: nothing of it is installed or shown.
#[tokio::test(flavor = "multi_thread")]
async fn an_open_for_another_account_or_after_sign_out_is_dropped() {
    let mut e = Env::new();
    let other = e.tmp.path().join("other");
    earlier_run(&other, "other", cached_rooms(&["z"]), Vec::new());
    let r = CacheHandle::open(other, "other".into(), None).await;
    let _ = e.opened("other", r.map_err(|x| x.to_string()));
    assert!(!e.s().cache.is_open());
    assert!(e.s().cache.is_opening(), "still waiting for its own");
    assert!(!e.s().workspace.from_cache());
    assert!(e.s().workspace.room("z").is_none());

    earlier_run(&e.dir, UID, cached_rooms(&["z"]), Vec::new());
    e.sm().credentials = None;
    let r = CacheHandle::open(e.dir.clone(), UID.into(), None).await;
    let _ = e.opened(UID, r.map_err(|x| x.to_string()));
    assert!(!e.s().cache.is_open());
    assert!(e.s().workspace.room("z").is_none());
    assert!(e.dir.exists(), "not purged: kept");
}

/// A cache that cannot be opened is not tried again in this run (its
/// outbox and scheduled messages are not kept on disk).
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_open_is_not_tried_again_in_this_run() {
    let mut e = Env::new();
    let _ = e.opened(UID, Err("boom".into()));
    assert!(!e.s().cache.is_opening() && !e.s().cache.is_open());
    assert!(!e.s().cache.persists(&e.app.offline));
    for _ in 0..2 {
        let _ = e.pass();
        assert!(!e.s().cache.is_opening(), "not opened again");
    }
    let _ = e.app.update(Message::Noop);
    assert!(!e.s().cache.is_opening(), "not opened again");
}

/// A cache purged (sign-out) while it was opening is deleted again when
/// the late open arrives (the open recreated it).
#[tokio::test(flavor = "multi_thread")]
async fn a_cache_purged_while_opening_is_deleted_when_the_open_arrives() {
    let mut e = Env::new();
    let sid = e.sid.clone();
    outputs(purge(&mut e.app, &sid)).await;
    assert!(!e.s().cache.is_opening());
    let r = CacheHandle::open(e.dir.clone(), UID.into(), None).await;
    assert!(e.dir.exists());
    outputs(e.opened(UID, r.map_err(|x| x.to_string()))).await;
    let dir = e.dir.clone();
    wait_until("the late open's directory is deleted", || !dir.exists()).await;
    assert!(!e.s().cache.is_open());
}

/// A policy close queues the thread and Later data (live) and drops the
/// handle; the next pass opens the cache again and takes the outbox back.
#[tokio::test(flavor = "multi_thread")]
async fn a_policy_close_writes_later_and_the_next_pass_opens_again() {
    let mut e = Env::new();
    e.open().await;
    let ws = e.ws();
    ws.set_later_tracking(true);
    load_initial(ws, &["a"]);
    let pending = ws.new_local_message("a", "offline text", None, false);
    let id = pending.id.clone();
    ws.add_pending(pending);
    e.pass_and_take();
    e.flush();
    assert!(e.s().cache.is_queued(&id));
    // Within a minute of the last write: not written by a pass.
    e.ws().set_message_starred(&msg("m1", "a", 1_000), true);
    e.pass_and_take();
    e.flush();
    assert!(e.stored().later.messages.is_empty());

    close(e.sm());
    assert!(!e.s().cache.is_open() && !e.s().cache.is_queued(&id));
    let db_dir = e.dir.clone();
    wait_until("the close's batch is written", || {
        CacheDb::open(&db_dir, UID)
            .and_then(|(db, _)| db.load_state())
            .is_ok_and(|s| s.later.messages.iter().any(|m| m.id == "m1"))
    })
    .await;

    let task = e.pass();
    assert!(e.s().cache.is_opening());
    for m in outputs(task).await {
        if let Message::Cache(m) = m {
            let _ = update(&mut e.app, m);
        }
    }
    assert!(e.s().cache.is_open());
    e.pass_and_take();
    e.flush();
    assert!(e.s().cache.is_queued(&id), "the outbox is back");
    assert_eq!(e.db().load_outbox().unwrap().len(), 1);
}

/// No open starts: the pass asks for nothing and the cache is not opening.
async fn no_open(e: &mut Env, what: &str) {
    let task = e.pass();
    assert!(!e.s().cache.is_opening(), "{what}");
    assert!(outputs(task).await.is_empty(), "{what}");
}

/// The one deletion `task` reports (`Msg::Deleted`), successful.
async fn deletion(task: Task<Message>) -> Message {
    let mut out = outputs(task).await;
    assert_eq!(out.len(), 1);
    let m = out.remove(0);
    assert!(matches!(m, Message::Cache(Msg::Deleted(_, Ok(())))));
    m
}

/// The one deletion `task` reports (`Msg::Deleted`) while the test holds the
/// directory's database open (an open in flight): Windows refuses to delete
/// a file another handle holds (a sharing violation or access denied, after
/// `destroy`'s retries), other systems delete it.
async fn deletion_while_open(task: Task<Message>) -> Message {
    let mut out = outputs(task).await;
    assert_eq!(out.len(), 1);
    let m = out.remove(0);
    match &m {
        Message::Cache(Msg::Deleted(_, Ok(()))) => {}
        Message::Cache(Msg::Deleted(_, Err(e)))
            if cfg!(windows) && (e.contains("(os error 32)") || e.contains("(os error 5)")) => {}
        Message::Cache(Msg::Deleted(_, r)) => panic!("the deletion: {r:?}"),
        _ => panic!("not a deletion"),
    }
    m
}

/// Signing out and in again as the same account while the first open is
/// in flight: no second open starts while the directory is busy; the
/// first open arrives late and is not installed (nothing of the cache is
/// applied, its outbox is not restored) but destroyed; once that deletion
/// reported, the app's pass opens the cache again and it is the one kept.
#[tokio::test(flavor = "multi_thread")]
async fn signing_in_again_during_an_open_keeps_the_installed_cache() {
    let mut e = Env::new();
    let sid = e.sid.clone();
    let (mut db, _) = CacheDb::open(&e.dir, UID).unwrap();
    db.write(Batch {
        full: Some(Box::new(cached_rooms(&["z"]))),
        outbox: Some(vec![OutboxEntry {
            message: msg("q1", "z", 5),
            queued: true,
            maybe_sent: false,
            error: None,
            send_at: None,
            scheduled: false,
            reactions: Vec::new(),
        }]),
        ..Default::default()
    })
    .unwrap();
    drop(db);
    // The first open has read the cache; signed out before it arrives and
    // signed in again at once.
    let first = CacheHandle::open(e.dir.clone(), UID.into(), None).await;
    let purged = purge(&mut e.app, &sid);
    no_open(&mut e, "busy: the purge's deletion runs").await;
    // `first` holds the database open (see `deletion_while_open`).
    let _ = e.app.update(deletion_while_open(purged).await);
    no_open(&mut e, "busy: the late open is awaited").await;

    let destroy = e.opened(UID, first.map_err(|x| x.to_string()));
    assert!(!e.s().cache.is_open() && !e.s().cache.is_opening());
    assert!(!e.s().workspace.from_cache());
    assert!(e.s().workspace.room("z").is_none());
    assert!(!e.s().cache.is_queued("q1"), "the outbox is not restored");
    assert_eq!(e.s().workspace.outbox_items().count(), 0);
    no_open(&mut e, "busy: the late open's deletion runs").await;
    let done = deletion(destroy).await;
    assert!(!e.dir.exists(), "the late open destroyed");
    // The app's pass after the report opens the cache.
    let _ = e.app.update(done);
    assert!(e.s().cache.is_opening());
    e.open().await;
    assert!(!e.s().workspace.from_cache() && !e.s().cache.is_queued("q1"));

    load_initial(e.ws(), &["a"]);
    e.pass_and_take();
    e.flush();
    assert!(
        e.dir.join("cache.sqlite").exists(),
        "the installed cache's file"
    );
    assert_eq!(e.stored_unread("a"), Some(0), "a write lands in it");
}

/// Deleting a signed-out account's cache does not delete the cache a new
/// sign-in opens in the same directory: no open starts while the deletion
/// runs; after it reported, the app's pass opens and the file stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_purge_does_not_delete_the_cache_of_the_next_sign_in() {
    let mut e = Env::new();
    e.open().await;
    let sid = e.sid.clone();
    let purged = purge(&mut e.app, &sid);
    no_open(&mut e, "busy: the deletion runs").await;
    let done = deletion(purged).await;
    no_open(&mut e, "busy until it reported").await;
    let _ = e.app.update(done);
    assert!(e.s().cache.is_opening());
    e.open().await;
    load_initial(e.ws(), &["a"]);
    e.pass_and_take();
    e.flush();
    assert!(
        e.dir.join("cache.sqlite").exists(),
        "the new sign-in's cache file"
    );
    assert_eq!(e.stored_unread("a"), Some(0));
}

/// "Clear" deletes the directory of a signed-out account's cache itself and
/// keeps it busy until it finished: a sign-in meanwhile does not open it.
#[tokio::test(flavor = "multi_thread")]
async fn a_cleared_directory_is_not_opened_until_the_clear_finished() {
    let mut e = Env::new();
    e.open().await;
    let sid = e.sid.clone();
    let creds = e.sm().credentials.take();
    let purged = purge(&mut e.app, &sid);
    let _ = e.app.update(deletion(purged).await);
    assert!(!e.app.offline.purged.busy(&e.dir));
    let clear = clear_all(&mut e.app);
    e.sm().credentials = creds;
    no_open(&mut e, "busy: Clear deletes it").await;
    let cleared = outputs(clear).await;
    no_open(&mut e, "busy until `Msg::Cleared`").await;
    assert_eq!(cleared.len(), 1);
    for m in cleared {
        let _ = e.app.update(m);
    }
    assert!(e.s().cache.is_opening(), "the app's pass opens it");
}

/// A second "Clear" while one is in flight does nothing: it yields no
/// message and marks nothing, so the directory stays busy until the first
/// `Msg::Cleared` and is free after it.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_clear_while_one_runs_does_nothing() {
    let mut e = Env::new();
    e.open().await;
    let sid = e.sid.clone();
    e.sm().credentials = None;
    let purged = purge(&mut e.app, &sid);
    let _ = e.app.update(deletion(purged).await);
    let first = clear_all(&mut e.app);
    let second = clear_all(&mut e.app);
    assert!(outputs(second).await.is_empty());
    assert_eq!(e.app.offline.clearing_dirs, [e.dir.clone()]);
    assert!(e.app.offline.purged.busy(&e.dir));
    let cleared = outputs(first).await;
    assert!(e.app.offline.purged.busy(&e.dir), "until `Msg::Cleared`");
    assert_eq!(cleared.len(), 1);
    for m in cleared {
        let _ = e.app.update(m);
    }
    assert!(!e.app.offline.purged.busy(&e.dir));
    assert!(!e.app.offline.clearing);
}

/// A server removed while its purged open is in flight: the late open
/// arrives for no server and is deleted again (one `Msg::Deleted`); after
/// both deletions reported the directory is free.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_open_of_a_removed_server_is_deleted() {
    let mut e = Env::new();
    let sid = e.sid.clone();
    let late = CacheHandle::open(e.dir.clone(), UID.into(), None).await;
    let purged = purge(&mut e.app, &sid);
    e.app.servers.remove(&sid);
    // `late` holds the database open (see `deletion_while_open`).
    let first = deletion_while_open(purged).await;
    let task = update(
        &mut e.app,
        Msg::Opened(
            sid.clone(),
            UID.into(),
            Box::new(late.map_err(|x| x.to_string())),
        ),
    );
    let second = deletion(task).await;
    assert!(!e.dir.exists(), "the late open deleted");
    assert!(e.app.offline.purged.busy(&e.dir));
    for m in [first, second] {
        let Message::Cache(m) = m else { unreachable!() };
        let _ = update(&mut e.app, m);
    }
    assert!(!e.app.offline.purged.busy(&e.dir));
}

// --- a message sent while the connection breaks: typed into the composer of
// a real app with a real session, against a server that fails as told ---

/// What the server does with one `chat.sendMessage`.
#[derive(Clone, Copy)]
enum Answer {
    Store,
    /// The connection breaks before the message is read.
    Reset,
    /// The message is stored, the connection breaks before the answer.
    StoreAndReset,
    /// The message is stored, the connection breaks within the answer.
    StoreAndCut,
    /// The server is down behind its proxy.
    BadGateway,
    Refuse,
    /// The rate limit turned it away.
    Limit,
    /// Nothing comes until [`Live::release`], then the connection breaks.
    Hang,
    /// The message is stored, its answer comes at [`Live::release`].
    Late,
    /// Refused at [`Live::release`].
    LateRefuse,
}

/// What the server does with one `chat.getMessage`.
#[derive(Clone, Copy)]
enum Look {
    /// The server is down behind its proxy.
    BadGateway,
    /// The message was deleted, and the server keeps such messages.
    Hidden,
    /// The message as stored, at [`Live::release`].
    Late,
}

#[derive(Default)]
struct Chat {
    /// The answers to the next sends; [`Answer::Store`] once empty.
    plan: std::collections::VecDeque<Answer>,
    /// The answers to the next look-ups; the message as stored once empty.
    looks: std::collections::VecDeque<Look>,
    /// `chat.syncMessages` is refused.
    no_sync: bool,
    /// `chat.react` is refused.
    no_react: bool,
    /// The request being answered is held back ([`Answer::Hang`]).
    hang: bool,
    /// Texts and messages in the order they were stored.
    stored: Vec<serde_json::Value>,
    /// `send <text>`, `get <id>`, `sync`.
    calls: Vec<String>,
    /// The bodies of the sends.
    bodies: Vec<String>,
    /// The answers to the next `chat.update`, `commands.run` and
    /// `rooms.media`; [`Answer::Store`] once empty.
    edits: std::collections::VecDeque<Answer>,
    commands: std::collections::VecDeque<Answer>,
    files: std::collections::VecDeque<Answer>,
    /// The same of `rooms.mediaConfirm`; what it posted, which
    /// `chat.syncMessages` gives.
    confirms: std::collections::VecDeque<Answer>,
    posted: Vec<serde_json::Value>,
    /// The next answers of `chat.syncMessages` are held back.
    late_syncs: usize,
    /// `rooms.history` has one message, `bobs`.
    news: bool,
    /// So many requests to mark a room unread are too many.
    limits: usize,
}

/// What an [`Answer`] is to a request that is neither a send nor a look-up.
enum Planned {
    Done,
    Broken,
    Error(u16, &'static str),
}

impl Chat {
    fn texts(&self) -> Vec<&str> {
        self.stored
            .iter()
            .map(|m| m["msg"].as_str().unwrap_or_default())
            .collect()
    }

    fn count(&self, call: &str) -> usize {
        self.calls.iter().filter(|c| c.starts_with(call)).count()
    }

    fn planned(&mut self, plan: Option<Answer>) -> Planned {
        let plan = plan.unwrap_or(Answer::Store);
        self.hang = matches!(plan, Answer::Hang | Answer::Late | Answer::LateRefuse);
        match plan {
            Answer::Reset | Answer::Hang => Planned::Broken,
            Answer::BadGateway => Planned::Error(502, "<html></html>"),
            Answer::Refuse | Answer::LateRefuse => Planned::Error(400, "error-not-allowed"),
            Answer::Limit => Planned::Error(429, "error-too-many-requests"),
            _ => Planned::Done,
        }
    }

    /// The body of an answer (`None`: the connection breaks) and whether it
    /// is cut.
    fn answer(&mut self, path: &str, body: &str) -> Option<(u16, String, bool)> {
        let error = |status, e: &str| {
            let body = serde_json::json!({"success": false, "error": e});
            Some((status, body.to_string(), false))
        };
        if path.contains("chat.sendMessage") {
            let v: serde_json::Value = serde_json::from_str(body).unwrap();
            let m = v["message"].clone();
            let text = m["msg"].as_str().unwrap_or_default();
            self.calls.push(format!("send {text}"));
            self.bodies.push(body.to_owned());
            let plan = self.plan.pop_front().unwrap_or(Answer::Store);
            match plan {
                Answer::Reset => return None,
                Answer::BadGateway => return Some((502, "<html></html>".into(), false)),
                Answer::Refuse => return error(403, "error-not-allowed"),
                Answer::Limit => return error(429, "error-too-many-requests"),
                Answer::Hang => {
                    self.hang = true;
                    return None;
                }
                Answer::Late => self.hang = true,
                Answer::LateRefuse => {
                    self.hang = true;
                    return error(403, "error-not-allowed");
                }
                Answer::Store | Answer::StoreAndReset | Answer::StoreAndCut => {}
            }
            // As the server: a second message with an id fails.
            if self.stored.iter().any(|s| s["_id"] == m["_id"]) {
                return error(400, "duplicate");
            }
            let mut m = m;
            m["u"] = serde_json::json!({"_id": UID, "username": UID});
            m["ts"] = serde_json::json!(RcDate::now().to_iso());
            m["_updatedAt"] = m["ts"].clone();
            self.stored.push(m.clone());
            let ok = serde_json::json!({"success": true, "message": m}).to_string();
            return match plan {
                Answer::StoreAndReset => None,
                Answer::StoreAndCut => Some((200, ok, true)),
                _ => Some((200, ok, false)),
            };
        }
        if path.contains("chat.update") {
            let v: serde_json::Value = serde_json::from_str(body).unwrap();
            let text = v["text"].as_str().unwrap_or_default();
            self.calls.push(format!("update {text}"));
            let plan = self.edits.pop_front();
            return match self.planned(plan) {
                Planned::Broken => None,
                Planned::Error(status, e) => error(status, e),
                Planned::Done => {
                    let m = self.stored.iter_mut().find(|m| m["_id"] == v["msgId"]);
                    let Some(m) = m else {
                        return error(400, "error-invalid-message");
                    };
                    m["msg"] = v["text"].clone();
                    m["_updatedAt"] = serde_json::json!(RcDate::now().to_iso());
                    let ok = serde_json::json!({"success": true, "message": m});
                    Some((200, ok.to_string(), false))
                }
            };
        }
        if path.contains("commands.list") {
            let ok = r#"{"success":true,"commands":[{"command":"topic"}],"offset":0,"count":1,"total":1}"#;
            return Some((200, ok.into(), false));
        }
        if path.contains("commands.run") {
            let v: serde_json::Value = serde_json::from_str(body).unwrap();
            self.calls
                .push(format!("command {}", v["params"].as_str().unwrap()));
            let plan = self.commands.pop_front();
            return match self.planned(plan) {
                Planned::Broken => None,
                Planned::Error(status, e) => error(status, e),
                Planned::Done => Some((200, r#"{"success":true}"#.into(), false)),
            };
        }
        if path.contains("rooms.mediaConfirm") {
            self.calls.push(format!("confirm {body}"));
            let (rid, file) = path
                .split_once("rooms.mediaConfirm/")
                .unwrap()
                .1
                .split_once('/')
                .unwrap();
            let m = serde_json::json!({"_id": format!("m-{file}"), "rid": rid, "msg": "",
                "ts": RcDate::now().to_iso(), "u": {"_id": UID, "username": UID},
                "file": {"_id": file, "name": "n"}});
            let ok = serde_json::json!({"success": true, "message": m});
            let plan = self.confirms.pop_front();
            let lost = matches!(plan, Some(Answer::StoreAndReset));
            return match self.planned(plan) {
                Planned::Broken => None,
                Planned::Error(status, e) => error(status, e),
                Planned::Done => {
                    self.posted.push(m);
                    (!lost).then(|| (200, ok.to_string(), false))
                }
            };
        }
        if path.contains("rooms.media/") {
            self.calls.push(format!("file {body}"));
            let id = format!("f{}", self.count("file"));
            let plan = self.files.pop_front();
            return match self.planned(plan) {
                Planned::Broken => None,
                Planned::Error(status, e) => error(status, e),
                Planned::Done => {
                    let ok = serde_json::json!({"success": true, "file": {"_id": id, "url": "/f"}});
                    Some((200, ok.to_string(), false))
                }
            };
        }
        if let Some((_, id)) = path.split_once("chat.getMessage?msgId=") {
            self.calls.push(format!("get {id}"));
            let look = self.looks.pop_front();
            if let Some(Look::BadGateway) = look {
                return Some((502, "<html></html>".into(), false));
            }
            self.hang = matches!(look, Some(Look::Late));
            return match self.stored.iter().find(|m| m["_id"] == id) {
                Some(m) => {
                    let mut m = m.clone();
                    if let Some(Look::Hidden) = look {
                        m["_hidden"] = true.into();
                    }
                    let ok = serde_json::json!({"success": true, "message": m});
                    Some((200, ok.to_string(), false))
                }
                None => error(400, "not found"),
            };
        }
        if path.contains("chat.syncMessages") {
            self.calls.push("sync".into());
            if self.no_sync {
                return error(400, "refused");
            }
            self.hang = self.late_syncs > 0;
            self.late_syncs = self.late_syncs.saturating_sub(1);
            let ok = serde_json::json!({"success": true,
                "result": {"updated": self.posted, "deleted": []}});
            return Some((200, ok.to_string(), false));
        }
        if path.contains("chat.react") {
            let v: serde_json::Value = serde_json::from_str(body).unwrap();
            let (id, emoji) = (&v["messageId"], &v["emoji"]);
            assert!(self.stored.iter().any(|m| m["_id"] == *id));
            self.calls
                .push(format!("react {}", emoji.as_str().unwrap()));
            if self.no_react {
                return error(403, "error-not-allowed");
            }
            return Some((200, r#"{"success":true}"#.into(), false));
        }
        if self.news && path.contains("rooms.history") {
            let m = serde_json::json!({"_id": "bobs", "rid": "a", "msg": "news",
                "ts": RcDate::from_millis(5_000).unwrap().to_iso(),
                "u": {"_id": "bob", "username": "bob"}});
            let ok = serde_json::json!({"success": true, "messages": [m]});
            return Some((200, ok.to_string(), false));
        }
        if path.contains("subscriptions.unread") {
            let v: serde_json::Value = serde_json::from_str(body).unwrap();
            let id = v["firstUnreadMessage"]["_id"].as_str().unwrap();
            if self.limits > 0 {
                self.limits -= 1;
                self.calls.push("too many".into());
                return error(429, "error-too-many-requests");
            }
            self.calls.push(format!("unread {id}"));
            return Some((200, r#"{"success":true}"#.into(), false));
        }
        if path.contains("/api/v1/me") {
            let ok = serde_json::json!({"success": true, "_id": UID, "username": UID});
            return Some((200, ok.to_string(), false));
        }
        error(400, "not here")
    }
}

type SharedChat = Arc<Mutex<Chat>>;
type Gate = Arc<tokio::sync::Semaphore>;

async fn chat_server(plan: &[Answer]) -> (ServerUrl, SharedChat, Gate) {
    let chat = SharedChat::default();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    chat.lock().unwrap().plan.extend(plan);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (shared, held) = (chat.clone(), gate.clone());
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            tokio::spawn(serve_chat(sock, shared.clone(), held.clone()));
        }
    });
    let url = ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    (url, chat, gate)
}

async fn serve_chat(mut sock: tokio::net::TcpStream, chat: SharedChat, gate: Gate) {
    let mut head = [0u8; 16];
    let n = sock.peek(&mut head).await.unwrap_or(0);
    if head[..n].starts_with(b"GET /websocket") || head[..n].starts_with(b"GET /sockjs") {
        return crate::workspace::service_sync::tests::serve_ddp(sock).await;
    }
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let (path, body) = loop {
        match sock.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
        let text = String::from_utf8_lossy(&buf);
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        let len = head
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .map_or(0, |(_, v)| v.trim().parse::<usize>().unwrap());
        if body.len() >= len {
            let path = head.split_whitespace().nth(1).unwrap_or_default();
            break (path.to_owned(), body.to_owned());
        }
    };
    let (answer, hang) = {
        let mut chat = chat.lock().unwrap();
        let answer = chat.answer(&path, &body);
        (answer, std::mem::take(&mut chat.hang))
    };
    if hang {
        gate.acquire().await.unwrap().forget();
    }
    let Some((status, body, cut)) = answer else {
        return;
    };
    let shown = if cut {
        &body[..body.len() / 2]
    } else {
        &body[..]
    };
    // Only read with a 429; longer than a hold.
    let reset = RcDate::now().timestamp_millis() + 6_000;
    let resp = format!(
        "HTTP/1.1 {status} X\r\nx-ratelimit-reset: {reset}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{shown}",
        body.len()
    );
    let _ = sock.write_all(resp.as_bytes()).await;
}

/// An [`Env`] whose tasks run and whose app gets what they produce.
struct Live {
    e: Env,
    url: ServerUrl,
    chat: SharedChat,
    gate: Gate,
    tx: tokio::sync::mpsc::UnboundedSender<Message>,
    rx: tokio::sync::mpsc::UnboundedReceiver<Message>,
}

impl Live {
    /// Signed in, connected, rooms `a` and `b` loaded, `a` open.
    async fn new(plan: &[Answer]) -> Self {
        let (url, chat, gate) = chat_server(plan).await;
        let mut e = Env::new();
        e.open().await;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut l = Self {
            e,
            url,
            chat,
            gate,
            tx,
            rx,
        };
        l.connect().await;
        l
    }

    async fn connect(&mut self) {
        let session = crate::workspace::service_sync::tests::session_of(&self.url).await;
        load_initial(self.e.ws(), &["a", "b"]);
        self.e.sm().session = Some(session);
        self.connection(ConnectionState::Connected);
        let sid = self.e.sid.clone();
        let task = self.e.app.open_room(&sid, "a");
        self.run(task);
    }

    fn connection(&mut self, c: ConnectionState) {
        self.e.ws().apply_connection(c);
    }

    fn run(&self, task: Task<Message>) {
        if let Some(mut s) = iced_runtime::task::into_stream(task) {
            let tx = self.tx.clone();
            tokio::spawn(async move {
                while let Some(a) = s.next().await {
                    if let iced_runtime::Action::Output(m) = a {
                        let _ = tx.send(m);
                    }
                }
            });
        }
    }

    fn update(&mut self, m: Message) {
        let task = self.e.app.update(m);
        self.run(task);
    }

    /// A press of Return comes when the field has stood still for a while.
    fn compose(&mut self, m: crate::room::composer::Message) {
        if let Some(r) = self.e.sm().rooms.get_mut("a") {
            r.composer.rested();
        }
        self.compose_at_once(m);
    }

    fn compose_at_once(&mut self, m: crate::room::composer::Message) {
        let (sid, epoch) = (self.e.sid.clone(), self.e.s().generation);
        let m = crate::room::Message::Composer(m);
        self.update(Message::Room(sid, epoch, "a".into(), m));
    }

    /// Types `text` in room `a` and presses Enter.
    fn send(&mut self, text: &str) {
        use iced::widget::text_editor::{Action, Edit};
        for c in text.chars() {
            self.compose(crate::room::composer::Message::Editor(Action::Edit(
                Edit::Insert(c),
            )));
        }
        self.compose(crate::room::composer::Message::Send);
    }

    /// "Retry" or "Send now" on the row of the message with `text`.
    fn again(&mut self, text: &str) {
        let id = self.item(text).unwrap().message.id;
        let (sid, epoch) = (self.e.sid.clone(), self.e.s().generation);
        let m = crate::room::Message::Timeline(crate::room::timeline::Message::Item(
            crate::room::timeline::ItemMsg::Retry(id),
        ));
        self.update(Message::Room(sid, epoch, "a".into(), m));
    }

    fn item(&self, text: &str) -> Option<rustket_core::timeline::TimelineItem> {
        self.e
            .s()
            .workspace
            .outbox_items()
            .find(|i| i.message.msg == text)
            .cloned()
    }

    fn waits(&self, text: &str) -> bool {
        self.item(text).is_some_and(|i| i.is_waiting())
    }

    fn unsent(&self, text: &str) -> bool {
        self.item(text).is_some_and(|i| i.is_unsent())
    }

    /// Runs the app until `ok` holds.
    async fn until(&mut self, what: &str, ok: impl Fn(&Self) -> bool) {
        let end = tokio::time::Instant::now() + WAIT;
        while !ok(self) {
            let states: Vec<_> = self
                .e
                .s()
                .workspace
                .outbox_items()
                .map(|i| (i.message.msg.clone(), i.state.clone()))
                .collect();
            let calls = self.chat.lock().unwrap().calls.clone();
            let m = tokio::time::timeout_at(end, self.rx.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out: {what}; {states:?}; {calls:?}"));
            self.update(m.unwrap());
        }
    }

    /// Waits until the server got `call` (the app gets no message then).
    async fn until_called(&self, call: &str) {
        wait_until(call, || self.count(call) == 1).await;
    }

    async fn until_sent(&mut self) {
        self.until("everything is sent", |l| {
            l.e.s().workspace.outbox_items().count() == 0
        })
        .await;
    }

    /// The wait before the next try is over.
    fn retry_due(&mut self) {
        assert!(self.retry_pending(), "no wait to end");
        let c = &mut self.e.sm().cache;
        c.retry.clear();
        c.paused = None;
        self.update(Message::Noop);
    }

    fn retry_pending(&self) -> bool {
        self.e.s().cache.retry_at(0).is_some()
    }

    fn waiting(&self, text: &str) -> Option<WaitFor> {
        self.item(text).and_then(|i| i.waiting())
    }

    /// One hanging request ends.
    fn release(&self) {
        self.gate.add_permits(1);
    }

    fn event(&mut self, e: rocketchat::SessionEvent) {
        let (sid, epoch) = (self.e.sid.clone(), self.e.s().generation);
        let e = crate::session::ServerEvent::Event(Box::new(e));
        self.update(Message::Server(sid, epoch, e.into()));
    }

    /// The session loses its connection.
    fn lost(&mut self) {
        // As the session does, before it tells.
        self.e.s().session.as_ref().unwrap().rest().renew();
        self.event(rocketchat::SessionEvent::Connection(
            rocketchat::session::ConnectionState::Connecting,
        ));
    }

    /// The connection is back, and a resync runs.
    fn back(&mut self) {
        self.event(rocketchat::SessionEvent::Resync {
            reason: rocketchat::session::ResyncReason::Reconnected,
            complete: true,
        });
        assert!(online(self.e.s()) && !self.e.s().workspace.is_up_to_date());
    }

    /// That resync's delta arrives.
    fn resynced(&mut self, delta: rustket_core::sync::DeltaData) {
        let (sid, epoch, link) = {
            let s = self.e.s();
            assert!(s.syncing, "a resync runs");
            (s.id.clone(), s.generation, s.sync_run.link)
        };
        let delta = Ok(Box::new(delta));
        self.update(Message::Resynced(sid, epoch, link, delta, Vec::new()));
        assert!(self.e.s().workspace.is_up_to_date());
    }

    fn reconnect(&mut self) {
        self.lost();
        self.back();
        self.resynced(Default::default());
    }

    fn sending(&self, text: &str) -> bool {
        self.item(text)
            .is_some_and(|i| i.state == DeliveryState::Sending)
    }

    /// E2E is on, the server takes plaintext in encrypted rooms, and this device has no
    /// key of any.
    async fn allow_plaintext(&mut self) {
        for id in ["E2E_Enable", "E2E_Allow_Unencrypted_Messages"] {
            self.setting(id, true);
        }
        self.lose_keys().await;
    }

    async fn lose_keys(&mut self) {
        let mgr = crate::e2e::shown::tests::locked_manager().await;
        crate::e2e::tests::install(self.e.sm(), mgr);
    }

    /// The person answers the open question of room `a`, if there is one.
    fn agree(&mut self) -> bool {
        let ws = self.e.ws();
        rustket_core::e2e::memory::Why::ALL
            .into_iter()
            .any(|why| ws.agree_to_readable("a", why))
    }

    /// The saved rows of room "a", read for the timeline open now.
    fn seed(&mut self, messages: Vec<RcMessage>) {
        let rows = CachedTimeline {
            key: TimelineKey::room("a"),
            parent: None,
            messages,
        };
        let epoch = self.e.s().workspace.timeline("a").unwrap().epoch();
        let (sid, key) = (self.e.sid.clone(), rows.key.clone());
        let seed = Msg::Timeline(sid, key, epoch, Some(Box::new(rows)));
        let _ = self.e.app.update(Message::Cache(seed));
    }

    fn setting(&mut self, id: &str, value: bool) {
        let setting = rocketchat::models::Setting {
            id: id.into(),
            value: value.into(),
            ..Default::default()
        };
        self.e.ws().apply_setting(Change::Updated, setting);
    }

    fn encrypt_room(&mut self) {
        self.e.ws().apply_room(Change::Updated, encrypted_a());
    }

    fn stored(&self) -> Vec<String> {
        let chat = self.chat.lock().unwrap();
        chat.texts().iter().map(|t| (*t).to_owned()).collect()
    }

    fn count(&self, call: &str) -> usize {
        self.chat.lock().unwrap().count(call)
    }
}

/// A message goes out by itself into a room that is unread: the room is marked
/// unread again when nobody looks at it, also when that is too much for the server
/// at first, and a "mark unread" of the person's meanwhile as well, and not when it
/// is on screen.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_sent_by_itself_leaves_its_room_unread() {
    for (looked_at, limits) in [(false, 0), (false, 1), (false, 2), (true, 0)] {
        let mut l = Live::new(&[Answer::BadGateway, Answer::BadGateway]).await;
        l.until("the first page failed", |l| {
            let t = l.e.s().workspace.timeline("a");
            t.is_some_and(|t| !t.pagination.loading_before)
        })
        .await;
        first_page(l.e.ws(), "a", vec![msg("bobs", "a", 5_000)]);
        l.send("one");
        l.until("it waits", |l| l.waits("one") && l.retry_pending())
            .await;
        if !looked_at {
            let sid = l.e.sid.clone();
            let task = l.e.app.open_room(&sid, "b");
            l.run(task);
        }
        let told = |l: &mut Live, ls, alert, updated| {
            let sub = Subscription {
                ls: RcDate::from_millis(ls),
                alert,
                updated_at: RcDate::from_millis(updated),
                ..sub("a", 0)
            };
            l.e.ws().apply_subscription(Change::Updated, sub);
        };
        l.chat.lock().unwrap().news = true;
        l.chat.lock().unwrap().limits = limits;
        told(&mut l, if looked_at { 6_000 } else { 1_000 }, true, 10);
        if looked_at {
            let s = l.e.s();
            assert!(s.rooms["a"].seen(&s.workspace));
        }
        l.retry_due();
        wait_until("sent again", || l.count("send") == 3).await;
        told(&mut l, RcDate::now().timestamp_millis() + 5_000, false, 20);
        let alert = l.e.s().workspace.subscription("a").unwrap().alert;
        assert_eq!(alert, !looked_at, "held back");
        l.until_sent().await;
        l.update(Message::Noop);
        if looked_at {
            assert!(l.e.s().workspace.holds_until().is_none());
            assert_eq!(l.count("unread"), 0);
        } else {
            // The timer of the holds alone brings the app back after the limit,
            // before the room is shown as the server has it.
            let end = tokio::time::Instant::now() + WAIT;
            let mut marked = limits < 2;
            while l.count("unread bobs") == 0 {
                if !marked && l.count("too many") == 1 {
                    marked = true;
                    let sid = l.e.sid.clone();
                    // Opened at an earlier message, the first unread one not seen.
                    let _ = l.e.app.open_room(&sid, "a");
                    l.e.ws().apply_message(msg("old", "a", 500));
                    let mark = crate::room::Effect::MarkUnread("old".into());
                    let task = l.e.app.handle_effects(&sid, "a", vec![mark]);
                    l.run(task);
                }
                assert!(l.e.s().workspace.subscription("a").unwrap().alert);
                let m = tokio::time::timeout_at(end, l.rx.recv()).await;
                let m = m.expect("the room is asked for").unwrap();
                let refused = matches!(&m, Message::Answer(_, _, m)
                    if matches!(**m, Message::MarkedUnread(..)));
                if refused || matches!(m, Message::Quiet(_) | Message::Cache(_)) {
                    l.update(m);
                }
            }
            assert_eq!(l.count("too many"), limits);
            l.until("the request ended", |l| {
                l.e.s().workspace.holds_until().is_none()
            })
            .await;
            assert!(l.e.s().workspace.subscription("a").unwrap().alert);
            assert_eq!(l.count("unread"), 1);
        }
    }
}

/// Whether room `a` stays unread over a message that goes out by itself now.
fn keeps_unread(ws: &mut Workspace) -> bool {
    let waits = rustket_core::timeline::WaitFor::Connection;
    ws.add_pending(RcMessage {
        u: UserRef {
            id: UID.into(),
            ..UserRef::default()
        },
        ..msg("own", "a", 7_000)
    });
    ws.mark_pending_waiting("a", None, "own", waits);
    let mut queue = SendQueue::<()>::default();
    queue.follow(ws);
    let at = Moment {
        now: 1,
        connected: true,
        client: true,
    };
    let turns = queue.take_turns(ws, at, |_| false);
    assert_eq!(turns.len(), 1);
    let _ = queue.keep_unseen(ws, &turns, |_| false);
    let read = Subscription {
        ls: RcDate::from_millis(8_000),
        updated_at: RcDate::from_millis(20),
        ..sub("a", 0)
    };
    ws.apply_subscription(Change::Updated, read);
    ws.subscription("a").unwrap().alert
}

/// A read mark that failed leaves its room unread, whoever asked for it: the
/// room, its row in the sidebar, "Mark all as read". Red without
/// `Workspace::reading_failed` at each.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_read_mark_is_no_reading() {
    use rustket_core::reads::ReadReq;
    for way in ["none", "room", "sidebar", "all"] {
        let mut l = Live::new(&[]).await;
        let unread = Subscription {
            ls: RcDate::from_millis(1_000),
            alert: true,
            updated_at: RcDate::from_millis(10),
            ..sub("a", 0)
        };
        l.e.ws().apply_subscription(Change::Updated, unread);
        let _ = l.e.ws().reading_here("a");
        let (sid, epoch) = (l.e.sid.clone(), l.e.s().generation);
        let failed = || Err(Failure::from(rocketchat::Error::Timeout("read")));
        let rid = "a".to_owned();
        match way {
            "room" => l.update(Message::Room(
                sid,
                epoch,
                rid,
                crate::room::Message::MarkedRead(failed()),
            )),
            "sidebar" => {
                let call = crate::workspace::sidebar::ThreadCall::MarkRoomRead;
                let done = Message::SidebarThreadDone(sid.clone(), rid, call, failed());
                l.update(Message::Answer(sid, epoch, Box::new(done)));
            }
            "all" => {
                let s = l.e.sm();
                let req = ReadReq::Room { rid, threads: true };
                s.reads.push(req, crate::reads::Origin::Inbox);
                let _ = crate::reads::pump(&mut s.reads, None, &mut s.workspace);
            }
            _ => {}
        }
        assert_eq!(keeps_unread(l.e.ws()), way != "none", "{way}");
    }
}

/// The first message after the lid opened: the old connection is reset, the
/// message goes out again by itself, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_whose_connection_breaks_is_sent_again_by_itself() {
    let mut l = Live::new(&[Answer::Reset]).await;
    l.send("hello");
    l.until_sent().await;
    assert_eq!(l.stored(), ["hello"]);
    assert_eq!((l.count("send"), l.count("get")), (2, 1), "looked up first");
}

/// The message arrived, its answer did not (or broke off): it is found and
/// never posted again.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_whose_answer_is_lost_is_not_sent_twice() {
    for lost in [Answer::StoreAndReset, Answer::StoreAndCut] {
        let mut l = Live::new(&[lost]).await;
        l.send("hello");
        l.until_sent().await;
        assert_eq!(l.stored(), ["hello"]);
        assert_eq!((l.count("send"), l.count("get")), (1, 1));
    }
}

/// The room is left before the send fails: it does not wait for the room to
/// be opened again.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_of_a_left_room_is_sent_again_too() {
    let mut l = Live::new(&[Answer::Reset]).await;
    l.send("hello");
    let sid = l.e.sid.clone();
    let task = l.e.app.open_room(&sid, "b");
    l.run(task);
    assert!(!l.e.s().rooms.contains_key("a"), "room a is closed");
    l.until_sent().await;
    assert_eq!(l.stored(), ["hello"]);
}

/// A refusal stays with its reason until the user sends it again, which goes
/// through the queue.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_message_stays_failed_until_retry() {
    let mut l = Live::new(&[Answer::Refuse]).await;
    l.send("hello");
    l.until("refused", |l| l.unsent("hello")).await;
    l.update(Message::Noop);
    let item = l.item("hello").unwrap();
    assert!(!l.e.s().cache.is_queued(&item.message.id));
    let DeliveryState::Failed { error, .. } = item.state else {
        panic!("{:?}", item.state);
    };
    assert_eq!(error, t!("room_composer.block.not_allowed"));
    assert_eq!(l.count("send"), 1, "not sent again by itself");
    l.again("hello");
    l.until_sent().await;
    assert_eq!(l.stored(), ["hello"]);
}

/// A server that stays down: tried again after a wait, "Send now" does not
/// wait, and after enough tries the message is left to the user.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_is_down_is_tried_again_and_send_now_does_not_wait() {
    let tries = MAX_SEND_TRIES as usize;
    let mut l = Live::new(&vec![Answer::BadGateway; tries + 4]).await;
    let waiting = |n: usize| move |l: &Live| l.count("send") == n && l.waits("hello");
    let pending = |l: &Live| l.retry_pending();
    l.send("hello");
    l.until("it waits", |l| waiting(2)(l) && pending(l)).await;
    l.retry_due();
    l.until("tried after the wait", waiting(3)).await;
    l.again("hello");
    l.until("sent now", waiting(4)).await;
    // The user's word started the count again: one of the tries is used.
    for n in 5..4 + tries {
        l.retry_due();
        l.until("tried again", waiting(n)).await;
    }
    l.retry_due();
    l.until("given up", |l| l.unsent("hello")).await;
    assert_eq!(l.count("send"), 4 + tries);
    assert!(!l.retry_pending());
}

/// A message written behind one that waits keeps its place, also when the
/// first is refused in the end.
#[tokio::test(flavor = "multi_thread")]
async fn messages_of_a_room_keep_their_order() {
    use Answer::BadGateway;
    let mut l = Live::new(&[BadGateway, BadGateway]).await;
    l.send("one");
    l.until("one waits", |l| l.waits("one") && l.retry_pending())
        .await;
    l.send("two");
    assert!(l.waits("two"));
    l.retry_due();
    l.until_sent().await;
    assert_eq!(l.stored(), ["one", "two"]);

    let mut l = Live::new(&[BadGateway, BadGateway, Answer::Refuse]).await;
    l.send("one");
    l.until("one waits", |l| l.waits("one") && l.retry_pending())
        .await;
    l.send("two");
    l.retry_due();
    l.until("two is sent", |l| l.stored() == ["two"]).await;
    l.until("only one is left", |l| {
        l.item("two").is_none() && l.unsent("one")
    })
    .await;
}

/// While the realtime connection is down a message waits; "Send now" still
/// tries over REST.
#[tokio::test(flavor = "multi_thread")]
async fn send_now_does_not_wait_for_the_realtime_connection() {
    let mut l = Live::new(&[Answer::Reset]).await;
    l.connection(ConnectionState::Disconnected);
    l.send("hello");
    l.until("it waits", |l| l.waits("hello")).await;
    l.update(Message::Noop);
    assert_eq!(l.count("send"), 1);
    assert!(l.e.s().cache.sending.is_empty());
    l.again("hello");
    l.until_sent().await;
    assert_eq!(l.stored(), ["hello"]);
}

/// Quit while a message waits whose answer was lost: after the start it is
/// looked up, not posted a second time.
#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_message_is_sent_after_a_restart() {
    for (lost, sends) in [(Answer::Reset, 2), (Answer::StoreAndReset, 1)] {
        let mut l = Live::new(&[lost]).await;
        l.connection(ConnectionState::Disconnected);
        l.send("hello");
        l.until("it waits", |l| l.waits("hello")).await;
        l.update(Message::Noop);
        l.e.flush();
        let entries = l.e.db().load_outbox().unwrap();
        assert!(entries[0].queued && entries[0].maybe_sent);

        // The next run: nothing but the file is left.
        close(l.e.sm());
        let _ = l.e.sm().close_rooms();
        l.e.sm().session = None;
        l.e.sm().workspace = Workspace::new();
        let _ = l.e.pass();
        l.e.open().await;
        assert!(l.waits("hello"));
        l.connect().await;
        l.update(Message::Noop);
        l.until_sent().await;
        assert_eq!(l.stored(), ["hello"]);
        assert_eq!(l.count("send"), sends);
        assert_eq!(l.count("get"), 1);
    }
}

/// An encrypted room whose key is missing, on a server that allows plaintext:
/// the queue never sends a text plain by itself, "Send now" does what the
/// composer does, and later messages are not held back.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_waiting_for_the_room_key_goes_out_plain_only_on_the_users_word() {
    let mut l = Live::new(&[Answer::Reset]).await;
    l.allow_plaintext().await;
    l.encrypt_room();
    assert!(l.agree());
    assert!(matches!(
        crate::e2e::outgoing::mode(&l.e.s().workspace, "a"),
        Mode::Unencrypted
    ));
    l.send("one");
    l.until("it waits", |l| l.waits("one")).await;
    l.update(Message::Noop);
    l.send("two");
    l.until("two is sent", |l| l.item("two").is_none()).await;
    assert_eq!(l.stored(), ["two"]);
    assert_eq!(l.waiting("one"), Some(WaitFor::RoomKey), "its row says so");
    l.again("one");
    l.until_sent().await;
    assert_eq!(l.stored(), ["two", "one"]);
}

fn encrypted_a() -> Room {
    Room {
        encrypted: Some(true),
        ..room("a")
    }
}

/// A message written while its room was plain waits once the room was
/// encrypted and is not any more: nothing sends it but the person's answer,
/// and then it goes out by itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_message_goes_out_once_the_question_is_answered() {
    use rustket_core::e2e::memory::Why;
    use rustket_core::e2e::outgoing::Blocked;
    let mut l = Live::new(&[]).await;
    let session = l.e.sm().session.take();
    l.send("hello");
    l.setting("E2E_Enable", true);
    l.encrypt_room();
    l.e.ws().apply_room(Change::Updated, room("a"));
    l.e.sm().session = session;
    let held = Some(WaitFor::Room(Blocked::Ask(Why::RoomOff)));
    for _ in 0..2 {
        l.update(Message::Noop);
        assert_eq!(l.waiting("hello"), held);
        l.again("hello");
        assert_eq!(l.waiting("hello"), held);
    }
    assert!(l.e.s().cache.sending.is_empty());
    assert!(l.e.s().workspace.rooms_with_unsent().contains_key("a"));
    assert_eq!(on_disk(&mut l), "", "not written down either");
    assert!(l.agree());
    l.until_sent().await;
    assert_eq!(l.stored(), ["hello"]);
}

/// "Send now" while nothing can be sent is not kept: the room was encrypted
/// before the connection came back, and the text does not go out plain.
#[tokio::test(flavor = "multi_thread")]
async fn send_now_is_not_kept_for_later() {
    let mut l = Live::new(&[]).await;
    l.allow_plaintext().await;
    let session = l.e.sm().session.take();
    l.send("secret");
    l.again("secret");
    l.update(Message::Noop);
    assert!(l.e.s().cache.now.is_empty());
    l.encrypt_room();
    assert!(l.agree());
    l.e.sm().session = session;
    l.update(Message::Noop);
    assert_eq!(l.waiting("secret"), Some(WaitFor::RoomKey));
    assert!(l.e.s().cache.sending.is_empty());
    assert_eq!(l.count("send"), 0);
}

/// "Retry" of a refused message in a room encrypted since: its row first says
/// that "Send now" sends it unencrypted.
#[tokio::test(flavor = "multi_thread")]
async fn retry_goes_out_plain_only_once_the_row_said_so() {
    let mut l = Live::new(&[Answer::Refuse]).await;
    l.allow_plaintext().await;
    l.send("hello");
    l.until("refused", |l| l.unsent("hello")).await;
    l.encrypt_room();
    assert!(l.agree());
    l.again("hello");
    assert_eq!(l.waiting("hello"), Some(WaitFor::RoomKey));
    assert_eq!(l.count("send"), 1);
    l.again("hello");
    l.until_sent().await;
    assert_eq!(l.stored(), ["hello"]);
}

/// The first message hangs on a dead connection and breaks: one written
/// meanwhile did not overtake it.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_does_not_overtake_one_in_flight() {
    let mut l = Live::new(&[Answer::Hang]).await;
    l.send("one");
    l.until_called("send one").await;
    l.send("two");
    l.update(Message::Noop);
    assert_eq!(l.waiting("two"), Some(WaitFor::InFlight));
    l.release();
    l.until_sent().await;
    assert_eq!(l.stored(), ["one", "two"]);
}

/// The queue does not overtake one the composer is sending either.
#[tokio::test(flavor = "multi_thread")]
async fn the_queue_does_not_overtake_one_in_flight() {
    let mut l = Live::new(&[Answer::Hang]).await;
    l.send("one");
    l.until_called("send one").await;
    // A scheduled message whose time came goes into the queue.
    let m = l.e.ws().new_local_message("a", "due", None, false);
    enqueue_scheduled(l.e.sm(), m);
    l.update(Message::Noop);
    assert_eq!(l.waiting("due"), Some(WaitFor::InFlight));
    assert_eq!(l.count("send"), 1);
    l.release();
    l.until_sent().await;
    assert_eq!(l.stored(), ["one", "due"]);
}

/// Realtime is down, or a resync is loading: a message written behind one on
/// its way goes out over REST once that one is sent, and the next one behind it.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_behind_one_in_flight_waits_only_for_it() {
    use rocketchat::SessionEvent;
    use rocketchat::session::{ConnectionState as Link, ResyncReason};
    use rustket_core::session::apply_event;
    for resync in [false, true] {
        let mut l = Live::new(&[Answer::Late]).await;
        apply_event(l.e.ws(), &SessionEvent::Connection(Link::Connecting));
        if resync {
            let back = SessionEvent::Resync {
                reason: ResyncReason::Reconnected,
                complete: true,
            };
            apply_event(l.e.ws(), &back);
        }
        assert_eq!(online(l.e.s()), resync);
        assert!(!l.e.s().workspace.is_up_to_date());
        l.send("one");
        l.until_called("send one").await;
        l.send("two");
        l.send("three");
        assert_eq!(l.waiting("three"), Some(WaitFor::InFlight));
        l.release();
        l.until_sent().await;
        assert_eq!(l.stored(), ["one", "two", "three"]);
        assert_eq!(l.count("send"), 3);
    }
}

/// The one ahead broke: those behind it wait as it does, for the connection.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_behind_one_that_broke_waits_for_the_connection() {
    let mut l = Live::new(&[Answer::Hang]).await;
    l.connection(ConnectionState::Disconnected);
    l.send("one");
    l.until_called("send one").await;
    l.send("two");
    l.send("three");
    l.release();
    l.until("it waits", |l| {
        l.waiting("one") == Some(WaitFor::Connection)
    })
    .await;
    // In the same pass.
    assert_eq!(l.waiting("two"), Some(WaitFor::Connection));
    assert_eq!(l.waiting("three"), Some(WaitFor::Connection));
    l.again("one");
    l.until("one is sent", |l| l.item("one").is_none()).await;
    l.update(Message::Noop);
    assert_eq!(l.waiting("two"), Some(WaitFor::Connection));
    assert_eq!(l.stored(), ["one"]);
}

/// The one ahead broke and may only go out encrypted, in a room that is not
/// encrypted any more: the one behind it still waits for the connection.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_behind_one_held_back_waits_for_the_connection() {
    let (mut l, _) = encrypting(&[Answer::Hang], true).await;
    l.connection(ConnectionState::Disconnected);
    l.send("one");
    l.until_called("send").await;
    switch_off(&mut l, Off::Room).await;
    l.send("two");
    assert_eq!(l.waiting("two"), Some(WaitFor::InFlight));
    l.release();
    l.until("one is held", |l| {
        l.waiting("one") == Some(WaitFor::Encryption)
    })
    .await;
    assert_eq!(l.waiting("two"), Some(WaitFor::Connection));
    l.update(Message::Noop);
    assert!(l.e.s().cache.sending.is_empty());
    assert_eq!(l.count("send"), 1);
    l.connection(ConnectionState::Connected);
    l.update(Message::Noop);
    l.until("two is sent", |l| l.item("two").is_none()).await;
    assert_eq!(l.stored(), ["two"]);
}

/// The one ahead was refused: one behind it goes out as any queued one.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_behind_one_that_was_refused_waits_for_the_connection() {
    let mut l = Live::new(&[Answer::LateRefuse]).await;
    l.connection(ConnectionState::Disconnected);
    l.send("one");
    l.until_called("send one").await;
    l.send("two");
    l.release();
    l.until("one is refused", |l| l.unsent("one")).await;
    l.update(Message::Noop);
    assert_eq!(l.waiting("two"), Some(WaitFor::Connection));
    l.connection(ConnectionState::Connected);
    l.update(Message::Noop);
    l.until("two is sent", |l| l.item("two").is_none()).await;
    assert_eq!(l.stored(), ["two"]);
}

/// Behind one in flight, too, nothing goes out plain into a room encrypted
/// meanwhile without the user's word.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_behind_one_in_flight_follows_its_room() {
    let mut l = Live::new(&[Answer::Late]).await;
    l.allow_plaintext().await;
    l.send("one");
    l.until_called("send one").await;
    l.send("two");
    l.encrypt_room();
    assert!(l.agree());
    l.release();
    l.until("one is sent", |l| l.item("one").is_none()).await;
    l.update(Message::Noop);
    assert_eq!(l.waiting("two"), Some(WaitFor::RoomKey));
    assert_eq!(l.stored(), ["one"]);
}

/// Room `a` scrolled up, its view frozen.
fn scroll_up(l: &mut Live) {
    let s = l.e.sm();
    let tl = s.workspace.timeline("a").unwrap();
    let follow = s.rooms.get_mut("a").unwrap().timeline.follow_mut();
    let first = tl.iter().next().unwrap().message.id.clone();
    assert!(follow.hold_at(tl, &first));
}

fn at_bottom(l: &mut Live) -> bool {
    let rv = l.e.sm().rooms.get_mut("a").unwrap();
    rv.timeline.follow_mut().at_bottom
}

/// A message written while scrolled up is shown though it has to wait: behind
/// a waiting one, behind one in flight, without a session.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_written_while_scrolled_up_is_shown_though_it_waits() {
    for (first, says) in [
        (Some(Answer::BadGateway), WaitFor::Earlier),
        (Some(Answer::Hang), WaitFor::InFlight),
        (None, WaitFor::Connection),
    ] {
        let mut l = Live::new(&[first.unwrap_or(Answer::Store), Answer::BadGateway]).await;
        l.e.ws().apply_message(msg("old", "a", 1_000));
        l.update(Message::Noop);
        match first {
            Some(Answer::Hang) => {
                l.send("one");
                l.until_called("send one").await;
            }
            Some(_) => {
                l.send("one");
                l.until("one waits", |l| l.waits("one") && l.retry_pending())
                    .await;
            }
            None => l.e.sm().session = None,
        }
        scroll_up(&mut l);
        l.send("two");
        assert_eq!(l.waiting("two"), Some(says));
        assert!(at_bottom(&mut l), "{says:?}");
    }
}

/// The queue sends messages again: a reader who scrolled up stays there, and
/// goes on seeing them once they are stored.
#[tokio::test(flavor = "multi_thread")]
async fn a_resend_leaves_a_scrolled_up_reader_there() {
    let mut l = Live::new(&[Answer::BadGateway, Answer::BadGateway, Answer::Late]).await;
    l.e.ws().apply_message(msg("old", "a", 1_000));
    l.send("hello");
    l.until("it waits", |l| l.waits("hello") && l.retry_pending())
        .await;
    l.send("again");
    let ids = ["hello", "again"].map(|t| l.item(t).unwrap().message.id);
    scroll_up(&mut l);
    l.retry_due();
    wait_until("sent again", || l.count("send") == 3).await;
    assert!(!l.waits("hello"));
    assert!(!at_bottom(&mut l));
    l.release();
    l.until_sent().await;
    assert_eq!(l.stored(), ["hello", "again"]);
    assert!(!at_bottom(&mut l));
    let s = l.e.s();
    for id in &ids {
        assert!(
            !s.workspace
                .timeline("a")
                .unwrap()
                .get(id)
                .unwrap()
                .is_pending()
        );
        assert!(!s.rooms["a"].timeline.below_view(&s.workspace, id));
    }
}

/// Room `a` encrypts: E2E is on (`plain`: the server allows plaintext too) and
/// its key is there.
async fn encrypting(plan: &[Answer], plain: bool) -> (Live, E2eManager) {
    let mut l = Live::new(plan).await;
    let mgr = start_encrypting(&mut l, plain).await;
    (l, mgr)
}

async fn start_encrypting(l: &mut Live, plain: bool) -> E2eManager {
    let (mgr, ..) = crate::e2e::shown::tests::ready_manager_with_key("a").await;
    l.setting("E2E_Enable", true);
    l.setting("E2E_Allow_Unencrypted_Messages", plain);
    l.encrypt_room();
    crate::e2e::tests::install(l.e.sm(), mgr.clone());
    assert!(matches!(
        crate::e2e::outgoing::mode(&l.e.s().workspace, "a"),
        Mode::Encrypt(_)
    ));
    mgr
}

/// How a room stops encrypting.
#[derive(Debug, Clone, Copy)]
enum Off {
    Room,
    Server,
    /// The key went, and the server allows plaintext.
    Key,
}

/// The room stops encrypting, and the person agrees to write readable text.
async fn switch_off(l: &mut Live, off: Off) {
    match off {
        Off::Room => l.e.ws().apply_room(Change::Updated, room("a")),
        Off::Server => l.setting("E2E_Enable", false),
        Off::Key => l.lose_keys().await,
    }
    l.agree();
}

/// A message accepted for encryption goes out encrypted or waits: by itself,
/// on "Send now" and on "Retry", whatever the room or the server says since.
/// Others do not wait for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_sealed_message_never_goes_out_readable() {
    for off in [Off::Room, Off::Server, Off::Key] {
        for first in [Answer::Reset, Answer::BadGateway, Answer::Refuse] {
            let at = format!("{off:?} {}", first as u8);
            let refused = matches!(first, Answer::Refuse);
            let (mut l, mgr) = encrypting(&[first], true).await;
            l.send("secret");
            // Before the answer: the queue finds the room so.
            switch_off(&mut l, off).await;
            l.until("the send failed", |l| {
                l.unsent("secret") || l.waits("secret")
            })
            .await;
            l.update(Message::Noop);
            let held = match off {
                Off::Key => WaitFor::Room(rustket_core::e2e::outgoing::Blocked::NoKey),
                _ => WaitFor::Encryption,
            };
            assert_eq!(l.unsent("secret"), refused, "{at}");
            for _ in 0..2 {
                l.again("secret");
                assert_eq!(l.waiting("secret"), Some(held), "{at}");
            }
            assert!(l.e.s().cache.sending.is_empty(), "{at}");
            // Encryption may stay off: the room list shows it.
            let marked = l.e.s().workspace.rooms_with_unsent().contains_key("a");
            assert_eq!(marked, held == WaitFor::Encryption, "{at}");
            l.send("later");
            l.until("later is sent", |l| l.item("later").is_none())
                .await;
            assert_eq!(l.count("send"), 2, "{at}");
            assert_eq!(l.stored(), ["later"], "{at}");

            // Encrypted again, it goes out so by itself.
            l.setting("E2E_Enable", true);
            l.encrypt_room();
            crate::e2e::tests::install(l.e.sm(), mgr);
            l.update(Message::Noop);
            l.until_sent().await;
            let chat = l.chat.lock().unwrap();
            assert_eq!(chat.stored.len(), 2, "{at}");
            assert_eq!(chat.stored[1]["t"], "e2e", "{at}");
            assert!(!chat.bodies.iter().any(|b| b.contains("secret")), "{at}");
        }
    }
}

/// The same for a scheduled message: one due while its room encrypted, one
/// accepted so, and one that comes back to the user as not sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_sealed_scheduled_message_never_goes_out_readable() {
    // Accepted by a plain room, sent encrypted once.
    let (mut l, _) = encrypting(&[Answer::Refuse], true).await;
    switch_off(&mut l, Off::Room).await;
    let m = l.e.ws().new_local_message("a", "secret", None, false);
    let id = m.id.clone();
    l.e.ws().schedule_message(m, 1);
    assert!(!l.e.s().workspace.is_sealed(&id));
    l.encrypt_room();
    let due = l.e.ws().take_scheduled_now(&id, 2).unwrap();
    enqueue_scheduled(l.e.sm(), due.message);
    l.update(Message::Noop);
    l.until("it is back", |l| {
        l.e.s().workspace.scheduled().get(&id).is_some()
    })
    .await;
    switch_off(&mut l, Off::Room).await;
    let due = l.e.ws().take_scheduled_now(&id, 3).unwrap();
    enqueue_scheduled(l.e.sm(), due.message);
    l.update(Message::Noop);
    assert_eq!(l.waiting("secret"), Some(WaitFor::Encryption));

    // Accepted by the encrypting room.
    l.encrypt_room();
    let m = l.e.ws().new_local_message("a", "secret two", None, false);
    let id = m.id.clone();
    l.e.ws().schedule_message(m, 1);
    switch_off(&mut l, Off::Room).await;
    let due = l.e.ws().take_due_scheduled(2, true).send.remove(0);
    assert_eq!(due.message.id, id);
    enqueue_scheduled(l.e.sm(), due.message);
    l.update(Message::Noop);
    assert_eq!(l.waiting("secret two"), Some(WaitFor::Encryption));
    let chat = l.chat.lock().unwrap();
    assert!(!chat.bodies.iter().any(|b| b.contains("secret")));
}

fn drafts(l: &mut Live, m: crate::drafts::Msg) {
    use crate::workspace::MainView;
    if l.e.s().drafts_view().is_none() {
        let view = crate::drafts::DraftsView::new();
        l.e.sm().show_main_view(MainView::Drafts(view));
    }
    let (sid, epoch) = (l.e.sid.clone(), l.e.s().generation);
    l.update(Message::Drafts(sid, epoch, m));
}

/// The saved outbox as text.
fn on_disk(l: &mut Live) -> String {
    l.update(Message::Noop);
    l.e.flush();
    let entries = l.e.db().load_outbox().unwrap();
    entries.iter().map(|e| e.message.msg.as_str()).collect()
}

/// A scheduled message of a plain room gets a new text in "Drafts & scheduled"
/// once the room is encrypted: the new text is neither saved nor sent
/// readable. While encryption is off it stays with the scheduled ones and says
/// so, also on "Send now".
#[tokio::test(flavor = "multi_thread")]
async fn a_new_text_of_a_scheduled_message_never_goes_out_readable() {
    use crate::drafts::Msg as D;
    use iced::widget::text_editor::{Action, Edit};
    for key in [true, false] {
        for off in [Off::Room, Off::Server, Off::Key] {
            let at = format!("{off:?} {key}");
            let mut l = Live::new(&[]).await;
            let m = l.e.ws().new_local_message("a", "plain", None, false);
            let id = m.id.clone();
            let now = chrono::Utc::now().timestamp_millis();
            l.e.ws().schedule_message(m, now + 3_600_000);
            assert_eq!(on_disk(&mut l), "plain", "{at}");
            start_encrypting(&mut l, false).await;
            if !key {
                l.e.ws().set_e2e(None);
            }
            drafts(&mut l, D::Edit(id.clone()));
            drafts(&mut l, D::EditAction(Action::SelectAll));
            let text = Arc::new("secret plan".to_owned());
            drafts(&mut l, D::EditAction(Action::Edit(Edit::Paste(text))));
            drafts(&mut l, D::SaveEdit);
            let entry = |l: &Live| l.e.s().workspace.scheduled().get(&id).cloned();
            assert_eq!(entry(&l).unwrap().message.msg, "secret plan", "{at}");

            switch_off(&mut l, off).await;
            l.setting("E2E_Allow_Unencrypted_Messages", true);
            assert_eq!(on_disk(&mut l), "", "{at}");
            let now = chrono::Utc::now().timestamp_millis();
            l.e.ws().reschedule(&id, now);
            l.update(Message::Noop);
            if matches!(off, Off::Key) {
                assert!(l.waits("secret plan"), "{at}");
            } else {
                for _ in 0..2 {
                    let e = entry(&l).expect("still scheduled");
                    assert!(e.missed, "{at}");
                    assert_eq!(e.error.unwrap(), t!("cache.waiting_encryption"), "{at}");
                    assert!(l.item("secret plan").is_none(), "{at}");
                    let toasts = l.e.app.toasts.len();
                    drafts(&mut l, D::SendNow(id.clone()));
                    assert!(l.e.app.toasts.len() > toasts, "{at}");
                }
            }
            assert_eq!(on_disk(&mut l), "", "{at}");
            assert!(l.e.s().cache.sending.is_empty(), "{at}");
            assert_eq!(l.count("send"), 0, "{at}");
        }
    }
}

/// Written in an encrypted room without its key: encryption switched off does
/// not take the place of the user's word.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_that_needs_the_users_word_asks_also_once_encryption_is_off() {
    for off in [Off::Room, Off::Server] {
        let mut l = Live::new(&[]).await;
        l.allow_plaintext().await;
        l.encrypt_room();
        assert!(l.agree());
        let session = l.e.sm().session.take();
        l.send("secret");
        l.e.sm().session = session;
        l.update(Message::Noop);
        assert_eq!(l.waiting("secret"), Some(WaitFor::RoomKey), "{off:?}");
        switch_off(&mut l, off).await;
        l.update(Message::Noop);
        assert_eq!(l.waiting("secret"), Some(WaitFor::Consent), "{off:?}");
        assert_eq!(on_disk(&mut l), "", "{off:?}");
        assert!(l.e.s().workspace.rooms_with_unsent().contains_key("a"));
        assert!(l.e.s().cache.sending.is_empty(), "{off:?}");
        // Others do not wait for it.
        l.send("later");
        l.until("later is sent", |l| l.item("later").is_none())
            .await;
        assert_eq!(l.stored(), ["later"], "{off:?}");
        l.again("secret");
        l.until_sent().await;
        assert_eq!(l.stored(), ["later", "secret"], "{off:?}");
    }
}

/// Its text is not written to disk either, pending or scheduled, also once the
/// room is not encrypted any more.
#[tokio::test(flavor = "multi_thread")]
async fn a_sealed_message_is_not_in_the_outbox_file() {
    let (mut l, _) = encrypting(&[Answer::Refuse], false).await;
    l.send("secret");
    let m = l.e.ws().new_local_message("a", "secret two", None, false);
    l.e.ws().schedule_message(m, i64::MAX);
    l.until("refused", |l| l.unsent("secret")).await;
    l.e.ws().apply_room(Change::Updated, room("a"));
    assert!(l.agree());
    for rid in ["a", "b"] {
        let m =
            l.e.ws()
                .new_local_message(rid, &format!("readable {rid}"), None, false);
        l.e.ws().schedule_message(m, i64::MAX);
    }
    l.update(Message::Noop);
    l.e.flush();
    let entries = l.e.db().load_outbox().unwrap();
    let texts: Vec<_> = entries.iter().map(|e| e.message.msg.as_str()).collect();
    assert_eq!(
        texts,
        ["readable b"],
        "no text of a room that was encrypted"
    );
}

/// After a reconnect a message goes out by itself only once the resync said
/// how its room is now: it was encrypted while the connection was down.
#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_message_waits_for_the_resync() {
    use rocketchat::SessionEvent;
    use rocketchat::session::{ConnectionState as Link, ResyncReason};
    use rustket_core::session::apply_event;
    use rustket_core::sync::{DeltaData, driver};
    for encrypted in [false, true] {
        let mut l = Live::new(&[Answer::Reset]).await;
        l.allow_plaintext().await;
        let lost = SessionEvent::Connection(Link::Connecting);
        apply_event(l.e.ws(), &lost);
        l.send("secret");
        l.until("it waits", |l| l.waits("secret")).await;
        let back = SessionEvent::Resync {
            reason: ResyncReason::Reconnected,
            complete: true,
        };
        apply_event(l.e.ws(), &back);
        assert!(online(l.e.s()));
        l.update(Message::Noop);
        assert_eq!(l.waiting("secret"), Some(WaitFor::Connection));
        assert!(l.e.s().cache.sending.is_empty());

        let marks = driver::room_marks(l.e.ws(), []);
        assert!(marks.is_empty());
        let delta = DeltaData {
            rooms: rocketchat::models::UpdatedSince {
                update: encrypted.then(encrypted_a).into_iter().collect(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(driver::apply_resync(l.e.ws(), Ok::<_, String>(delta), Vec::new()).is_none());
        l.update(Message::Noop);
        assert_eq!(l.agree(), encrypted);
        l.update(Message::Noop);
        if encrypted {
            assert_eq!(l.waiting("secret"), Some(WaitFor::RoomKey));
            assert_eq!(l.count("send"), 1);
        } else {
            l.until_sent().await;
            assert_eq!(l.stored(), ["secret"]);
        }
    }
}

/// A queued message of another room that hangs does not hold back "Retry".
#[tokio::test(flavor = "multi_thread")]
async fn retry_does_not_wait_for_another_room() {
    let mut l = Live::new(&[Answer::Refuse, Answer::Hang]).await;
    l.send("hello");
    l.until("refused", |l| l.unsent("hello")).await;
    let m = l.e.ws().new_local_message("b", "other", None, false);
    enqueue_scheduled(l.e.sm(), m);
    l.update(Message::Noop);
    l.until_called("send other").await;
    l.again("hello");
    l.until("hello is sent", |l| l.item("hello").is_none())
        .await;
    assert_eq!(l.stored(), ["hello"]);
    l.release();
    l.until("other waits", |l| {
        l.waiting("other") == Some(WaitFor::NextTry)
    })
    .await;
    l.retry_due();
    l.until_sent().await;
    assert_eq!(l.stored(), ["hello", "other"]);
}

/// The look-up fails in passing: nothing is posted before the next one told
/// that the server has the message.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_posted_while_the_look_up_fails() {
    let mut l = Live::new(&[Answer::StoreAndReset]).await;
    l.chat.lock().unwrap().looks.push_back(Look::BadGateway);
    l.send("hello");
    l.until("the look-up failed", |l| {
        l.count("get") == 1 && l.waiting("hello") == Some(WaitFor::NextTry)
    })
    .await;
    assert_eq!(l.count("send"), 1);
    l.retry_due();
    l.until_sent().await;
    assert_eq!((l.count("send"), l.count("get")), (1, 2));
}

/// The message arrived and was deleted on a server that keeps deleted ones:
/// it is dropped, not left as being sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_deleted_meanwhile_is_dropped() {
    let mut l = Live::new(&[Answer::StoreAndReset]).await;
    l.chat.lock().unwrap().looks.push_back(Look::Hidden);
    l.send("hello");
    l.until_sent().await;
    assert_eq!((l.count("send"), l.count("get")), (1, 1));
}

/// A server that cannot tell the deleted messages: the user's word is enough.
#[tokio::test(flavor = "multi_thread")]
async fn retry_posts_although_the_deletions_are_not_known() {
    let mut l = Live::new(&[Answer::Reset]).await;
    l.chat.lock().unwrap().no_sync = true;
    l.send("hello");
    l.until("left to the user", |l| l.unsent("hello")).await;
    assert_eq!(l.count("send"), 1);
    l.again("hello");
    l.until_sent().await;
    assert_eq!(l.stored(), ["hello"]);
}

/// A send turned away by the rate limit waits before the next one.
#[tokio::test(flavor = "multi_thread")]
async fn a_rate_limited_message_is_not_posted_again_at_once() {
    let mut l = Live::new(&[Answer::Limit]).await;
    l.send("hello");
    l.until("it waits", |l| l.waiting("hello") == Some(WaitFor::NextTry))
        .await;
    assert!(l.e.s().cache.sending.is_empty());
    assert_eq!(l.count("send"), 1);
    l.retry_due();
    l.until_sent().await;
    assert_eq!((l.count("send"), l.count("get")), (2, 0));
}

/// The result of a send of an older session settles: the later messages of
/// its room are not held for ever.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_of_an_older_session_does_not_hold_its_room() {
    let mut l = Live::new(&[Answer::Hang]).await;
    l.send("one");
    l.until_called("send one").await;
    l.send("two");
    l.e.sm().generation += 1;
    l.release();
    l.until_sent().await;
    assert_eq!(l.stored(), ["one", "two"]);

    // The same for one the queue was sending.
    let mut l = Live::new(&[Answer::Hang]).await;
    let m = l.e.ws().new_local_message("a", "due", None, false);
    enqueue_scheduled(l.e.sm(), m);
    l.update(Message::Noop);
    l.until_called("send due").await;
    l.e.sm().generation += 1;
    l.release();
    l.until_sent().await;
    assert_eq!(l.stored(), ["due"]);
}

// --- the connection is made anew while a send hangs on the old one ---

/// "one" of room `a` is sent, by the composer or by the queue.
async fn send_one_of(l: &mut Live, queue: bool) {
    if queue {
        let m = l.e.ws().new_local_message("a", "one", None, false);
        enqueue_scheduled(l.e.sm(), m);
        l.update(Message::Noop);
    } else {
        l.send("one");
    }
    l.until_called("send one").await;
}

/// The first message hangs on the dead connection. Once the app is connected
/// again and up to date it is sent anew, with those behind it, in their order;
/// its row never says that it waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_hanging_send_holds_nothing_after_a_reconnect() {
    for queue in [false, true] {
        for (hangs, sends) in [(Answer::Hang, 4), (Answer::Late, 3)] {
            let mut l = Live::new(&[hangs]).await;
            send_one_of(&mut l, queue).await;
            l.send("two");
            l.send("three");
            l.lost();
            assert!(l.sending("one"), "it may still be answered");
            l.back();
            assert!(l.sending("one"));
            assert_eq!(l.count("get"), 0);
            l.resynced(Default::default());
            assert!(l.sending("one"));
            assert_eq!(l.waiting("two"), Some(WaitFor::InFlight));
            assert_eq!(l.waiting("three"), Some(WaitFor::InFlight));
            // Nothing is released: the old request hangs on.
            l.until_sent().await;
            assert_eq!(l.stored(), ["one", "two", "three"]);
            assert_eq!((l.count("send"), l.count("get")), (sends, 1));
            assert!(l.e.s().cache.sending.is_empty());
        }
    }
}

/// Only the realtime connection broke for a moment: a send that is answered
/// before the resync is done with, without a look.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_answered_across_a_short_loss_is_done() {
    for queue in [false, true] {
        let mut l = Live::new(&[Answer::Late]).await;
        send_one_of(&mut l, queue).await;
        l.send("two");
        l.lost();
        l.back();
        l.release();
        // The answer comes before that of the resync.
        while l.item("one").is_some() {
            let m = tokio::time::timeout(WAIT, l.rx.recv()).await.unwrap();
            let m = m.unwrap();
            if !matches!(m, Message::Resynced(..)) {
                l.update(m);
            }
        }
        assert!(l.item("two").is_some(), "not before the resync");
        l.resynced(Default::default());
        l.until_sent().await;
        assert_eq!(l.stored(), ["one", "two"]);
        assert_eq!((l.count("send"), l.count("get")), (2, 0));
    }
}

/// The answer is here but not applied yet when the send would be given up: it
/// is used.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_at_the_moment_of_giving_up_is_used() {
    for queue in [false, true] {
        let mut l = Live::new(&[]).await;
        l.lost();
        l.back();
        // What the reconnect itself asked is answered and applied.
        l.resynced(Default::default());
        send_one_of(&mut l, queue).await;
        let mut held = Vec::new();
        loop {
            let m = tokio::time::timeout(WAIT, l.rx.recv()).await.unwrap();
            let m = m.unwrap();
            let ours = match &m {
                Message::Cache(Msg::Sent(..)) => true,
                Message::Room(_, _, _, r) => r.sent_id().is_some(),
                _ => false,
            };
            held.push(m);
            if ours {
                break;
            }
        }
        l.reconnect();
        assert!(l.sending("one"));
        for m in held {
            l.update(m);
        }
        assert!(l.item("one").is_none(), "{queue}");
        assert_eq!((l.count("send"), l.count("get")), (1, 0));
    }
}

/// A result that comes after its send was given up is told so, also while the
/// message is being sent again.
#[test]
fn a_result_of_a_send_given_up_is_not_used() {
    use crate::room::composer::{outbox_finish, outbox_give_up, outbox_sending, outbox_start};
    let sid = ServerId("s-given-up".into());
    let first = outbox_start(&sid, "a", "m", 1);
    assert!(outbox_give_up(&sid, 1).is_empty(), "the same connection");
    assert!(outbox_give_up(&ServerId("other".into()), 2).is_empty());
    assert_eq!(outbox_give_up(&sid, 2), ["m"]);
    assert!(!outbox_sending(&sid, "m"));
    assert!(!outbox_finish(&sid, "m", first, None));
    let second = outbox_start(&sid, "a", "m", 2);
    assert!(!outbox_finish(&sid, "m", first, None));
    assert_eq!(outbox_give_up(&sid, 3), ["m"], "the second still runs");
    let third = outbox_start(&sid, "a", "m", 3);
    assert!(!outbox_finish(&sid, "m", second, None));
    assert!(outbox_finish(&sid, "m", third, None));
    assert!(outbox_give_up(&sid, 4).is_empty(), "answered");
}

/// Hanging sends of the queue in as many rooms as it serves at once do not
/// keep the message of another room back.
#[tokio::test(flavor = "multi_thread")]
async fn hanging_sends_of_the_queue_hold_no_place() {
    let mut l = Live::new(&[Answer::Hang; MAX_SENDING]).await;
    let rooms = ["a", "b", "c", "d", "e"];
    load_initial(l.e.ws(), &rooms);
    for rid in rooms {
        let m = l.e.ws().new_local_message(rid, rid, None, false);
        enqueue_scheduled(l.e.sm(), m);
    }
    l.update(Message::Noop);
    wait_until("four hang", || l.count("send") == MAX_SENDING).await;
    assert_eq!(l.e.s().cache.sending.len(), MAX_SENDING);
    l.reconnect();
    l.until_sent().await;
    let mut stored = l.stored();
    stored.sort();
    assert_eq!(stored, rooms);
}

/// The room was encrypted while the send hung: it does not go out plain again.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_given_up_follows_its_room() {
    for queue in [false, true] {
        let mut l = Live::new(&[Answer::Hang]).await;
        l.allow_plaintext().await;
        send_one_of(&mut l, queue).await;
        l.lost();
        l.back();
        l.resynced(rustket_core::sync::DeltaData {
            rooms: rocketchat::models::UpdatedSince {
                update: vec![encrypted_a()],
                ..Default::default()
            },
            ..Default::default()
        });
        assert!(l.agree());
        l.update(Message::Noop);
        assert_eq!(l.waiting("one"), Some(WaitFor::RoomKey));
        assert!(l.e.s().cache.sending.is_empty());
        assert_eq!(l.count("send"), 1);
    }
}

/// A poll whose send hangs gets its option reactions once: when the look finds
/// it, when it is sent again, and when the server's own copy came first.
#[tokio::test(flavor = "multi_thread")]
async fn a_poll_given_up_gets_its_reactions_once() {
    for queue in [false, true] {
        for (hangs, copy) in [
            (Answer::Hang, false),
            (Answer::Late, false),
            (Answer::Late, true),
        ] {
            let mut l = Live::new(&[hangs]).await;
            send_one_of(&mut l, queue).await;
            let id = l.item("one").unwrap().message.id;
            let sid = l.e.sid.clone();
            let options = [":one:".into(), ":two:".into()];
            crate::room::composer::poll_reactions_restore(&sid, &id, &options);
            if copy {
                let m = l.chat.lock().unwrap().stored[0].clone();
                l.e.ws().apply_message(serde_json::from_value(m).unwrap());
                assert!(l.item("one").is_none());
            }
            l.reconnect();
            l.until_sent().await;
            wait_until("the reactions", || l.count("react") >= 2).await;
            l.reconnect();
            l.release();
            l.send("last");
            l.until_sent().await;
            let calls = l.chat.lock().unwrap().calls.clone();
            let reacts = calls.iter().filter(|c| c.starts_with("react"));
            assert_eq!(reacts.collect::<Vec<_>>(), ["react :one:", "react :two:"]);
            assert_eq!(l.stored(), ["one", "last"]);
        }
    }
}

/// A poll's send failed or was given up, and the look for it fails too; then the
/// stream brings the poll. It gets its option reactions, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_poll_the_stream_brings_gets_its_reactions() {
    for queue in [false, true] {
        for given_up in [false, true] {
            let answer = if given_up {
                Answer::Late
            } else {
                Answer::StoreAndReset
            };
            let mut l = Live::new(&[answer]).await;
            let bad = [Look::BadGateway; 2];
            l.chat.lock().unwrap().looks.extend(bad);
            send_one_of(&mut l, queue).await;
            let id = l.item("one").unwrap().message.id;
            let sid = l.e.sid.clone();
            let options = [":one:".into(), ":two:".into()];
            crate::room::composer::poll_reactions_restore(&sid, &id, &options);
            if given_up {
                l.reconnect();
            }
            l.until("the look failed", |l| {
                l.waiting("one") == Some(WaitFor::NextTry)
            })
            .await;
            assert_eq!(l.count("react"), 0);
            let m = l.chat.lock().unwrap().stored[0].clone();
            l.e.ws().apply_message(serde_json::from_value(m).unwrap());
            assert!(l.item("one").is_none());
            l.update(Message::Noop);
            wait_until("the reactions", || l.count("react") >= 2).await;
            l.reconnect();
            l.release();
            l.send("last");
            l.until_sent().await;
            assert_eq!(l.count("react"), 2);
            assert_eq!(l.stored(), ["one", "last"]);
        }
    }
}

/// The user reads that the option reactions could not be added, also when the
/// stream brings the poll before its send is answered.
#[tokio::test(flavor = "multi_thread")]
async fn refused_reactions_are_said_whatever_comes_first() {
    for stream_first in [false, true] {
        let mut l = Live::new(&[Answer::Late]).await;
        l.chat.lock().unwrap().no_react = true;
        send_one_of(&mut l, false).await;
        let id = l.item("one").unwrap().message.id;
        crate::room::composer::poll_reactions_restore(&l.e.sid.clone(), &id, &[":one:".into()]);
        let toasts = l.e.app.toasts.len();
        if stream_first {
            let m = l.chat.lock().unwrap().stored[0].clone();
            l.e.ws().apply_message(serde_json::from_value(m).unwrap());
            assert!(l.item("one").is_none());
            l.update(Message::Noop);
        }
        l.release();
        l.until("the refusal is said", |l| l.e.app.toasts.len() > toasts)
            .await;
        assert_eq!(l.e.app.toasts.len(), toasts + 1);
        assert_eq!(l.count("react"), 1);
    }
}

/// A poll that arrived and was deleted gets no reactions, nor does a scheduled
/// one while it waits or when the user deletes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_poll_that_is_not_there_gets_no_reactions() {
    use crate::room::composer::{poll_reactions_peek, poll_reactions_restore};
    let mut l = Live::new(&[Answer::StoreAndReset]).await;
    let sid = l.e.sid.clone();
    let m = l.e.ws().new_local_message("a", "later", None, false);
    let later = m.id.clone();
    l.e.ws().schedule_message(m, i64::MAX);
    poll_reactions_restore(&sid, &later, &[":one:".into()]);
    l.chat.lock().unwrap().looks.push_back(Look::Hidden);
    l.send("one");
    let id = l.item("one").unwrap().message.id;
    poll_reactions_restore(&sid, &id, &[":one:".into()]);
    l.until_sent().await;
    assert!(poll_reactions_peek(&sid, &id).is_empty());
    assert_eq!(poll_reactions_peek(&sid, &later), [":one:"]);
    let delete = crate::drafts::missed::MissedMsg::Delete(sid.clone(), later.clone());
    l.e.app.missed_scheduled();
    l.update(Message::Missed(delete));
    assert!(l.e.s().workspace.scheduled().is_empty());
    // Time for a request that must not come.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(l.count("react"), 0);
}

/// Encrypted meanwhile, a send given up asks for the user's word unless the
/// resync brought the message.
#[tokio::test(flavor = "multi_thread")]
async fn the_resync_brings_a_send_given_up() {
    let mut l = Live::new(&[Answer::Late]).await;
    l.allow_plaintext().await;
    l.send("one");
    l.until_called("send one").await;
    l.lost();
    l.back();
    let (sid, epoch, link) = {
        let s = l.e.s();
        (s.id.clone(), s.generation, s.sync_run.link)
    };
    let delta = rustket_core::sync::DeltaData {
        rooms: rocketchat::models::UpdatedSince {
            update: vec![encrypted_a()],
            ..Default::default()
        },
        ..Default::default()
    };
    let m = l.chat.lock().unwrap().stored[0].clone();
    let rooms = vec![Ok(rustket_core::sync::RoomSync {
        rid: "a".into(),
        updated: vec![serde_json::from_value(m).unwrap()],
        ..Default::default()
    })];
    let delta = Ok(Box::new(delta));
    l.update(Message::Resynced(sid, epoch, link, delta, rooms));
    assert!(l.item("one").is_none());
    assert_eq!((l.count("send"), l.count("get")), (1, 0));
}

/// After a reconnect the queue's own pause ends within seconds and its tries
/// count anew; the pause of a rate limit stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_reconnect_shortens_the_pauses() {
    let now = || chrono::Utc::now().timestamp_millis();
    let mut l = Live::new(&[Answer::BadGateway, Answer::BadGateway]).await;
    l.send("one");
    l.until("it waits", |l| l.waits("one") && l.retry_pending())
        .await;
    let id = l.item("one").unwrap().message.id;
    let far = now() + 240_000;
    let c = &mut l.e.sm().cache;
    c.retry.insert(id.clone(), far);
    c.tries.insert(id.clone(), MAX_SEND_TRIES);
    l.lost();
    l.back();
    assert_eq!(l.e.s().cache.due(&id), Some(far), "not before the resync");
    l.resynced(Default::default());
    let at = l.e.s().cache.due(&id).unwrap();
    assert!(at <= now() + RETRY_RECONNECTED_MS, "{at}");
    assert!(l.e.s().cache.tries.is_empty());
    assert_eq!(l.waiting("one"), Some(WaitFor::NextTry));
    // Only once for a connection.
    l.e.sm().cache.retry.insert(id.clone(), far);
    l.update(Message::Noop);
    assert_eq!(l.e.s().cache.due(&id), Some(far));

    l.e.sm().cache.paused = Some(far);
    l.reconnect();
    assert_eq!(l.e.s().cache.due(&id), Some(far));
    l.retry_due();
    l.until_sent().await;
    assert_eq!(l.stored(), ["one"]);
}

/// Sign-out while the queue looks a message up: it is not posted any more,
/// with a cache on disk or without one.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_stops_the_queues_sends() {
    for disk in [true, false] {
        let mut l = Live::new(&[Answer::Hang]).await;
        if !disk {
            l.e.app.offline = Caches::default();
        }
        send_one_of(&mut l, true).await;
        let task = l.e.s().cache.sending.values().next().unwrap().clone();
        let id = l.item("one").unwrap().message.id;
        let sid = l.e.sid.clone();
        let _ = purge(&mut l.e.app, &sid);
        assert!(task.is_aborted(), "{disk}");
        assert!(!crate::room::composer::outbox_sending(&sid, &id));
        assert!(l.e.s().cache.sending.is_empty());
    }
}

/// Nothing of a composer's send is kept for an account that signed out or
/// whose session was replaced, when the message is not unsent any more.
#[tokio::test(flavor = "multi_thread")]
async fn no_result_is_kept_for_a_message_that_is_gone() {
    use crate::room::composer::outbox_sending;
    // The session was replaced, and the stream brought the message.
    let mut l = Live::new(&[Answer::Late]).await;
    l.send("one");
    l.until_called("send one").await;
    let id = l.item("one").unwrap().message.id;
    let sid = l.e.sid.clone();
    let m = l.chat.lock().unwrap().stored[0].clone();
    l.e.ws().apply_message(serde_json::from_value(m).unwrap());
    l.e.sm().generation += 1;
    assert!(outbox_sending(&sid, &id));
    l.release();
    l.until("its result", |_| !outbox_sending(&sid, &id)).await;

    let mut l = Live::new(&[Answer::Late]).await;
    l.send("one");
    l.until_called("send one").await;
    let id = l.item("one").unwrap().message.id;
    let sid = l.e.sid.clone();
    l.e.sm().reset();
    let _ = purge(&mut l.e.app, &sid);
    assert!(!outbox_sending(&sid, &id));
}

/// A scheduled message that falls due while the rooms are being brought up to
/// date is judged after that: one accepted for encryption is not turned away
/// by a state from before. When the catch-up takes longer than the grace time
/// it is not missed: it waits in its room, and goes out by the state that came.
#[tokio::test(flavor = "multi_thread")]
async fn a_scheduled_message_is_judged_by_a_room_up_to_date() {
    use rocketchat::SessionEvent as E;
    use rocketchat::session::{ConnectionState as Link, ResyncReason};
    use rustket_core::scheduled::MISSED_GRACE_MS;
    for long in [false, true] {
        let (mut l, _) = encrypting(&[], false).await;
        let m = l.e.ws().new_local_message("a", "secret", None, false);
        let id = m.id.clone();
        l.e.ws().schedule_message(m, 5_000);
        switch_off(&mut l, Off::Room).await;
        // As `after_update` does, with the test's clock.
        let tick = |l: &mut Live, at: i64| {
            let missed = tick_scheduled(l.e.sm(), at);
            let there = l.e.s().workspace.scheduled().get(&id).map(|s| s.missed);
            (missed.len(), there)
        };
        let quiet = |l: &mut Live, e| {
            rustket_core::session::apply_event(l.e.ws(), &e);
        };
        quiet(&mut l, E::Connection(Link::Connecting));
        quiet(
            &mut l,
            E::Resync {
                reason: ResyncReason::Reconnected,
                complete: true,
            },
        );
        assert_eq!(tick(&mut l, 5_000), (0, Some(false)));
        let end = 5_000 + MISSED_GRACE_MS;
        assert_eq!(tick(&mut l, end), (0, Some(false)));
        if long {
            assert_eq!(tick(&mut l, end + 1), (0, None));
            l.update(Message::Noop);
            assert_eq!(l.waiting("secret"), Some(WaitFor::Encryption));
            assert_eq!(l.count("send"), 0);
        }
        let ws = l.e.ws();
        let _ = rustket_core::sync::driver::room_marks(ws, []);
        let delta = rustket_core::sync::DeltaData {
            rooms: rocketchat::models::UpdatedSince {
                update: vec![encrypted_a()],
                ..Default::default()
            },
            ..Default::default()
        };
        let delta = Ok::<_, String>(delta);
        assert!(rustket_core::sync::driver::apply_resync(ws, delta, Vec::new()).is_none());
        assert_eq!(tick(&mut l, end + 1), (0, None), "it is on its way");
        assert!(l.item("secret").is_some());
        l.update(Message::Noop);
        l.until_sent().await;
        let bodies = l.chat.lock().unwrap().bodies.clone();
        assert_eq!(bodies.len(), 1);
        assert!(!bodies[0].contains("secret"));
    }
}

/// A new connection while a resync runs: the running one is given up, its late
/// result is dropped, and the new one brings the rooms up to date.
#[tokio::test(flavor = "multi_thread")]
async fn a_reconnect_gives_up_the_running_resync() {
    let mut l = Live::new(&[]).await;
    l.lost();
    l.back();
    let (sid, epoch, first) = {
        let s = l.e.s();
        (s.id.clone(), s.generation, s.sync_run.link)
    };
    let old = l.e.s().sync_task.clone().unwrap();
    let since = l.e.s().workspace.last_sync();
    l.lost();
    assert!(!old.is_aborted());
    l.back();
    assert!(old.is_aborted());
    let s = l.e.s();
    assert!(s.syncing && !s.resync_pending);
    assert_eq!(s.workspace.last_sync(), since);
    let late = rustket_core::sync::DeltaData {
        next_since: RcDate::from_millis(9_000),
        ..Default::default()
    };
    let late = Message::Resynced(sid, epoch, first, Ok(Box::new(late)), Vec::new());
    l.update(late);
    let s = l.e.s();
    assert!(s.syncing, "the new one still runs");
    assert_eq!(s.workspace.last_sync(), since);
    assert!(!s.workspace.is_up_to_date());
    l.resynced(Default::default());
    assert!(!l.e.s().syncing);
}

/// The second `Reconnected` of one connection, once its streams are whole,
/// gives nothing up: the resync runs on the connection that is there.
#[tokio::test(flavor = "multi_thread")]
async fn the_same_connection_does_not_give_its_resync_up() {
    let mut l = Live::new(&[]).await;
    let sign = |complete| rocketchat::SessionEvent::Resync {
        reason: rocketchat::session::ResyncReason::Reconnected,
        complete,
    };
    l.lost();
    l.event(sign(false));
    let task = l.e.s().sync_task.clone().unwrap();
    l.event(sign(true));
    assert!(!task.is_aborted());
    assert!(l.e.s().syncing && l.e.s().resync_pending);
}
