#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use rustket_core::cache::CacheDb;
use rustket_core::e2e::memory::Saved;
use rustket_core::workspace::Change;

use super::super::tests::{
    end_batch, finish_open, live_actor, message, next_cache, signed_in, skip_to_cache, suspend_cmd,
    suspended_actor,
};
use super::super::{CacheDone, close, done, pass as cache_pass, purge};
use super::*;
use crate::account::actor::tests::{app, next_done};
use crate::{AppShared, runtime};

const WAIT: Duration = Duration::from_secs(10);

fn keeping(app: &AppShared) {
    app.keep_unsent.store(true, Ordering::SeqCst);
}

/// An open cache over a live workspace that knows its encrypted rooms.
fn kept_actor(app: &Arc<AppShared>, name: &str) -> Actor {
    keeping(app);
    let mut actor = live_actor(app, name);
    actor
        .ws
        .restore_encryption_memory("u1", Some(Saved::default()));
    actor
}

fn dir(app: &AppShared, actor: &Actor) -> PathBuf {
    app.offline.dir(&actor.sid)
}

/// The messages on the disk: id, and whether it may have arrived.
fn outbox(dir: &std::path::Path) -> Vec<(String, bool)> {
    let (db, _) = CacheDb::open(dir, "u1").unwrap();
    db.load_outbox()
        .unwrap()
        .into_iter()
        .map(|e| (e.message.id, e.maybe_sent))
        .collect()
}

fn drafts(dir: &std::path::Path) -> Vec<String> {
    let (db, _) = CacheDb::open(dir, "u1").unwrap();
    db.load_drafts()
        .unwrap()
        .into_iter()
        .map(|d| d.text)
        .collect()
}

fn flush(actor: &Actor) {
    let handle = actor.cache.cache.handle().unwrap();
    assert!(handle.flush_blocking(WAIT));
}

fn sending(actor: &mut Actor, text: &str) -> String {
    let m = actor.ws.new_local_message("r1", text, None, false);
    let id = m.id.clone();
    actor.ws.add_pending(m);
    id
}

fn wait<T>(rx: oneshot::Receiver<T>) {
    let rt = runtime::runtime().unwrap();
    // An end without a value is one too.
    let _ = rt.block_on(async { tokio::time::timeout(WAIT, rx).await.expect("held for ever") });
}

/// Who waits for a message's gate finds it on the disk, also when the write
/// takes its time and while a failed write holds the others. Red with the gate opened
/// at the end of the pass, and without the write past the hold.
#[test]
fn a_gate_opens_once_the_message_is_on_the_disk() {
    let (_rk, app, _listener) = app();
    let mut actor = kept_actor(&app, "unsent-gate");
    end_batch(&mut actor);
    actor.cache.hold.failed(Instant::now());
    // Another writer keeps the database busy.
    let dir = dir(&app, &actor);
    flush(&actor);
    let other = rusqlite::Connection::open(dir.join(rustket_core::cache::FILE_NAME)).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let id = sending(&mut actor, "accepted");
    let mut gate = gate(&mut actor).expect("nothing to wait for");
    end_batch(&mut actor);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        matches!(gate.try_recv(), Err(oneshot::error::TryRecvError::Empty)),
        "open before the write"
    );
    other.execute_batch("COMMIT").unwrap();
    wait(gate);
    assert_eq!(outbox(&dir), [(id, true)]);
}

/// Neither a gate nor a waiting draft without the host's word, nor once the
/// cache is closed.
#[test]
fn nobody_waits_where_nothing_is_kept() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "unsent-off");
    assert!(gate(&mut actor).is_none() && opened(&mut actor).is_none());
    let mut actor = live_actor(&app, "unsent-off-open");
    assert!(gate(&mut actor).is_none() && opened(&mut actor).is_none());
    keeping(&app);
    let mut actor = kept_actor(&app, "unsent-closed");
    close(&mut actor);
    assert!(gate(&mut actor).is_none() && opened(&mut actor).is_none());
}

