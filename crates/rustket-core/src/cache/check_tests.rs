//! Damage and newer schemas: what a start and a running worker do with them,
//! what is taken over, and the check of the whole file.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use rocketchat::models::{Message, RoomType, Setting};
use rusqlite::Connection;
use serde_json::json;

use super::check::{Checks, Found, Probe, Running};
use super::*;
use crate::test_util::{msg, room, sub};

const DAY: i64 = 24 * 60 * 60 * 1000;
/// Bounds a wait for something that must happen.
const WAIT: Duration = Duration::from_secs(30);
/// A delay no test reaches.
const NEVER: Duration = Duration::from_secs(3600);

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn aside(dir: &Path) -> PathBuf {
    dir.join(format!("{FILE_NAME}.broken"))
}

/// A connection beside the cache's own.
fn raw(dir: &Path) -> Connection {
    Connection::open(dir.join(FILE_NAME)).unwrap()
}

fn unsent(id: &str) -> OutboxEntry {
    OutboxEntry {
        message: msg(id, "R1", 5, "u1"),
        queued: true,
        maybe_sent: false,
        error: None,
        send_at: None,
        scheduled: false,
        reactions: Vec::new(),
    }
}

fn scheduled(id: &str) -> OutboxEntry {
    OutboxEntry {
        queued: false,
        send_at: Some(1_900_000_000_000),
        reactions: vec![":one:".into()],
        ..unsent(id)
    }
}

fn typed(text: &str) -> CachedDraft {
    CachedDraft {
        rid: "R1".into(),
        tmid: None,
        text: text.into(),
    }
}

fn settings(value: &str) -> Batch {
    Batch {
        settings: Some(vec![Setting {
            id: "Site_Name".into(),
            value: json!(value),
            ..Default::default()
        }]),
        ..Default::default()
    }
}

/// A closed cache of `user` with rooms, messages and typed texts.
fn filled(dir: &Path, user: &str) {
    let (mut db, _) = CacheDb::open(dir, user).unwrap();
    let mut failed = unsent("o2");
    (failed.queued, failed.error) = (false, Some("refused".into()));
    let mut outbox = vec![unsent("o1"), failed, scheduled("s1")];
    for e in &mut outbox {
        e.message.u.id = user.to_owned();
    }
    db.write(Batch {
        full: Some(Box::new(CachedState {
            subscriptions: vec![sub("R1", "one", RoomType::Channel)],
            rooms: vec![room("R1", "one", RoomType::Channel)],
            ..Default::default()
        })),
        timelines: vec![rows()],
        outbox: Some(outbox),
        drafts: Some(vec![typed("half a thought")]),
        ..Default::default()
    })
    .unwrap();
}

fn rows() -> CachedTimeline {
    let messages: Vec<Message> = (0..20)
        .map(|i| msg(&format!("m{i:02}"), "R1", 1_000 + i, "u2"))
        .collect();
    CachedTimeline {
        key: TimelineKey::room("R1"),
        parent: None,
        messages,
    }
}

/// Overwrites the first page of `table` in a closed database.
fn damage(dir: &Path, table: &str) {
    use std::io::{Seek, SeekFrom, Write};
    let conn = raw(dir);
    let page: u64 = conn
        .query_row(
            "SELECT rootpage FROM sqlite_master WHERE name = ?1",
            [table],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
        .try_into()
        .unwrap();
    let size: u64 = conn
        .query_row("PRAGMA page_size", [], |r| r.get::<_, i64>(0))
        .unwrap()
        .try_into()
        .unwrap();
    drop(conn);
    assert!(!dir.join(format!("{FILE_NAME}-wal")).exists());
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .open(dir.join(FILE_NAME))
        .unwrap();
    f.seek(SeekFrom::Start((page - 1) * size)).unwrap();
    f.write_all(&vec![0xff; usize::try_from(size).unwrap()])
        .unwrap();
}

/// The file says it was found sound `ago` ms ago.
fn checked_ago(dir: &Path, ago: i64) {
    raw(dir)
        .execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('checked_at', ?1)",
            [(now() - ago).to_string()],
        )
        .unwrap();
}

fn checked_at(dir: &Path) -> Option<i64> {
    raw(dir)
        .query_row("SELECT value FROM meta WHERE key = 'checked_at'", [], |r| {
            r.get::<_, String>(0)
        })
        .ok()
        .and_then(|v| v.parse().ok())
}

fn probe(hold: bool) -> (Arc<Probe>, mpsc::Receiver<()>) {
    let (entered, rx) = mpsc::channel();
    let probe = Probe {
        begun: AtomicUsize::new(0),
        hold: AtomicBool::new(hold),
        inside: false,
        steps: Arc::default(),
        entered,
    };
    (Arc::new(probe), rx)
}

async fn worker(dir: &Path, delay: Duration, probe: &Arc<Probe>) -> Opened {
    worker_replacing(dir, delay, probe, NEVER).await
}

async fn worker_replacing(
    dir: &Path,
    delay: Duration,
    probe: &Arc<Probe>,
    replace_every: Duration,
) -> Opened {
    let checks = Checks {
        delay,
        replace_every,
        probe: Some(probe.clone()),
    };
    CacheHandle::open_with(dir.to_owned(), "u1".into(), None, checks)
        .await
        .unwrap()
}

/// Waits for `cond`.
async fn until(what: &str, mut cond: impl FnMut() -> bool) {
    let end = std::time::Instant::now() + WAIT;
    while !cond() {
        assert!(std::time::Instant::now() < end, "never: {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Bounds a window in which no further check may begin.
async fn no_more_checks(p: &Probe, begun: usize) {
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(p.begun.load(Ordering::Acquire), begun);
}

/// Files under `dir` this process holds open.
#[cfg(target_os = "linux")]
fn held(dir: &Path) -> usize {
    std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|e| std::fs::read_link(e.ok()?.path()).ok())
        .filter(|p| p.starts_with(dir))
        .count()
}

/// What [`filled`] stored, as it comes back from a file moved aside: an unsent
/// message is looked up before it goes out.
fn assert_taken_over(outbox: &[OutboxEntry], drafts: &[CachedDraft]) {
    let ids: Vec<&str> = outbox.iter().map(|e| e.message.id.as_str()).collect();
    assert_eq!(ids, ["o1", "o2", "s1"]);
    assert!(outbox[0].queued && outbox[0].maybe_sent);
    assert!(!outbox[1].queued && !outbox[1].maybe_sent);
    assert_eq!(outbox[1].error.as_deref(), Some("refused"));
    assert_eq!(outbox[2].send_at, Some(1_900_000_000_000));
    assert_eq!(outbox[2].reactions, [":one:"]);
    assert_eq!(drafts, [typed("half a thought")]);
}

// --- damage at the open ------------------------------------------------------

#[tokio::test]
async fn damaged_documents_give_a_fresh_file_at_the_open() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    damage(tmp.path(), "docs");
    let o = CacheHandle::open(tmp.path().to_owned(), "u1".into(), None)
        .await
        .unwrap();
    assert_eq!(o.report.moved_aside, Some(aside(tmp.path())));
    assert!(o.state.is_empty());
    assert_taken_over(&o.outbox, &o.drafts);
    o.handle.write(settings("new"));
    assert!(o.handle.flush_blocking(WAIT));
    assert!(!o.handle.take_write_failed());
}

#[tokio::test]
async fn a_damaged_preload_gives_a_fresh_file_at_the_open() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    damage(tmp.path(), "messages");
    let key = TimelineKey::room("R1");
    let o = CacheHandle::open(tmp.path().to_owned(), "u1".into(), Some(key))
        .await
        .unwrap();
    assert!(o.report.moved_aside.is_some() && o.preloaded.is_none());
    assert_taken_over(&o.outbox, &o.drafts);
}

#[tokio::test]
async fn a_damaged_header_gives_a_fresh_file() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    let path = tmp.path().join(FILE_NAME);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[..100].fill(0xff);
    std::fs::write(&path, bytes).unwrap();
    let o = CacheHandle::open(tmp.path().to_owned(), "u1".into(), None)
        .await
        .unwrap();
    assert!(o.report.moved_aside.is_some());
    assert!(o.state.is_empty() && o.outbox.is_empty() && o.drafts.is_empty());
    o.handle.write(settings("new"));
    assert!(o.handle.flush_blocking(WAIT));
    assert!(!o.handle.take_write_failed());
}

/// Text that is no text is damage SQLite does not see.
#[tokio::test]
async fn a_garbled_row_gives_a_fresh_file() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    raw(tmp.path())
        .execute("UPDATE docs SET json = CAST(x'ff' AS TEXT)", [])
        .unwrap();
    let o = CacheHandle::open(tmp.path().to_owned(), "u1".into(), None)
        .await
        .unwrap();
    assert!(o.report.moved_aside.is_some());
    assert_taken_over(&o.outbox, &o.drafts);
}

/// One wrong byte in the name of a column: `quick_check` finds the file sound,
/// and no statement works.
#[tokio::test]
async fn a_garbled_schema_gives_a_fresh_file() {
    for (table, from, to) in [
        ("scheduled", "json TEXT", "jsoX TEXT"),
        ("outbox", "queued INTEGER", "queueX INTEGER"),
        ("meta", "value TEXT", "valuX TEXT"),
        ("drafts", "text TEXT", "texX TEXT"),
        ("docs", "json TEXT", "jsoX TEXT"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        filled(tmp.path(), "u1");
        let path = tmp.path().join(FILE_NAME);
        let mut b = std::fs::read(&path).unwrap();
        let find = |b: &[u8], from: usize, what: &str| {
            let mut all = b[from..].windows(what.len());
            from + all.position(|w| w == what.as_bytes()).expect(what)
        };
        let at = find(&b, 0, &format!("CREATE TABLE {table} ("));
        let at = find(&b, at, from);
        b[at..at + to.len()].copy_from_slice(to.as_bytes());
        std::fs::write(&path, b).unwrap();
        let sound: String = raw(tmp.path())
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sound, "ok", "{table}");
        let o = CacheHandle::open(tmp.path().to_owned(), "u1".into(), None)
            .await
            .unwrap();
        assert!(o.report.moved_aside.is_some(), "{table}");
        o.handle.write(settings("new"));
        assert!(o.handle.flush_blocking(WAIT), "{table}");
        assert!(!o.handle.take_write_failed(), "{table}");
        if matches!(table, "docs" | "scheduled") {
            assert!(o.outbox.iter().any(|e| e.message.id == "o1"), "{table}");
        }
    }
}

/// A search SQLite refuses for its length is no damage.
#[tokio::test]
async fn a_search_of_too_many_words_keeps_the_file() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    let (db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    let words: Vec<String> = (0..40_000).map(|i| format!("w{i}")).collect();
    let query = crate::search::SearchQuery::parse(&words.join(" "));
    let ctx = crate::search::MatchCtx {
        user_id: "u1".into(),
        username: "me".into(),
        offset: chrono::FixedOffset::east_opt(0).unwrap(),
    };
    let matcher = crate::search::LocalMatcher::new(&query, &ctx).unwrap();
    let refused = db.search(&matcher, None, 10, &|| false).unwrap_err();
    assert!(!db::is_corruption(&refused), "{refused}");
}