/// What ends while the account is at rest is no longer on the disk at the
/// next start. Red with the write held as the pass's own.
#[test]
fn an_end_during_the_suspension_is_written() {
    let (_rk, app, _listener) = app();
    keeping(&app);
    let mut actor = suspended_actor(&app, "unsent-rest");
    let id = sending(&mut actor, "answered while suspended");
    end_batch(&mut actor);
    flush(&actor);
    assert_eq!(outbox(&dir(&app, &actor)), [(id.clone(), true)]);
    actor.ws.discard_pending("r1", None, &id);
    end_batch(&mut actor);
    flush(&actor);
    assert!(outbox(&dir(&app, &actor)).is_empty());
}

/// A suspension writes the draft also while a failed write holds the pass.
#[test]
fn a_suspension_writes_past_the_hold() {
    let (_rk, app, _listener) = app();
    let mut actor = kept_actor(&app, "unsent-hold");
    end_batch(&mut actor);
    actor.cache.hold.failed(Instant::now());
    actor.ws.set_draft("r1", None, "typed last");
    let mut ack = suspend_cmd(&app, &mut actor);
    end_batch(&mut actor);
    let cache = ack.try_recv().unwrap().cache.unwrap();
    assert!(cache.flush_blocking(WAIT));
    assert_eq!(drafts(&dir(&app, &actor)), ["typed last"]);
}

/// What the person deleted is off the disk also while a failed write holds the
/// others: the next process would send it by itself.
#[test]
fn a_discard_is_written_past_the_hold() {
    let (_rk, app, _listener) = app();
    let mut actor = kept_actor(&app, "unsent-discard");
    let id = sending(&mut actor, "thought better of it");
    end_batch(&mut actor);
    flush(&actor);
    assert_eq!(outbox(&dir(&app, &actor)), [(id.clone(), true)]);
    actor.cache.hold.failed(Instant::now());
    crate::account::rooms::discard(&mut actor, "r1", &id);
    end_batch(&mut actor);
    flush(&actor);
    assert!(outbox(&dir(&app, &actor)).is_empty());
}

/// A database that lost the rows gets them again with the pass that hears of
/// the failure.
#[test]
fn a_failed_write_is_mended_at_once() {
    let (_rk, app, _listener) = app();
    let mut actor = kept_actor(&app, "unsent-mend");
    let id = sending(&mut actor, "lost with the write");
    end_batch(&mut actor);
    actor.cache.cache.write(Batch {
        outbox: Some(Vec::new()),
        ..Batch::default()
    });
    actor.cache.hold.failed(Instant::now());
    pass(&mut actor, true, false);
    flush(&actor);
    assert_eq!(outbox(&dir(&app, &actor)), [(id, true)]);
}

/// Ten thousand rows on the disk: the newest [`MAX_MESSAGES`] come back, and
/// the others go from the disk too.
#[test]
fn many_rows_are_bounded_to_the_newest() {
    let (_rk, app, _listener) = app();
    keeping(&app);
    let mut actor = signed_in(&app, "unsent-many");
    let dir = dir(&app, &actor);
    {
        let (mut db, _) = CacheDb::open(&dir, "u1").unwrap();
        let entry = |i: i64| {
            let mut m = message(&format!("m-{i:05}"));
            m.ts = rocketchat::RcDate::from_millis(1_000 + i);
            OutboxEntry {
                message: m,
                queued: false,
                maybe_sent: false,
                error: None,
                send_at: None,
                scheduled: false,
                reactions: Vec::new(),
            }
        };
        db.write(Batch {
            outbox: Some((0..10_000).map(entry).collect()),
            ..Batch::default()
        })
        .unwrap();
    }
    cache_pass(&mut actor);
    finish_open(&mut actor);
    let mut back: Vec<_> = actor
        .ws
        .outbox_items()
        .map(|i| i.message.id.clone())
        .collect();
    back.sort();
    assert_eq!(back.len(), MAX_MESSAGES);
    assert_eq!(back[0], "m-09500");
    end_batch(&mut actor);
    flush(&actor);
    assert_eq!(outbox(&dir).len(), MAX_MESSAGES);
}