/// A failed write is told once, not again after the rescue.
#[tokio::test(flavor = "multi_thread")]
async fn a_write_that_met_the_damage_is_told_once() {
    for _ in 0..10 {
        let tmp = tempfile::tempdir().unwrap();
        filled(tmp.path(), "u1");
        damage(tmp.path(), "messages");
        let (p, _entered) = probe(false);
        let h = worker(tmp.path(), NEVER, &p).await.handle;
        h.write(Batch {
            timelines: vec![rows()],
            outbox: Some(vec![unsent("o3")]),
            ..Default::default()
        });
        // Asked all the while, as an app does that has much to write.
        until("the failure", || h.take_write_failed()).await;
        h.flushed().await;
        assert!(!h.take_write_failed());
    }
}

// --- damage while running ------------------------------------------------------

/// Opens a cache whose damage the open does not meet, lets `step` meet it, and
/// looks for the fresh file.
async fn met_by<F: Future<Output = ()>>(step: impl FnOnce(CacheHandle) -> F) {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    damage(tmp.path(), "messages");
    let (p, _entered) = probe(false);
    let o = worker(tmp.path(), NEVER, &p).await;
    assert_eq!(o.report.moved_aside, None);
    assert!(!o.state.is_empty());
    tokio::time::timeout(WAIT, step(o.handle.clone()))
        .await
        .expect("an answer");
    o.handle.flushed().await;
    assert!(aside(tmp.path()).exists());
    assert!(o.handle.take_write_failed(), "the app writes all again");
    // The new file works, and what was typed is in it.
    o.handle.write(Batch {
        timelines: vec![rows()],
        ..Default::default()
    });
    let t = o.handle.timeline(TimelineKey::room("R1")).await.unwrap();
    assert_eq!(t.messages.len(), 20);
    assert!(!o.handle.take_write_failed());
    assert!(o.handle.flush_blocking(WAIT));
    let (db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    assert_taken_over(&db.load_outbox().unwrap(), &db.load_drafts().unwrap());
}

#[tokio::test]
async fn damage_met_by_a_timeline_gives_a_fresh_file() {
    met_by(|h| async move {
        assert_eq!(h.timeline(TimelineKey::room("R1")).await, None);
    })
    .await;
}

#[tokio::test]
async fn damage_met_by_a_search_gives_a_fresh_file() {
    met_by(|h| async move {
        use crate::search::{LocalMatcher, MatchCtx, SearchQuery};
        let ctx = MatchCtx {
            user_id: "u1".into(),
            username: "u1".into(),
            offset: chrono::FixedOffset::east_opt(0).unwrap(),
        };
        let query = SearchQuery::parse("kumquat");
        let words = LocalMatcher::new(&query, &ctx).unwrap();
        assert!(h.search(words, None, 10).await.is_empty());
    })
    .await;
}

/// The question whether a message is on the disk is answered from the file:
/// yes only for one that was written.
#[tokio::test]
async fn an_unsent_message_is_there_once_it_was_written() {
    let tmp = tempfile::tempdir().unwrap();
    let (p, _entered) = probe(false);
    let h = worker(tmp.path(), NEVER, &p).await.handle;
    assert!(!h.holds_unsent("o3".into()).await);
    h.write(Batch {
        outbox: Some(vec![unsent("o3")]),
        ..Default::default()
    });
    assert!(h.holds_unsent("o3".into()).await);
    assert!(!h.holds_unsent("o4".into()).await);
    // A file that takes no write.
    raw(tmp.path()).execute("DROP TABLE outbox", []).unwrap();
    h.write(Batch {
        outbox: Some(vec![unsent("o4")]),
        ..Default::default()
    });
    assert!(!h.holds_unsent("o4".into()).await);
}

#[tokio::test]
async fn damage_met_by_a_write_gives_a_fresh_file() {
    met_by(|h| async move {
        h.write(Batch {
            timelines: vec![rows()],
            ..Default::default()
        });
        h.flushed().await;
    })
    .await;
}

/// What is unsent in the write that met the damage is not older afterwards
/// than what was taken over.
#[tokio::test]
async fn the_write_that_met_the_damage_keeps_its_unsent_texts() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    damage(tmp.path(), "messages");
    let (p, _entered) = probe(false);
    let h = worker(tmp.path(), NEVER, &p).await.handle;
    h.write(Batch {
        timelines: vec![rows()],
        outbox: Some(vec![unsent("o3")]),
        drafts: Some(vec![typed("a whole thought")]),
        ..Default::default()
    });
    assert!(h.flush_blocking(WAIT));
    let (db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    assert_eq!(db.load_outbox().unwrap(), [unsent("o3")]);
    assert_eq!(db.load_drafts().unwrap(), [typed("a whole thought")]);
}

/// Writes the rows, garbles them, and lets a read meet the damage.
async fn garble_and_read(h: &CacheHandle, dir: &Path) {
    h.write(Batch {
        timelines: vec![rows()],
        ..Default::default()
    });
    h.flushed().await;
    raw(dir)
        .execute("UPDATE messages SET json = CAST(x'ff' AS TEXT)", [])
        .unwrap();
    assert_eq!(h.timeline(TimelineKey::room("R1")).await, None);
}

/// A second damage on the same day: no cache any more, but answers, and
/// nothing that asks for one rewrite after the other. A newer schema at the
/// open is no damage.
#[tokio::test]
async fn a_second_damage_ends_the_cache_for_this_start() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    newer_schema(tmp.path());
    let (p, _entered) = probe(false);
    let o = worker(tmp.path(), NEVER, &p).await;
    assert!(o.report.moved_aside.is_some());
    let h = o.handle;
    garble_and_read(&h, tmp.path()).await;
    assert!(h.take_write_failed(), "the first damage");
    garble_and_read(&h, tmp.path()).await;
    let key = TimelineKey::room("R1");
    assert!(!h.take_write_failed());
    h.write(settings("lost"));
    assert_eq!(h.timeline(key).await, None);
    assert!(!h.take_write_failed());
    assert!(h.clear().await.is_err());
    assert_eq!(h.size().await, 0);
    h.destroy().await.unwrap();
    assert!(!tmp.path().exists());
}