/// Only what says that it waits comes back waiting: a scheduled message, and
/// the rows of an earlier version (a queued one, one that may have arrived),
/// are back as failed; one this workspace has already is left as it is there.
#[test]
fn only_what_waited_comes_back_waiting() {
    let (_rk, app, _listener) = app();
    let mut actor = kept_actor(&app, "unsent-kinds");
    let known = sending(&mut actor, "sent again meanwhile");
    let row = |id: &str, queued, maybe_sent, send_at| OutboxEntry {
        message: message(id),
        queued,
        maybe_sent,
        error: None,
        send_at,
        scheduled: false,
        reactions: Vec::new(),
    };
    let waiting = |id: &str, maybe_sent| OutboxEntry {
        error: Some(WAITS.to_owned()),
        ..row(id, true, maybe_sent, None)
    };
    let rows = vec![
        row("m-queued", true, false, None),
        row("m-maybe", true, true, None),
        row("m-scheduled", false, false, Some(5)),
        row(&known, false, false, None),
        waiting("m-waited", false),
        waiting("m-on-its-way", true),
    ];
    restore(&mut actor, rows, Vec::new(), &[]);
    for i in actor.ws.outbox_items() {
        let id = i.message.id.as_str();
        let waited = ["m-waited", "m-on-its-way"].contains(&id);
        assert_eq!(i.is_unsent(), id != known && !waited, "{id}");
        assert_eq!(
            rooms::may_have_arrived(&actor.rooms, id),
            ["m-maybe", "m-on-its-way"].contains(&id),
            "{id}"
        );
        assert_eq!(i.is_waiting(), waited, "{id}");
    }
    assert_eq!(actor.ws.outbox_items().count(), 6);
    // Written again as they are.
    end_batch(&mut actor);
    flush(&actor);
    let (db, _) = CacheDb::open(&dir(&app, &actor), "u1").unwrap();
    for e in db.load_outbox().unwrap() {
        let id = e.message.id.as_str();
        let waited = ["m-waited", "m-on-its-way", &known].contains(&id);
        assert_eq!(waits(&e), waited, "{id}");
    }
}