/// In a run of weeks a later damage is mended as the first was.
#[tokio::test]
async fn a_damage_on_another_day_gives_a_fresh_file_again() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    let (p, _entered) = probe(false);
    let h = worker_replacing(tmp.path(), NEVER, &p, Duration::ZERO)
        .await
        .handle;
    for _ in 0..3 {
        garble_and_read(&h, tmp.path()).await;
        assert!(h.take_write_failed());
    }
    assert!(h.flush_blocking(WAIT));
    let (db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    assert_taken_over(&db.load_outbox().unwrap(), &db.load_drafts().unwrap());
}

/// A stored document whose JSON is cut stops every write that looks into it:
/// damage, though SQLite finds the file sound.
#[tokio::test]
async fn a_cut_document_gives_a_fresh_file() {
    for kind in ["room", "thread_parent", "later_msg"] {
        let tmp = tempfile::tempdir().unwrap();
        filled(tmp.path(), "u1");
        put_document(tmp.path(), kind, r#"{"_id":"R1","rid":"R1""#);
        let (p, _entered) = probe(false);
        let h = worker(tmp.path(), NEVER, &p).await.handle;
        h.write(all_again(kind));
        h.flushed().await;
        assert!(h.take_write_failed(), "{kind}");
        let rows = h.timeline(TimelineKey::room("R1")).await;
        assert!(rows.is_none(), "{kind}: a fresh file");
        h.write(all_again(kind));
        assert!(h.flush_blocking(WAIT));
        assert!(!h.take_write_failed(), "{kind}");
        let (db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
        assert_eq!(db.load_outbox().unwrap(), [unsent("o3")], "{kind}");
    }
}

/// A document SQLite does not take but serde does is one this code could have
/// written: a fresh file would get it again, so none is started.
#[tokio::test]
async fn a_whole_document_is_never_damage() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    let deep = format!(
        r#"{{"_id":"R1","rid":"R1","x":{}{}}}"#,
        "[".repeat(1_100),
        "]".repeat(1_100)
    );
    put_document(tmp.path(), "thread_parent", &deep);
    let (p, _entered) = probe(false);
    let h = worker(tmp.path(), NEVER, &p).await.handle;
    for _ in 0..3 {
        h.write(all_again("thread_parent"));
        h.flushed().await;
        assert!(h.take_write_failed());
        let rows = h.timeline(TimelineKey::room("R1")).await;
        assert!(rows.is_some(), "still the same file");
    }
}

fn put_document(dir: &Path, kind: &str, json: &str) {
    raw(dir)
        .execute(
            "INSERT OR REPLACE INTO docs (kind, id, json) VALUES (?1, 'R1', ?2)",
            [kind, json],
        )
        .unwrap();
}

/// A write that looks into the stored documents of `kind`.
fn all_again(kind: &str) -> Batch {
    let full = CachedState {
        subscriptions: vec![sub("R1", "one", RoomType::Channel)],
        rooms: vec![room("R1", "one", RoomType::Channel)],
        ..Default::default()
    };
    Batch {
        full: (kind != "room").then(|| Box::new(full)),
        outbox: Some(vec![unsent("o3")]),
        ..Default::default()
    }
}

// --- what must not stay readable ---------------------------------------------------

/// Whether a file in `dir` holds `text`.
fn on_disk(dir: &Path, text: &str) -> bool {
    std::fs::read_dir(dir).unwrap().any(|f| {
        let bytes = std::fs::read(f.unwrap().path()).unwrap();
        bytes.windows(text.len()).any(|w| w == text.as_bytes())
    })
}

/// [`filled`] with texts to look for, and a damaged `messages`.
fn filled_with_marks(dir: &Path) {
    filled(dir, "u1");
    let (mut db, _) = CacheDb::open(dir, "u1").unwrap();
    let mut e = unsent("o1");
    e.message.msg = "TYPEDMESSAGE".into();
    db.write(Batch {
        outbox: Some(vec![e]),
        drafts: Some(vec![typed("TYPEDDRAFT")]),
        interrupted_uploads: Some(vec!["CUTUPLOAD".into()]),
        ..Default::default()
    })
    .unwrap();
    drop(db);
    damage(dir, "messages");
}

/// The room turned encrypted, and the write that takes its texts away met the
/// damage: they are in no file.
#[tokio::test]
async fn a_scrub_that_meets_the_damage_is_done() {
    let tmp = tempfile::tempdir().unwrap();
    filled_with_marks(tmp.path());
    let (p, _entered) = probe(false);
    let h = worker(tmp.path(), NEVER, &p).await.handle;
    h.write(Batch {
        timelines: vec![rows()],
        outbox: Some(Vec::new()),
        drafts: Some(Vec::new()),
        scrub: true,
        ..Default::default()
    });
    h.flushed().await;
    assert!(h.take_write_failed(), "it met the damage");
    assert!(!on_disk(tmp.path(), "TYPEDMESSAGE"));
    assert!(!on_disk(tmp.path(), "TYPEDDRAFT"));

    // The word to scrub is kept also without a set of unsent texts.
    let tmp = tempfile::tempdir().unwrap();
    filled_with_marks(tmp.path());
    let h = worker(tmp.path(), NEVER, &p).await.handle;
    h.write(Batch {
        timelines: vec![rows()],
        scrub: true,
        ..Default::default()
    });
    h.flushed().await;
    assert!(h.take_write_failed(), "it met the damage");
    let wal = tmp.path().join(format!("{FILE_NAME}-wal"));
    assert_eq!(std::fs::metadata(wal).unwrap().len(), 0);
    assert!(!aside(tmp.path()).exists());
}

/// Another step met the damage. The app writes all again and does not know
/// that a text it leaves out was taken over: it is in no file either.
#[tokio::test]
async fn texts_left_out_after_a_rescue_are_in_no_file() {
    for by_check in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        filled_with_marks(tmp.path());
        let (p, _entered) = probe(false);
        let delay = if by_check { Duration::ZERO } else { NEVER };
        let h = worker(tmp.path(), delay, &p).await.handle;
        if by_check {
            h.write(settings("live"));
        } else {
            assert_eq!(h.timeline(TimelineKey::room("R1")).await, None);
        }
        let failed = h.clone();
        until("the fresh file", move || failed.take_write_failed()).await;
        // A write that leaves nothing out does not use the scrub up.
        h.write(settings("live again"));
        h.flushed().await;
        for text in ["TYPEDMESSAGE", "TYPEDDRAFT"] {
            assert!(on_disk(tmp.path(), text), "taken over: {text}");
        }
        h.write(Batch {
            outbox: Some(Vec::new()),
            ..Default::default()
        });
        h.flushed().await;
        assert!(!on_disk(tmp.path(), "TYPEDMESSAGE"));
        h.write(Batch {
            drafts: Some(Vec::new()),
            ..Default::default()
        });
        h.flushed().await;
        assert!(!on_disk(tmp.path(), "TYPEDDRAFT"));
    }
}

/// The names of uploads are taken over, and scrubbed, in the same way.
#[test]
fn names_of_uploads_left_out_after_a_rescue_are_in_no_file() {
    let tmp = tempfile::tempdir().unwrap();
    filled_with_marks(tmp.path());
    let (mut db, _) = CacheDb::replace(tmp.path(), "u1").unwrap();
    db.write(settings("live")).unwrap();
    assert!(on_disk(tmp.path(), "CUTUPLOAD"));
    db.write(Batch {
        interrupted_uploads: Some(Vec::new()),
        ..Default::default()
    })
    .unwrap();
    assert!(!on_disk(tmp.path(), "CUTUPLOAD"));
}

/// A scrub deletes the file moved aside; one that cannot be deleted then goes
/// at the next scrub or at the next start.
#[test]
fn a_scrub_deletes_the_file_moved_aside() {
    let scrub = || Batch {
        scrub: true,
        ..Default::default()
    };
    let tmp = tempfile::tempdir().unwrap();
    let old = aside(tmp.path());
    // A directory in its place cannot be deleted as a file.
    let blocked = || std::fs::create_dir(&old).unwrap();
    let free = || {
        std::fs::remove_dir(&old).unwrap();
        std::fs::write(&old, b"older texts").unwrap();
    };
    let (mut db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    std::fs::write(&old, b"older texts").unwrap();
    db.write(settings("live")).unwrap();
    assert!(old.exists());
    db.write(scrub()).unwrap();
    assert!(!old.exists());

    blocked();
    db.write(scrub()).unwrap();
    free();
    db.write(scrub()).unwrap();
    assert!(!old.exists(), "at the next scrub");

    blocked();
    db.write(scrub()).unwrap();
    drop(db);
    free();
    let (db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    assert!(!old.exists(), "at the next start");
    drop(db);

    // Nothing is owed any more: a start alone deletes none.
    std::fs::write(&old, b"older texts").unwrap();
    drop(CacheDb::open(tmp.path(), "u1").unwrap());
    assert!(old.exists());
}

#[tokio::test]
async fn a_damaged_file_is_cleared() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    damage(tmp.path(), "messages");
    let (p, _entered) = probe(false);
    let o = worker(tmp.path(), NEVER, &p).await;
    o.handle.clear().await.unwrap();
    assert!(!aside(tmp.path()).exists());
    drop(o);
    let closed = tempfile::tempdir().unwrap();
    filled(closed.path(), "u1");
    damage(closed.path(), "messages");
    clear_closed(closed.path(), Some("u1")).unwrap();
    assert!(!aside(closed.path()).exists());
    let (db, _) = CacheDb::open(closed.path(), "u1").unwrap();
    assert_taken_over(&db.load_outbox().unwrap(), &db.load_drafts().unwrap());
}

// --- what is taken over ----------------------------------------------------------

#[test]
fn a_newer_schema_keeps_what_was_typed() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    raw(tmp.path())
        .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    let (db, report) = CacheDb::open(tmp.path(), "u1").unwrap();
    assert!(report.moved_aside.is_some());
    assert!(db.load_state().unwrap().is_empty());
    assert_taken_over(&db.load_outbox().unwrap(), &db.load_drafts().unwrap());
}

fn newer_schema(dir: &Path) {
    raw(dir)
        .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
}

/// A garbled row costs only itself, whichever stands behind it.
#[test]
fn a_garbled_row_costs_only_itself() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    raw(tmp.path())
        .execute_batch(
            "INSERT INTO scheduled SELECT 's2', uid, rid, send_at + 1,
                 json_set(json, '$._id', 's2') FROM scheduled;
             INSERT INTO outbox_reactions SELECT 's2', uid, list FROM outbox_reactions;
             UPDATE outbox SET json = CAST(x'ff' AS TEXT) WHERE id = 'o1';
             UPDATE scheduled SET json = CAST(x'ff' AS TEXT) WHERE id = 's1';
             UPDATE outbox_reactions SET list = CAST(x'ff' AS TEXT) WHERE id = 's1';",
        )
        .unwrap();
    let (db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    assert!(db.load_outbox().is_err(), "the damage is told");
    drop(db);
    let (db, _) = CacheDb::replace(tmp.path(), "u1").unwrap();
    let outbox = db.load_outbox().unwrap();
    let ids: Vec<&str> = outbox.iter().map(|e| e.message.id.as_str()).collect();
    assert_eq!(ids, ["o2", "s2"]);
    assert_eq!(outbox[1].reactions, [":one:"]);
}