/// A draft asked for before the saved data was read waits for it, and one
/// typed meanwhile is not replaced.
#[test]
fn a_draft_waits_for_the_saved_data() {
    let (_rk, app, _listener) = app();
    keeping(&app);
    let mut actor = signed_in(&app, "unsent-early");
    {
        let (mut db, _) = CacheDb::open(&dir(&app, &actor), "u1").unwrap();
        let draft = |rid: &str| CachedDraft {
            rid: rid.to_owned(),
            tmid: None,
            text: "stored".to_owned(),
        };
        db.write(Batch {
            drafts: Some(vec![draft("r1"), draft("r2")]),
            ..Batch::default()
        })
        .unwrap();
    }
    let mut waits = opened(&mut actor).expect("answered before the open");
    // `Room.draft` of an unknown handle: only whether it is answered counts.
    let (tx, mut asked) = oneshot::channel();
    {
        let _rt = runtime::runtime().unwrap().enter();
        rooms::handle(
            &mut actor,
            RoomCmd::Draft {
                handle: 1,
                reply: tx,
            },
        );
    }
    actor.ws.set_draft("r2", None, "typed");
    end_batch(&mut actor);
    assert!(matches!(
        asked.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    assert!(matches!(
        waits.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    finish_open(&mut actor);
    wait(waits);
    assert_eq!(actor.ws.draft("r1", None), Some("stored"));
    assert_eq!(actor.ws.draft("r2", None), Some("typed"));
    assert!(opened(&mut actor).is_none());
}

/// Asks for the numbers in a batch of its own.
fn ask_unsent(actor: &mut Actor) -> oneshot::Receiver<Result<Unsent, FfiError>> {
    let (tx, rx) = oneshot::channel();
    {
        let _rt = runtime::runtime().unwrap().enter();
        rooms::handle(actor, RoomCmd::Unsent { reply: tx });
    }
    end_batch(actor);
    rx
}

/// Asked while the saved data is still being read, the numbers come after
/// that read and hold what it brought. Red without the wait (zeros).
#[test]
fn the_numbers_wait_for_the_saved_data() {
    let (_rk, app, _listener) = app();
    keeping(&app);
    let mut actor = signed_in(&app, "unsent-count-early");
    {
        let (mut db, _) = CacheDb::open(&dir(&app, &actor), "u1").unwrap();
        db.write(Batch {
            outbox: Some(vec![OutboxEntry {
                message: message("m-1"),
                queued: false,
                maybe_sent: false,
                error: None,
                send_at: None,
                scheduled: false,
                reactions: Vec::new(),
            }]),
            drafts: Some(vec![CachedDraft {
                rid: "r1".to_owned(),
                tmid: Some("t1".to_owned()),
                text: "stored".to_owned(),
            }]),
            ..Batch::default()
        })
        .unwrap();
    }
    let mut asked = ask_unsent(&mut actor);
    assert!(matches!(
        asked.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    finish_open(&mut actor);
    let told = loop {
        if let Done::Room(d @ RoomDone::Unsent { .. }) = next_done(&mut actor) {
            break d;
        }
    };
    rooms::done(&mut actor, told);
    end_batch(&mut actor);
    assert_eq!(
        asked.try_recv().unwrap(),
        Ok(Unsent {
            messages: 1,
            drafts: 1,
            files: 0
        })
    );
}

/// Zeros are told only when they are known: not of a saved account whose
/// data cannot be read yet. Nobody signed in, or a host that keeps nothing:
/// zeros. Red without the look at what was not read.
#[test]
fn what_was_not_read_is_no_zero() {
    let (_rk, app, _listener) = app();
    let mut actor = signed_in(&app, "unsent-count-phases");
    actor.credentials = None;
    for (phase, keeps, known) in [
        (AccountPhase::SignedOut { reason: None }, true, true),
        (AccountPhase::Restoring, true, false),
        (AccountPhase::WaitingForSecrets, true, false),
        (AccountPhase::WaitingForSecrets, false, true),
    ] {
        app.keep_unsent.store(keeps, Ordering::SeqCst);
        actor.phase = phase.clone();
        let told = ask_unsent(&mut actor).try_recv().unwrap();
        let expected = if known {
            Ok(Unsent::default())
        } else {
            Err(FfiError::Storage {
                failure: StorageFailure::Other,
            })
        };
        assert_eq!(told, expected, "{phase:?}, kept: {keeps}");
    }
}

/// Saved data that could not be opened may hold something: an error, for who
/// asked during the open and for who asks after it. Red when an open that
/// failed counts as read.
#[test]
fn saved_data_that_cannot_be_opened_is_no_zero() {
    let (_rk, app, _listener) = app();
    keeping(&app);
    let mut actor = signed_in(&app, "unsent-count-failed");
    // A file where the account's directory belongs.
    let dir = dir(&app, &actor);
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    std::fs::write(&dir, b"x").unwrap();
    let mut asked = ask_unsent(&mut actor);
    let opened = skip_to_cache(&mut actor);
    assert!(matches!(opened, CacheDone::Opened { .. }));
    done(&mut actor, opened);
    end_batch(&mut actor);
    assert!(actor.cache.cache.open_failed());
    let told = loop {
        if let Done::Room(d @ RoomDone::Unsent { .. }) = next_done(&mut actor) {
            break d;
        }
    };
    rooms::done(&mut actor, told);
    end_batch(&mut actor);
    let failed = Err(FfiError::Storage {
        failure: StorageFailure::Other,
    });
    assert_eq!(asked.try_recv().unwrap(), failed);
    assert_eq!(ask_unsent(&mut actor).try_recv().unwrap(), failed);
}

/// A session that ends while the saved data is still being read: what it
/// holds is counted when it was read, once and for that user only.
#[test]
fn a_late_open_counts_what_the_session_dropped() {
    let (_rk, app, _listener) = app();
    keeping(&app);
    for (name, user, counted) in [("unsent-late", "u1", 1), ("unsent-late-other", "u9", 0)] {
        let mut actor = signed_in(&app, name);
        {
            let (mut db, _) = CacheDb::open(&dir(&app, &actor), "u1").unwrap();
            db.write(Batch {
                outbox: Some(vec![OutboxEntry {
                    message: message("m-1"),
                    queued: false,
                    maybe_sent: false,
                    error: None,
                    send_at: None,
                    scheduled: false,
                    reactions: Vec::new(),
                }]),
                ..Batch::default()
            })
            .unwrap();
        }
        cache_pass(&mut actor);
        let found = next_cache(&mut actor);
        // Read, and not yet heard of.
        assert!(matches!(found, CacheDone::Opened { .. }));
        actor.credentials = None;
        count_lost(&mut actor, user);
        actor.phase = AccountPhase::SignedOut {
            reason: Some(crate::dto::account::SignedOutReason::Rejected),
        };
        purge(&mut actor);
        assert_eq!(lost(&actor), None);
        done(&mut actor, found);
        assert_eq!(lost(&actor).map_or(0, |l| l.messages), counted, "{user}");
    }
}

/// Nothing of a room that is encrypted, or that was and whose question is
/// open, is written: neither its message nor its draft nor a file's name.
#[test]
fn nothing_of_an_encrypted_room_is_written() {
    let room =
        |v: serde_json::Value| -> rocketchat::models::Room { serde_json::from_value(v).unwrap() };
    let on = serde_json::json!({"_id": "r1", "t": "p", "name": "one", "encrypted": true});
    let off = serde_json::json!({"_id": "r1", "t": "p", "name": "one"});
    let seen = Saved {
        rooms: ["r1".to_owned()].into(),
        ..Saved::default()
    };
    let cases = [
        ("now", on, Some(Saved::default())),
        ("before", off.clone(), Some(seen)),
        ("not known", off, None),
    ];
    for (i, (what, r, memory)) in cases.into_iter().enumerate() {
        let (_rk, app, _listener) = app();
        let mut actor = kept_actor(&app, &format!("unsent-sealed-{i}"));
        actor.ws.restore_encryption_memory("u1", memory);
        actor.ws.apply_room(Change::Updated, room(r));
        sending(&mut actor, "a text");
        actor.ws.set_draft("r1", None, "a draft");
        actor.cache.unsent.cut = vec![Cut {
            rid: "r1".to_owned(),
            tmid: None,
            file: Some("name.pdf".to_owned()),
        }];
        end_batch(&mut actor);
        flush(&actor);
        // Nor told: the name was kept while the room was a plain one.
        let (tx, mut rx) = oneshot::channel();
        take_cut(&mut actor, tx);
        rooms::flush(&mut actor);
        let told = rx.try_recv().unwrap().unwrap();
        assert_eq!((told.len(), &told[0].file), (1, &None), "{what}");
        let dir = dir(&app, &actor);
        assert!(outbox(&dir).is_empty(), "{what}: a message");
        assert!(drafts(&dir).is_empty(), "{what}: a draft");
        let (mut db, _) = CacheDb::open(&dir, "u1").unwrap();
        let cuts = db.take_interrupted_uploads().unwrap();
        assert_eq!(cuts, [r#"["r1",null,null]"#], "{what}");
    }
}

/// What stands in the field is this module's own; anything else is left out.
#[test]
fn only_what_was_written_here_is_read() {
    let cut = Cut {
        rid: "r1".to_owned(),
        tmid: Some("t1".to_owned()),
        file: None,
    };
    assert!(Cut::from_json(&cut.to_json().unwrap()) == Some(cut));
    for other in ["report.pdf", "[\"\",null,null]", "{}", "[1,2,3]"] {
        assert!(Cut::from_json(other).is_none(), "{other}");
    }
    let long = format!("[\"{}\",null,null]", "r".repeat(MAX_ID_LEN + 1));
    assert!(Cut::from_json(&long).is_none());
}