/// Each reader tells of a garbled row of its own table.
#[test]
fn a_garbled_row_is_told() {
    for (table, column) in [
        ("outbox", "json"),
        ("scheduled", "json"),
        ("outbox_reactions", "list"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        filled(tmp.path(), "u1");
        raw(tmp.path())
            .execute(
                &format!("UPDATE {table} SET {column} = CAST(x'ff' AS TEXT)"),
                [],
            )
            .unwrap();
        let (db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
        assert!(db.load_outbox().is_err(), "{table}");
    }
}

/// Uploads an earlier process left are told once also after a rescue, to their
/// own account only.
#[tokio::test]
async fn interrupted_uploads_are_taken_over() {
    for (user, damaged) in [("u1", false), ("u1", true), ("u2", false)] {
        let tmp = tempfile::tempdir().unwrap();
        filled(tmp.path(), user);
        let (mut db, _) = CacheDb::open(tmp.path(), user).unwrap();
        db.write(Batch {
            interrupted_uploads: Some(vec!["a.png".into()]),
            ..Default::default()
        })
        .unwrap();
        drop(db);
        if damaged {
            damage(tmp.path(), "docs");
        } else {
            newer_schema(tmp.path());
        }
        let open = || CacheHandle::open(tmp.path().to_owned(), "u1".into(), None);
        let o = open().await.unwrap();
        assert!(o.report.moved_aside.is_some());
        let own: &[&str] = if user == "u1" { &["a.png"] } else { &[] };
        assert_eq!(o.interrupted_uploads, own, "{user} {damaged}");
        assert!(o.handle.flush_blocking(WAIT));
        assert!(open().await.unwrap().interrupted_uploads.is_empty());
    }
}

#[test]
fn another_users_texts_are_not_taken_over() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u2");
    // Rows of a third account beside them.
    raw(tmp.path())
        .execute_batch(&format!(
            "INSERT INTO drafts VALUES ('u3', 'R1', '', 'of the third');
             UPDATE scheduled SET uid = 'u3';
             UPDATE outbox SET json = json_remove(json, '$.u') WHERE id = 'o2';
             PRAGMA user_version = {};",
            SCHEMA_VERSION + 1
        ))
        .unwrap();
    let copy = tempfile::tempdir().unwrap();
    std::fs::copy(tmp.path().join(FILE_NAME), copy.path().join(FILE_NAME)).unwrap();
    let (db, report) = CacheDb::open(tmp.path(), "u1").unwrap();
    assert!(report.moved_aside.is_some());
    assert!(db.load_outbox().unwrap().is_empty());
    assert!(db.load_drafts().unwrap().is_empty());
    // The owner is not known: each row speaks for itself.
    raw(copy.path())
        .execute("DELETE FROM meta WHERE key = 'user_id'", [])
        .unwrap();
    let (db, _) = CacheDb::open(copy.path(), "u1").unwrap();
    assert!(db.load_outbox().unwrap().is_empty());
    assert!(db.load_drafts().unwrap().is_empty());
}

/// A table that cannot be read costs its own rows only.
#[test]
fn a_damaged_table_is_left_out() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    damage(tmp.path(), "outbox");
    raw(tmp.path())
        .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    let (db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    let outbox = db.load_outbox().unwrap();
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].message.id, "s1");
    assert_eq!(db.load_drafts().unwrap(), [typed("half a thought")]);
}

/// The room turned encrypted in the file: its texts are not written anew.
#[test]
fn texts_of_an_encrypted_room_are_not_taken_over() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    raw(tmp.path())
        .execute_batch(&format!(
            "UPDATE docs SET json = json_set(json, '$.encrypted', json('true'))
                 WHERE kind = 'room';
             PRAGMA user_version = {};",
            SCHEMA_VERSION + 1
        ))
        .unwrap();
    let (db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    assert!(db.load_outbox().unwrap().is_empty());
    assert!(db.load_drafts().unwrap().is_empty());
}

/// No fresh file could be made: the old one is where it was.
#[test]
fn a_failed_start_over_gives_the_old_file_back() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    let conn = raw(tmp.path());
    conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    drop(conn);
    // The journal's place is taken: the new database cannot be written.
    let wal = tmp.path().join(format!("{FILE_NAME}-wal"));
    std::fs::create_dir(&wal).unwrap();
    assert!(CacheDb::replace(tmp.path(), "u1").is_err());
    assert!(!aside(tmp.path()).exists());
    std::fs::remove_dir(&wal).unwrap();
    let (db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    assert_taken_over(&db.load_outbox().unwrap(), &db.load_drafts().unwrap());
}

// --- the check ---------------------------------------------------------------------

/// Damage the open does not meet does not stop it, and no check runs before
/// live data was written; then one does.
#[tokio::test]
async fn the_check_waits_for_live_data() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    let (p, entered) = probe(false);
    let h = worker(tmp.path(), Duration::ZERO, &p).await.handle;
    h.write(Batch {
        outbox: Some(vec![unsent("o1")]),
        ..Default::default()
    });
    h.timeline(TimelineKey::room("R1")).await.unwrap();
    no_more_checks(&p, 0).await;
    h.write(settings("live"));
    entered.recv_timeout(WAIT).unwrap();
    until("the time of the check", || checked_at(tmp.path()).is_some()).await;
    // Not again in this run, nor at the next start.
    h.write(settings("live again"));
    no_more_checks(&p, 1).await;
    drop(h);
    let h = worker(tmp.path(), Duration::ZERO, &p).await.handle;
    h.write(settings("next start"));
    no_more_checks(&p, 1).await;
}

#[test]
fn a_check_is_due_after_seven_days() {
    let tmp = tempfile::tempdir().unwrap();
    let (db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    let t = 1_800_000_000_000;
    assert!(db.check_due(t), "never checked");
    db.checked(t).unwrap();
    for (later, due) in [
        (0, false),
        (7 * DAY - 1, false),
        (7 * DAY, true),
        (400 * DAY, true),
        // The clock was set back: a little, and by more than a day.
        (-3_600_000, false),
        (-2 * DAY, true),
    ] {
        assert_eq!(db.check_due(t + later), due, "{later}");
    }
    // The check then leaves the present time, so it is not due at every start.
    db.checked(t - 30 * DAY).unwrap();
    assert!(!db.check_due(t - 30 * DAY + 1));
    // "Clear" is no reason to check again.
    let (mut db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    db.checked(t).unwrap();
    db.clear().unwrap();
    assert!(!db.check_due(t + 1));
}

#[tokio::test]
async fn a_check_runs_again_after_a_week_and_after_a_clock_set_back() {
    for ago in [8 * DAY, -30 * DAY] {
        let tmp = tempfile::tempdir().unwrap();
        filled(tmp.path(), "u1");
        checked_ago(tmp.path(), ago);
        let (p, entered) = probe(false);
        let h = worker(tmp.path(), Duration::ZERO, &p).await.handle;
        h.write(settings("live"));
        entered.recv_timeout(WAIT).unwrap();
        until("the present time", || {
            checked_at(tmp.path()).is_some_and(|at| (now() - at).abs() < DAY)
        })
        .await;
        h.write(settings("live again"));
        no_more_checks(&p, 1).await;
    }
}

#[tokio::test]
async fn damage_the_check_finds_gives_a_fresh_file() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    damage(tmp.path(), "messages");
    let (p, _entered) = probe(false);
    let h = worker(tmp.path(), Duration::ZERO, &p).await.handle;
    h.write(settings("live"));
    let failed = h.clone();
    until("the fresh file", move || failed.take_write_failed()).await;
    assert!(aside(tmp.path()).exists());
    let (db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    assert_taken_over(&db.load_outbox().unwrap(), &db.load_drafts().unwrap());
    drop(db);
    // The new file was just written: its check, which deletes the old one, is
    // a week away.
    h.write(settings("live again"));
    no_more_checks(&p, 1).await;
}

/// A worker whose check is running and does not end by itself.
async fn checking(dir: &Path) -> (CacheHandle, Arc<Probe>, mpsc::Receiver<()>) {
    filled(dir, "u1");
    let (p, entered) = probe(true);
    let h = worker(dir, Duration::ZERO, &p).await.handle;
    h.write(settings("live"));
    entered.recv_timeout(WAIT).unwrap();
    (h, p, entered)
}

/// Writes, reads and the wait for them do not wait for the check.
#[tokio::test]
async fn a_running_check_holds_nothing_up() {
    let tmp = tempfile::tempdir().unwrap();
    let (h, p, _entered) = checking(tmp.path()).await;
    h.write(settings("during it"));
    tokio::time::timeout(WAIT, h.flushed()).await.unwrap();
    assert!(h.timeline(TimelineKey::room("R1")).await.is_some());
    assert!(!h.take_write_failed());
    // Still the same one, not ended.
    assert_eq!(p.begun.load(Ordering::Acquire), 1);
    assert_eq!(checked_at(tmp.path()), None);
    #[cfg(target_os = "linux")]
    {
        let with = held(tmp.path());
        assert!(h.flush_blocking(WAIT));
        assert!(held(tmp.path()) < with);
    }
}

/// Quitting and a suspension: the check is over when the flush answers, does
/// not count, and comes back only with live data.
#[tokio::test]
async fn a_flush_before_the_end_stops_the_check() {
    let tmp = tempfile::tempdir().unwrap();
    let (h, p, entered) = checking(tmp.path()).await;
    assert!(h.flush_blocking(WAIT));
    // The check holds the only other reference while it runs.
    assert_eq!(Arc::strong_count(&p), 2);
    assert_eq!(checked_at(tmp.path()), None);
    // What is unsent is written also while the app is suspended.
    h.write(Batch {
        outbox: Some(vec![unsent("o1")]),
        ..Default::default()
    });
    no_more_checks(&p, 1).await;
    p.hold.store(false, Ordering::Release);
    h.write(settings("resumed"));
    entered.recv_timeout(WAIT).unwrap();
    until("the time of the check", || checked_at(tmp.path()).is_some()).await;
}

/// An interrupt ends `PRAGMA quick_check` itself, not only the statement the
/// other tests hold.
#[test]
fn a_real_check_is_interrupted() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    db.set_limits(u64::MAX, usize::MAX);
    let text = "lorem ipsum dolor ".repeat(200);
    let timelines = (0..20)
        .map(|r| {
            let rid = format!("B{r}");
            let messages = (0..100)
                .map(|i| {
                    let mut m = msg(&format!("{rid}m{i:02}"), &rid, 1_000 + i, "u2");
                    m.msg.clone_from(&text);
                    m
                })
                .collect();
            CachedTimeline {
                key: TimelineKey::room(rid),
                parent: None,
                messages,
            }
        })
        .collect();
    db.write(Batch {
        timelines,
        ..Default::default()
    })
    .unwrap();
    let check = |hold| {
        let (entered, begun) = mpsc::channel();
        let steps = Arc::new(AtomicUsize::new(0));
        let probe = Probe {
            begun: AtomicUsize::new(0),
            hold: AtomicBool::new(hold),
            inside: true,
            steps: steps.clone(),
            entered,
        };
        let checks = Checks {
            delay: Duration::ZERO,
            replace_every: NEVER,
            probe: Some(Arc::new(probe)),
        };
        let (tx, found) = mpsc::channel();
        let report = move |f| {
            let _ = tx.send(matches!(f, Found::Sound));
        };
        let running = Running::start(db.path(), &checks, report).unwrap();
        begun.recv_timeout(WAIT).unwrap();
        (running, steps, found)
    };
    let (running, steps, found) = check(false);
    assert!(found.recv_timeout(WAIT).unwrap(), "sound");
    drop(running);
    let whole = steps.load(Ordering::Acquire);
    assert!(whole > 200, "{whole} steps are too few to stop between");
    let (running, steps, found) = check(true);
    drop(running);
    assert!(found.try_recv().is_err(), "it says nothing about the file");
    let cut = steps.load(Ordering::Acquire);
    assert!(cut < whole / 2, "{cut} of {whole} steps");
}

#[tokio::test]
async fn clear_and_destroy_stop_the_check() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("srv");
    let (h, p, _entered) = checking(&dir).await;
    std::fs::write(aside(&dir), b"older texts").unwrap();
    tokio::time::timeout(WAIT, h.clear())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(Arc::strong_count(&p), 2);
    assert!(!aside(&dir).exists());
    assert_eq!(checked_at(&dir), None);
    drop(h);

    let dir = tmp.path().join("other");
    let (h, p, _entered) = checking(&dir).await;
    std::fs::write(aside(&dir), b"older texts").unwrap();
    tokio::time::timeout(WAIT, h.destroy())
        .await
        .unwrap()
        .unwrap();
    until("the worker's end", || Arc::strong_count(&p) == 1).await;
    assert!(!dir.exists());
    #[cfg(target_os = "linux")]
    assert_eq!(held(&dir), 0);
}

#[tokio::test]
async fn dropping_the_cache_stops_the_check() {
    let tmp = tempfile::tempdir().unwrap();
    let (h, p, _entered) = checking(tmp.path()).await;
    h.write(settings("the last"));
    drop(h);
    until("the worker's end", || Arc::strong_count(&p) == 1).await;
    #[cfg(target_os = "linux")]
    assert_eq!(held(tmp.path()), 0);
    let (db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
    assert_eq!(
        db.load_state().unwrap().settings[0].value,
        json!("the last")
    );
}

/// What has to leave the journal does not wait for the check.
#[tokio::test]
async fn a_scrub_stops_the_check() {
    let tmp = tempfile::tempdir().unwrap();
    let (h, _p, _entered) = checking(tmp.path()).await;
    h.write(Batch {
        drafts: Some(Vec::new()),
        scrub: true,
        ..Default::default()
    });
    h.flushed().await;
    let wal = tmp.path().join(format!("{FILE_NAME}-wal"));
    assert_eq!(std::fs::metadata(wal).unwrap().len(), 0);
}

#[tokio::test]
async fn a_good_check_deletes_the_file_moved_aside() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    checked_ago(tmp.path(), 8 * DAY);
    std::fs::write(aside(tmp.path()), b"older texts").unwrap();
    let (p, _entered) = probe(false);
    let h = worker(tmp.path(), Duration::ZERO, &p).await.handle;
    h.flushed().await;
    assert!(aside(tmp.path()).exists());
    h.write(settings("live"));
    until("the old file is gone", || !aside(tmp.path()).exists()).await;
}

/// A file that 0.6.0 put aside has its week from the first start on, also
/// through a scrub; then the check deletes it.
#[tokio::test]
async fn a_file_put_aside_by_an_older_version_has_its_week() {
    let tmp = tempfile::tempdir().unwrap();
    filled(tmp.path(), "u1");
    std::fs::write(aside(tmp.path()), b"older texts").unwrap();
    assert_eq!(checked_at(tmp.path()), None);
    let (p, _entered) = probe(false);
    let h = worker(tmp.path(), Duration::ZERO, &p).await.handle;
    h.write(settings("live"));
    no_more_checks(&p, 0).await;
    h.write(Batch {
        scrub: true,
        ..Default::default()
    });
    h.flushed().await;
    assert!(aside(tmp.path()).exists());
    drop(h);

    checked_ago(tmp.path(), 8 * DAY);
    let (p, _entered) = probe(false);
    let h = worker(tmp.path(), Duration::ZERO, &p).await.handle;
    h.write(settings("live"));
    until("the old file is gone", || !aside(tmp.path()).exists()).await;
    // The next one is not kept for that.
    std::fs::write(aside(tmp.path()), b"older texts").unwrap();
    h.write(Batch {
        scrub: true,
        ..Default::default()
    });
    h.flushed().await;
    assert!(!aside(tmp.path()).exists());
}

/// ... but not past "Clear" or another account.
#[test]
fn a_kept_file_goes_with_a_clear_and_with_another_account() {
    for clear in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        filled(tmp.path(), "u1");
        std::fs::write(aside(tmp.path()), b"older texts").unwrap();
        let (mut db, _) = CacheDb::open(tmp.path(), "u1").unwrap();
        assert!(aside(tmp.path()).exists());
        if clear {
            db.clear().unwrap();
        } else {
            drop(db);
            drop(CacheDb::open(tmp.path(), "u2").unwrap());
        }
        assert!(!aside(tmp.path()).exists(), "clear: {clear}");
    }
}
