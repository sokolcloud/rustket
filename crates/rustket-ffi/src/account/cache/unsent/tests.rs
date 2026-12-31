#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use rustket_core::cache::CacheDb;
use rustket_core::e2e::memory::Saved;
use rustket_core::workspace::Change;

use super::super::tests::{
    end_batch, finish_open, go_live, live_actor, message, next_cache, resume_cmd, signed_in,
    skip_to_cache, suspend_cmd, suspended_actor,
};
use super::super::{CacheDone, close, done, pass as cache_pass, purge};
use super::*;
use crate::account::actor::tests::{app, next_done};
use crate::{AppShared, runtime};

const WAIT: Duration = Duration::from_secs(10);

fn keeping(app: &AppShared) {
    app.keep_unsent.set(KeepUnsent::ALL);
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
    assert!(gate(&mut actor).is_none() && opened(&mut actor, |k| k.drafts).is_none());
    let mut actor = live_actor(&app, "unsent-off-open");
    assert!(gate(&mut actor).is_none() && opened(&mut actor, |k| k.drafts).is_none());
    keeping(&app);
    let mut actor = kept_actor(&app, "unsent-closed");
    close(&mut actor);
    assert!(gate(&mut actor).is_none() && opened(&mut actor, |k| k.drafts).is_none());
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
    let mut waits = opened(&mut actor, |k| k.drafts).expect("answered before the open");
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
    assert!(opened(&mut actor, |k| k.drafts).is_none());
}

/// The text of a gone thread waits for the saved data too: the room's stored
/// draft is not known before. Red when the call is handled at once.
#[test]
fn a_gone_threads_text_waits_for_the_saved_data() {
    let (_rk, app, _listener) = app();
    keeping(&app);
    let mut actor = signed_in(&app, "recover-early");
    // Of an unknown handle: only whether it is answered counts.
    let (reply, mut asked) = oneshot::channel();
    {
        let _rt = runtime::runtime().unwrap().enter();
        let ask = rooms::Recover {
            handle: 1,
            tmid: "t1".to_owned(),
            draft: None,
            restored: false,
            reply,
        };
        rooms::handle(&mut actor, RoomCmd::RecoverThread(ask));
    }
    end_batch(&mut actor);
    assert!(matches!(
        asked.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    finish_open(&mut actor);
    let done = loop {
        if let Done::Room(done @ RoomDone::RecoverThread(_)) = next_done(&mut actor) {
            break done;
        }
    };
    rooms::done(&mut actor, done);
    end_batch(&mut actor);
    assert_eq!(asked.try_recv().unwrap(), Err(FfiError::UnknownRoom));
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
        app.keep_unsent.set(if keeps {
            KeepUnsent::ALL
        } else {
            KeepUnsent::default()
        });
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

/// A host the system ends for touching a file while the app is suspended.
const RESTS: KeepUnsent = KeepUnsent {
    while_suspended: false,
    ..KeepUnsent::ALL
};

/// [`kept_actor`] for [`RESTS`], suspended with what `before` made.
fn resting_actor(app: &Arc<AppShared>, name: &str, before: impl FnOnce(&mut Actor)) -> Actor {
    app.keep_unsent.set(RESTS);
    let mut actor = live_actor(app, name);
    actor
        .ws
        .restore_encryption_memory("u1", Some(Saved::default()));
    before(&mut actor);
    let mut ack = suspend_cmd(app, &mut actor);
    end_batch(&mut actor);
    let cache = ack.try_recv().unwrap().cache.unwrap();
    assert!(cache.flush_blocking(WAIT));
    actor
}

/// `Account.kept_messages` in a batch of its own: id, and whether it is on the
/// disk.
fn kept(actor: &mut Actor) -> Result<Vec<(String, bool)>, FfiError> {
    let list = kept_list(actor)?;
    Ok(list.into_iter().map(|m| (m.id, m.on_disk)).collect())
}

fn kept_list(actor: &mut Actor) -> Result<Vec<KeptMessage>, FfiError> {
    let (tx, mut rx) = oneshot::channel();
    {
        let _rt = runtime::runtime().unwrap().enter();
        rooms::handle(actor, RoomCmd::KeptMessages { reply: tx });
    }
    end_batch(actor);
    loop {
        if let Ok(told) = rx.try_recv() {
            return told;
        }
        if let Done::Room(d @ RoomDone::Kept(_)) = next_done(actor) {
            rooms::done(actor, d);
            end_batch(actor);
        }
    }
}

/// [`kept`]: id, and whether it is over.
fn kept_settled(actor: &mut Actor) -> Vec<(String, bool)> {
    let list = kept_list(actor).unwrap();
    list.into_iter().map(|m| (m.id, m.settled)).collect()
}

fn read_of(user: &str, id: &str) -> Read {
    Read {
        user: user.to_owned(),
        messages: vec![ReadMessage {
            ts: None,
            rid: "r1".to_owned(),
            tmid: None,
            id: id.to_owned(),
        }],
    }
}

/// Saved data of `u1` with the messages `ids`, not sent, in `dir`.
fn save_messages(dir: &std::path::Path, ids: &[&str]) {
    let (mut db, _) = CacheDb::open(dir, "u1").unwrap();
    let entry = |id: &&str| OutboxEntry {
        message: message(id),
        queued: true,
        maybe_sent: false,
        error: Some(WAITS.to_owned()),
        send_at: None,
        scheduled: false,
        reactions: Vec::new(),
    };
    db.write(Batch {
        outbox: Some(ids.iter().map(entry).collect()),
        ..Batch::default()
    })
    .unwrap();
}

/// What this process read from the disk is named on once it is over, however
/// late the host asks, and what it wrote itself is not; until the session
/// ends. Red without [`remember_read`], and the end without [`forget_read`].
#[test]
fn a_message_of_the_saved_data_is_named_after_it_was_sent() {
    let (_rk, app, _listener) = app();
    keeping(&app);
    let mut actor = signed_in(&app, "kept-settled");
    save_messages(&dir(&app, &actor), &["m-1", "m-2"]);
    end_batch(&mut actor);
    finish_open(&mut actor);
    go_live(&mut actor);
    end_batch(&mut actor);
    let first = state(&actor).kept_revision;
    let own = sending(&mut actor, "written now");
    end_batch(&mut actor);
    assert_eq!(state(&actor).kept_revision, first + 1);
    // Sent before anybody asked.
    for id in ["m-1", &own] {
        actor.ws.discard_pending("r1", None, id);
    }
    end_batch(&mut actor);
    assert_eq!(state(&actor).kept_revision, first + 2);
    let named = |list: &[(&str, bool)]| -> Vec<(String, bool)> {
        list.iter().map(|(id, s)| ((*id).to_owned(), *s)).collect()
    };
    let list = named(&[("m-1", true), ("m-2", false)]);
    assert_eq!(kept_settled(&mut actor), list);
    assert_eq!(kept_settled(&mut actor), list, "a second question");
    assert_eq!(state(&actor).kept_revision, first + 2);
    let over = kept_list(&mut actor).unwrap().remove(0);
    assert_eq!((over.on_disk, over.room_gone), (false, false));
    assert_eq!(over.rid, "r1");
    // Its id once more: it waits again.
    actor.ws.add_pending(message("m-1"));
    end_batch(&mut actor);
    let list = named(&[("m-1", false), ("m-2", false)]);
    assert_eq!(kept_settled(&mut actor), list);
    actor.ws.discard_pending("r1", None, "m-1");
    // Dropped with its room is not over.
    left(&mut actor);
    end_batch(&mut actor);
    let list = named(&[("m-1", true), ("m-2", false)]);
    assert_eq!(kept_settled(&mut actor), list);

    let credentials = actor.credentials.take();
    purge(&mut actor);
    actor.phase = AccountPhase::SignedOut { reason: None };
    end_batch(&mut actor);
    actor.credentials = credentials;
    assert_eq!(
        actor.shared.named().read.as_ref().map(|r| r.user.len()),
        None
    );
}

/// Saved data that could not be opened is tried again at the resume, with the
/// messages it holds; the host hears of it. Red without
/// [`super::super::try_again`].
#[test]
fn saved_data_that_could_not_be_opened_is_opened_at_the_resume() {
    let (_rk, app, _listener) = app();
    keeping(&app);
    let mut actor = signed_in(&app, "kept-try-again");
    let dir = dir(&app, &actor);
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    std::fs::write(&dir, b"x").unwrap();
    end_batch(&mut actor);
    let fails = |actor: &mut Actor| {
        let opened = skip_to_cache(actor);
        done(actor, opened);
        end_batch(actor);
        assert!(actor.cache.cache.open_failed());
        assert_eq!(kept(actor), Err(unread()));
        end_batch(actor);
    };
    fails(&mut actor);
    let before = state(&actor).kept_revision;
    // Still not to be opened.
    let _ack = suspend_cmd(&app, &mut actor);
    end_batch(&mut actor);
    resume_cmd(&app, &mut actor);
    fails(&mut actor);
    assert_eq!(state(&actor).kept_revision, before);

    go_live(&mut actor);
    (actor.ws).restore_encryption_memory("u1", Some(Saved::default()));
    let typed = sending(&mut actor, "typed without it");
    end_batch(&mut actor);
    let _ack = suspend_cmd(&app, &mut actor);
    end_batch(&mut actor);
    std::fs::remove_file(&dir).unwrap();
    save_messages(&dir, &["m-1"]);
    resume_cmd(&app, &mut actor);
    // A send waits for the disk as after a start.
    assert!(gate(&mut actor).is_some());
    finish_open(&mut actor);
    assert!(state(&actor).kept_revision > before);
    let ids: HashSet<String> = kept(&mut actor).unwrap().into_iter().map(|k| k.0).collect();
    assert_eq!(ids, ["m-1".to_owned(), typed.clone()].into());
    flush(&actor);
    let there: HashSet<String> = outbox(&dir).into_iter().map(|o| o.0).collect();
    assert_eq!(there, ["m-1".to_owned(), typed].into());
}

/// All of it is on the disk before the suspension is answered; until the
/// resume nothing is written, and its first pass writes what changed, past a
/// failed write's hold. Red without the look at [`rests`] in [`write`], and
/// without [`UnsentState::owed`].
#[test]
fn nothing_is_written_at_rest_and_all_of_it_at_the_resume() {
    let (_rk, app, _listener) = app();
    let mut made = Vec::new();
    let mut actor = resting_actor(&app, "rests-writes", |a| {
        made = vec![sending(a, "one"), sending(a, "two")];
        a.ws.set_draft("r1", None, "typed before");
    });
    let dir = dir(&app, &actor);
    let ids = |dir: &std::path::Path| -> HashSet<String> {
        outbox(dir).into_iter().map(|(id, _)| id).collect()
    };
    let before: HashSet<String> = made.iter().cloned().collect();
    assert_eq!(ids(&dir), before);
    assert_eq!(drafts(&dir), ["typed before"]);

    crate::account::rooms::discard(&mut actor, "r1", &made[0]);
    let late = sending(&mut actor, "three");
    actor.ws.set_draft("r1", None, "typed during");
    assert!(gate(&mut actor).is_none(), "a wait for a write not made");
    let stored = stored(&mut actor, &late);
    end_batch(&mut actor);
    actor.cache.hold.failed(Instant::now());
    end_batch(&mut actor);
    let rt = runtime::runtime().unwrap();
    assert!(rt.block_on(stored).is_err(), "asked at rest");
    // A second suspension writes nothing either.
    let _ack = suspend_cmd(&app, &mut actor);
    end_batch(&mut actor);
    flush(&actor);
    assert_eq!(ids(&dir), before);
    assert_eq!(drafts(&dir), ["typed before"]);

    resume_cmd(&app, &mut actor);
    flush(&actor);
    assert_eq!(ids(&dir), [made[1].clone(), late].into());
    assert_eq!(drafts(&dir), ["typed during"]);
}

/// The account's end at rest writes nothing for such a host.
#[test]
fn an_end_at_rest_writes_nothing() {
    let (_rk, app, _listener) = app();
    let mut actor = resting_actor(&app, "rests-close", |_| {});
    let handle = actor.cache.cache.handle().unwrap().clone();
    sending(&mut actor, "during");
    close(&mut actor);
    assert!(handle.flush_blocking(WAIT));
    assert!(outbox(&dir(&app, &actor)).is_empty());
}

/// At rest `kept_messages` says what the suspension left on the disk, without
/// a look at it; before and after it asks the disk.
#[test]
fn what_is_kept_is_known_at_rest() {
    let (_rk, app, _listener) = app();
    let mut before = String::new();
    let mut actor = resting_actor(&app, "rests-kept", |a| {
        before = sending(a, "before");
    });
    let dir = dir(&app, &actor);
    let during = sending(&mut actor, "during");
    // Another hand empties the file: whoever reads it now finds nothing.
    let other = rusqlite::Connection::open(dir.join(rustket_core::cache::FILE_NAME)).unwrap();
    other.execute_batch("DELETE FROM outbox").unwrap();
    let both = |a, b| Ok(vec![(before.clone(), a), (during.clone(), b)]);
    assert_eq!(kept(&mut actor), both(true, false));
    resume_cmd(&app, &mut actor);
    assert_eq!(kept(&mut actor), both(true, true));
    other.execute_batch("DELETE FROM outbox").unwrap();
    assert_eq!(kept(&mut actor), both(false, false));
}

/// Each of the three is kept alone: what an earlier process left of the others
/// is deleted at the open and nothing of them is written. Red with one
/// answer for all three.
#[test]
fn each_part_is_kept_by_itself() {
    let none = KeepUnsent::default();
    let parts = [
        KeepUnsent {
            messages: true,
            ..none
        },
        KeepUnsent {
            drafts: true,
            ..none
        },
        KeepUnsent {
            uploads: true,
            ..none
        },
        none,
    ];
    for (i, keep) in parts.into_iter().enumerate() {
        let (_rk, app, _listener) = app();
        app.keep_unsent.set(keep);
        let mut actor = signed_in(&app, &format!("part-{i}"));
        let dir = dir(&app, &actor);
        let cut = |rid: &str| Cut {
            rid: rid.to_owned(),
            tmid: None,
            file: None,
        };
        {
            let (mut db, _) = CacheDb::open(&dir, "u1").unwrap();
            db.write(Batch {
                outbox: Some(vec![OutboxEntry {
                    message: message("m-old"),
                    queued: false,
                    maybe_sent: false,
                    error: None,
                    send_at: None,
                    scheduled: false,
                    reactions: Vec::new(),
                }]),
                drafts: Some(vec![CachedDraft {
                    rid: "r1".to_owned(),
                    tmid: None,
                    text: "old draft".to_owned(),
                }]),
                interrupted_uploads: Some(vec![cut("r1").to_json().unwrap()]),
                ..Batch::default()
            })
            .unwrap();
        }
        cache_pass(&mut actor);
        finish_open(&mut actor);
        flush(&actor);
        let on = |b: bool| usize::from(b);
        assert_eq!(outbox(&dir).len(), on(keep.messages), "{keep:?}");
        assert_eq!(drafts(&dir).len(), on(keep.drafts), "{keep:?}");
        assert_eq!(actor.ws.outbox_items().count(), on(keep.messages));
        assert_eq!(actor.ws.draft("r1", None).is_some(), keep.drafts);
        assert_eq!(actor.cache.unsent.cut.len(), on(keep.uploads));

        super::super::tests::go_live(&mut actor);
        actor
            .ws
            .restore_encryption_memory("u1", Some(Saved::default()));
        sending(&mut actor, "new");
        actor.ws.set_draft("r1", None, "new draft");
        end_batch(&mut actor);
        flush(&actor);
        let written = drafts(&dir);
        assert_eq!(outbox(&dir).len(), 2 * on(keep.messages), "{keep:?}");
        assert_eq!(written.len(), on(keep.drafts), "{keep:?}");
        assert!(written.iter().all(|d| d == "new draft"));
        drop(actor);
        let (mut db, _) = CacheDb::open(&dir, "u1").unwrap();
        let cuts = db.take_interrupted_uploads().unwrap();
        assert_eq!(cuts.len(), on(keep.uploads), "{keep:?}");
    }
}

/// An open that ends at rest (the suspension gave it up) deletes nothing
/// before the resume. Red with the deletion written at once.
#[test]
fn what_is_not_kept_is_deleted_after_the_rest() {
    let (_rk, app, _listener) = app();
    app.keep_unsent.set(KeepUnsent {
        messages: true,
        ..KeepUnsent::default()
    });
    let mut actor = signed_in(&app, "rests-open");
    let dir = dir(&app, &actor);
    {
        let (mut db, _) = CacheDb::open(&dir, "u1").unwrap();
        db.write(Batch {
            drafts: Some(vec![CachedDraft {
                rid: "r1".to_owned(),
                tmid: None,
                text: "old draft".to_owned(),
            }]),
            ..Batch::default()
        })
        .unwrap();
    }
    cache_pass(&mut actor);
    drop(suspend_cmd(&app, &mut actor));
    finish_open(&mut actor);
    assert!(lifecycle::at_rest(&actor));
    flush(&actor);
    assert_eq!(drafts(&dir), ["old draft"]);
    resume_cmd(&app, &mut actor);
    flush(&actor);
    assert!(drafts(&dir).is_empty());
}

/// The server ends the session at rest: its files go with the resume, for a
/// host that asks for writes at rest at once. Red with [`purge`] for both.
#[test]
fn a_session_that_ends_at_rest_is_deleted_at_the_resume() {
    let (_rk, app, _listener) = app();
    for (name, keep, waits) in [
        ("rests-ended", RESTS, true),
        ("rests-ended-all", KeepUnsent::ALL, false),
    ] {
        app.net.set_suspended_for_tests(false);
        let mut actor = resting_actor(&app, name, |a| {
            app.keep_unsent.set(keep);
            a.cache.unsent.on = keep;
            sending(a, "goes with the session");
        });
        let dir = dir(&app, &actor);
        {
            let _rt = runtime::runtime().unwrap().enter();
            signout::logged_out(&mut actor, "");
        }
        end_batch(&mut actor);
        let free = || {
            let rt = runtime::runtime().unwrap();
            rt.block_on(async { tokio::time::timeout(WAIT, app.offline.wait_free(&dir)).await })
                .unwrap();
        };
        free();
        assert_eq!(dir.exists(), waits, "{name}");
        assert_eq!(lost(&actor).unwrap().messages, 1);
        resume_cmd(&app, &mut actor);
        free();
        assert!(!dir.exists(), "{name}");
    }
}

/// The late answer to a reset of the keys, or to the account's deletion, ends
/// the session at rest: the files go with the resume. Red with [`purge`] for
/// `token_dead`.
#[test]
fn a_late_end_of_the_persons_own_is_deleted_at_the_resume() {
    let (_rk, app, _listener) = app();
    for reset in [true, false] {
        app.net.set_suspended_for_tests(false);
        let name = format!("rests-own-end-{reset}");
        let mut actor = resting_actor(&app, &name, |a| {
            sending(a, "goes with the session");
        });
        let dir = dir(&app, &actor);
        {
            let _rt = runtime::runtime().unwrap().enter();
            let signouts = actor.shared.signouts.load(Ordering::SeqCst);
            if reset {
                signout::keys_reset(&mut actor, "u1", signouts, oneshot::channel().0);
            } else {
                signout::account_deleted(&mut actor, "u1", oneshot::channel().0);
            }
        }
        end_batch(&mut actor);
        let free = || {
            let rt = runtime::runtime().unwrap();
            rt.block_on(async { tokio::time::timeout(WAIT, app.offline.wait_free(&dir)).await })
                .unwrap();
        };
        free();
        assert!(dir.exists(), "{name}");
        resume_cmd(&app, &mut actor);
        free();
        assert!(!dir.exists(), "{name}");
    }
}

/// What changes at rest while a failed write holds the others is written by the
/// resume's first pass. Red without the look at [`rests`] in [`pass`].
#[test]
fn a_discard_at_rest_under_a_hold_is_written_at_the_resume() {
    let (_rk, app, _listener) = app();
    let mut made = Vec::new();
    let mut actor = resting_actor(&app, "rests-hold", |a| {
        made = vec![sending(a, "one"), sending(a, "two")];
        end_batch(a);
        a.cache.hold.failed(Instant::now());
    });
    let dir = dir(&app, &actor);
    assert_eq!(outbox(&dir).len(), 2);
    crate::account::rooms::discard(&mut actor, "r1", &made[0]);
    end_batch(&mut actor);
    resume_cmd(&app, &mut actor);
    flush(&actor);
    let left: Vec<String> = outbox(&dir).into_iter().map(|(id, _)| id).collect();
    assert_eq!(left, [made[1].clone()]);
}

/// Asked in the batch in which the session ends: an answer all the same. Red
/// without `listing` in [`UnsentState::purged`].
#[test]
fn a_question_in_the_batch_of_the_end_is_answered() {
    let (_rk, app, _listener) = app();
    let mut actor = kept_actor(&app, "kept-at-the-end");
    sending(&mut actor, "goes with the session");
    end_batch(&mut actor);
    let (tx, mut rx) = oneshot::channel();
    {
        let _rt = runtime::runtime().unwrap().enter();
        rooms::handle(&mut actor, RoomCmd::KeptMessages { reply: tx });
        signout::logged_out(&mut actor, "");
    }
    end_batch(&mut actor);
    loop {
        match rx.try_recv() {
            Ok(told) => {
                assert_eq!(told.map(|l| l.len()), Ok(0));
                return;
            }
            Err(e) => assert_eq!(e, oneshot::error::TryRecvError::Empty),
        }
        if let Done::Room(d @ RoomDone::Kept(_)) = next_done(&mut actor) {
            rooms::done(&mut actor, d);
            end_batch(&mut actor);
        }
    }
}

/// The open ended only after the suspension was answered: what it found is
/// known to stand on the disk. Red without `at_rest` in [`restore_messages`].
#[test]
fn what_a_late_open_found_is_known_at_rest() {
    let (_rk, app, _listener) = app();
    app.keep_unsent.set(RESTS);
    let mut actor = signed_in(&app, "rests-late-open");
    let dir = dir(&app, &actor);
    {
        let (mut db, _) = CacheDb::open(&dir, "u1").unwrap();
        db.write(Batch {
            outbox: Some(vec![OutboxEntry {
                message: message("m-old"),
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
    drop(suspend_cmd(&app, &mut actor));
    finish_open(&mut actor);
    assert!(lifecycle::at_rest(&actor));
    assert_eq!(kept(&mut actor), Ok(vec![("m-old".to_owned(), true)]));
}

/// Suspended before the saved data was opened: that something may not be on
/// the disk is said.
#[test]
fn what_no_open_can_hold_is_unwritten() {
    let (_rk, app, _listener) = app();
    app.keep_unsent.set(RESTS);
    let mut actor = signed_in(&app, "rests-early");
    assert!(!is_unwritten(&actor));
    sending(&mut actor, "typed at once");
    assert!(is_unwritten(&actor));
    app.keep_unsent.set(KeepUnsent::default());
    assert!(!is_unwritten(&actor));
}

/// A send with an id of the host's waits for the saved data, which may hold
/// that message, and what is sent after it waits behind it; one without
/// does not wait. Red without [`rooms`]' line of early sends.
#[test]
fn a_send_with_an_id_waits_for_the_saved_data() {
    let (_rk, app, _listener) = app();
    keeping(&app);
    let mut actor = signed_in(&app, "early-send");
    // Of an unknown handle: only whether it is answered counts.
    let ask = |actor: &mut Actor, id: Option<String>| {
        let (tx, rx) = oneshot::channel();
        let _rt = runtime::runtime().unwrap().enter();
        rooms::handle(
            actor,
            RoomCmd::Send {
                handle: 1,
                text: "a text".to_owned(),
                quoting: Vec::new(),
                forwarding: Vec::new(),
                also_to_room: false,
                id,
                only_encrypted: false,
                reply: tx,
            },
        );
        rx
    };
    let mut plain = ask(&mut actor, None);
    let mut first = ask(&mut actor, Some(new_message_id()));
    let mut second = ask(&mut actor, None);
    end_batch(&mut actor);
    assert_eq!(plain.try_recv().unwrap(), Err(FfiError::UnknownRoom));
    let empty = |rx: &mut oneshot::Receiver<Result<String, FfiError>>| {
        matches!(rx.try_recv(), Err(oneshot::error::TryRecvError::Empty))
    };
    assert!(empty(&mut first) && empty(&mut second));
    finish_open(&mut actor);
    for rx in [&mut first, &mut second] {
        assert_eq!(rx.try_recv().unwrap(), Err(FfiError::UnknownRoom));
    }
}

fn left(actor: &mut Actor) {
    let sub = actor.ws.subscription("r1").unwrap().clone();
    actor.ws.apply_subscription(Change::Removed, sub);
}

fn state(actor: &Actor) -> crate::AccountSnapshot {
    actor.shared.state.get().unwrap()
}

struct Ignore;

impl crate::account::AccountObserver for Ignore {
    fn on_state(&self, _: crate::AccountSnapshot) -> Result<(), FfiError> {
        Ok(())
    }
    fn on_room_list(&self, _: crate::RoomListSnapshot) -> Result<(), FfiError> {
        Ok(())
    }
    fn on_notice(&self, _: AccountNotice) -> Result<(), FfiError> {
        Ok(())
    }
}

fn listed(shared: &crate::account::AccountShared) -> bool {
    let list = shared.room_list.get().unwrap();
    let mut rooms = list.sections.iter().flat_map(|s| &s.rooms);
    rooms.any(|r| r.rid == "r1")
}

/// A question that is answered in the very batch in which the room goes gets
/// its answer after the room list without the room. Red with an answer given
/// at once, and with the answers before the list.
#[test]
fn a_gone_room_is_off_the_list_before_it_is_told() {
    let (_rk, app, _listener) = app();
    let mut actor = kept_actor(&app, "gone-order");
    actor.credentials = Some(rocketchat::Credentials::new("u1", "token-1"));
    actor.shared.observer.set(Some(Arc::new(Ignore)));
    let id = sending(&mut actor, "one");
    end_batch(&mut actor);
    assert!(listed(&actor.shared));

    let (reply, mut told) = oneshot::channel();
    left(&mut actor);
    let ask = KeptAsk {
        reply,
        until: Instant::now().into(),
        ids: Some([id.clone()].into()),
    };
    // Runs with the held answers, before this one.
    let (shared, (tx, mut seen)) = (actor.shared.clone(), oneshot::channel());
    rooms::later(&mut actor, move || {
        let _ = tx.send(listed(&shared));
    });
    rooms::done(&mut actor, RoomDone::Kept(ask));
    assert!(told.try_recv().is_err(), "told before the list");
    end_batch(&mut actor);
    assert_eq!(seen.try_recv(), Ok(false));
    let told = told.try_recv().unwrap().unwrap();
    assert_eq!(told.len(), 1);
    let m = &told[0];
    assert_eq!((&m.id, m.on_disk, m.room_gone), (&id, false, true));
    assert_eq!(m.room_name.as_deref(), Some("one"));
}

/// What changes nothing that is told publishes nothing: a message that waits, a
/// batch without a change, a message off the disk.
#[test]
fn the_count_stands_still_without_a_change() {
    let (_rk, app, _listener) = app();
    let mut actor = kept_actor(&app, "gone-still");
    end_batch(&mut actor);
    let before = state(&actor);
    let id = sending(&mut actor, "one");
    end_batch(&mut actor);
    let now = state(&actor);
    assert_eq!(now.kept_revision, before.kept_revision + 1);
    assert_eq!(now.revision, before.revision + 1);

    end_batch(&mut actor);
    (actor.ws).mark_pending_waiting("r1", None, &id, WaitFor::Connection);
    end_batch(&mut actor);
    (actor.ws).mark_pending_waiting("r1", None, &id, WaitFor::NextTry);
    end_batch(&mut actor);
    flush(&actor);
    let file = dir(&app, &actor).join(rustket_core::cache::FILE_NAME);
    let other = rusqlite::Connection::open(file).unwrap();
    other.execute_batch("DELETE FROM outbox").unwrap();
    assert_eq!(kept(&mut actor), Ok(vec![(id, false)]));
    assert_eq!(state(&actor), now);

    left(&mut actor);
    end_batch(&mut actor);
    assert_eq!(state(&actor).kept_revision, now.kept_revision + 1);
    let last = state(&actor);
    end_batch(&mut actor);
    assert_eq!(state(&actor), last);
}

/// A failure and what follows it are told, whether a row shows it or not. One
/// that waits for the person alone is a failure too.
#[test]
fn a_message_that_failed_is_told_as_one() {
    let (_rk, app, _listener) = app();
    let mut actor = kept_actor(&app, "kept-failed");
    let id = sending(&mut actor, "one");
    end_batch(&mut actor);
    let mut count = state(&actor).kept_revision;
    let mut told = |actor: &mut Actor, failed: bool, what: &str| {
        end_batch(actor);
        let named = kept_list(actor).unwrap();
        assert_eq!(named.len(), 1, "{what}");
        assert_eq!(named[0].failed, failed, "{what}");
        let now = state(actor).kept_revision;
        assert_eq!(now, count + 1, "{what}");
        end_batch(actor);
        assert_eq!(state(actor).kept_revision, now, "{what}: once");
        count = now;
    };
    actor.ws.mark_pending_failed("r1", None, &id, "refused");
    told(&mut actor, true, "refused");
    (actor.ws).mark_pending_waiting("r1", None, &id, WaitFor::Connection);
    told(&mut actor, false, "it goes out by itself");
    // The queue finds another reason in the next turn: the room is not encrypted.
    (actor.ws).mark_pending_waiting("r1", None, &id, WaitFor::Consent);
    let standing = Standing::of(actor.ws.outbox_item(&id).unwrap());
    assert!(
        standing == Standing::Failed,
        "not without the person's word"
    );
    actor.ws.mark_pending_failed("r1", None, &id, "refused");
    told(&mut actor, true, "refused again");
    left(&mut actor);
    told(&mut actor, false, "its room went");
}

/// `Storage` names nothing: once the question can be answered the host hears
/// of it, also when there is nothing to name.
#[test]
fn a_question_that_could_not_be_answered_is_worth_another() {
    let (_rk, app, _listener) = app();
    keeping(&app);
    let mut actor = signed_in(&app, "gone-storage");
    actor.phase = AccountPhase::Restoring;
    let credentials = actor.credentials.take();
    assert_eq!(kept(&mut actor), Err(unread()));
    end_batch(&mut actor);
    assert_eq!(state(&actor).kept_revision, 0);
    actor.credentials = credentials;
    actor.phase = AccountPhase::SignedIn;
    end_batch(&mut actor);
    assert_eq!(state(&actor).kept_revision, 0, "not read yet");
    finish_open(&mut actor);
    assert_eq!(state(&actor).kept_revision, 1);
    assert_eq!(kept(&mut actor), Ok(Vec::new()));
    assert_eq!(state(&actor).kept_revision, 1);
}

/// A stopped account that starts again goes on with its session: what went
/// with its room is named on and the count does not go down. Red without
/// [`session_goes_on`] at either of its places.
#[test]
fn a_restart_of_the_account_names_on() {
    use crate::account::Cmd;
    use crate::account::actor::tests::wait_until;
    use rustket_core::config::ServerEntry;
    use rustket_core::secrets::{SecretStore as _, secret_key};

    let (_rk, app, listener) = app();
    let rt = runtime::runtime().unwrap();
    rt.block_on(app.secrets.status()).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let sid = (app.config)
        .edit(|c| {
            let sid = c.add_server(ServerEntry::new(url, "Chat"));
            c.server_mut(&sid).unwrap().user_id = Some("u1".into());
            sid
        })
        .unwrap();
    let store = app.secrets.store().unwrap();
    store.set(&secret_key(&sid, "u1"), "token-1").unwrap();
    let mode = crate::account::restore::StartMode::Restore;
    let account = app.spawn_account(sid, mode).unwrap();
    let signed_in = || account.state().phase == AccountPhase::SignedIn;
    for (user, there) in [("u1", 1), ("u2", 0)] {
        wait_until("signed in", signed_in);
        account.send(Cmd::Panic).unwrap();
        wait_until("stopped", || account.shared.is_stopped());
        *account.shared.named() = Named {
            revision: 7,
            ids: [("m1".to_owned(), Standing::Gone)].into(),
            again: false,
            user: Some(user.to_owned()),
            gone: vec![GoneUnsent {
                id: "m1".to_owned(),
                ts: None,
                rid: "r1".into(),
                tmid: None,
                room_name: None,
            }],
            read: Some(read_of(user, "m2")),
        };
        account.reconnect();
        assert_eq!(account.state().kept_revision, 8 - there);
        wait_until("signed in again", signed_in);
        let a = account.clone();
        let told = rt.block_on(async move { a.kept_messages().await }).unwrap();
        let told: Vec<_> = told.iter().map(|m| (&*m.id, m.settled)).collect();
        let ours = [("m1", false), ("m2", true)];
        assert_eq!(told, if there == 1 { &ours[..] } else { &[] });
        assert_eq!(account.state().kept_revision, 8 - there);
    }
}

/// The change and the answer come in one batch: the answer is older than the
/// state published before it, and the number read before the question says so.
#[test]
fn the_number_read_before_the_question_tells_of_an_older_answer() {
    let (_rk, app, _listener) = app();
    let mut actor = kept_actor(&app, "gone-older");
    let id = sending(&mut actor, "one");
    end_batch(&mut actor);
    let before = state(&actor).kept_revision;
    let (reply, mut told) = oneshot::channel();
    let ask = KeptAsk {
        reply,
        until: Instant::now().into(),
        ids: Some([id.clone()].into()),
    };
    rooms::done(&mut actor, RoomDone::Kept(ask));
    actor.ws.discard_pending("r1", None, &id);
    end_batch(&mut actor);
    let named = told.try_recv().unwrap().unwrap();
    assert!(named.iter().any(|m| m.id == id));
    assert_eq!(state(&actor).kept_revision, before + 1);
    assert_eq!(kept(&mut actor), Ok(Vec::new()));
}

/// The first load says it of a message read from the disk before it, also of a
/// room that the saved data does not name. Red without [`rooms_known`] there.
#[test]
fn a_first_load_without_the_room_of_a_saved_message_tells_of_it() {
    use crate::account::session::{self, SessionDone};

    let (_rk, app, _listener) = app();
    keeping(&app);
    let mut actor = signed_in(&app, "gone-load");
    let row = OutboxEntry {
        message: message("m-old"),
        queued: false,
        maybe_sent: false,
        error: None,
        send_at: None,
        scheduled: false,
        reactions: Vec::new(),
    };
    {
        let (mut db, _) = CacheDb::open(&dir(&app, &actor), "u1").unwrap();
        db.write(Batch {
            outbox: Some(vec![row]),
            ..Batch::default()
        })
        .unwrap();
    }
    cache_pass(&mut actor);
    finish_open(&mut actor);
    assert_eq!(actor.ws.outbox_items().count(), 1);
    {
        let _rt = runtime::runtime().unwrap().enter();
        let started = rooms::sync_started(&mut actor);
        let generation = actor.session.generation;
        session::done(
            &mut actor,
            SessionDone::InitialLoaded {
                generation,
                link: 0,
                started,
                result: Box::new(Ok(rustket_core::sync::InitialData::default())),
            },
        );
    }
    let gone: Vec<_> = actor.ws.gone_unsent().iter().map(|g| &g.id).collect();
    assert_eq!(gone, ["m-old"]);
}

/// The account starts again and its token is gone: nobody is signed in, and
/// nothing is named after that session. Red without [`session_ended`].
#[test]
fn a_restart_without_a_token_names_nothing() {
    use crate::account::actor::tests::wait_until;
    use rustket_core::config::ServerEntry;

    let (_rk, app, listener) = app();
    let rt = runtime::runtime().unwrap();
    rt.block_on(app.secrets.status()).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let sid = (app.config)
        .edit(|c| {
            let sid = c.add_server(ServerEntry::new(url, "Chat"));
            c.server_mut(&sid).unwrap().user_id = Some("u1".into());
            sid
        })
        .unwrap();
    let mode = crate::account::restore::StartMode::Restore;
    let account = app.spawn_account(sid, mode).unwrap();
    let signed_out = || account.state().phase == AccountPhase::SignedOut { reason: None };
    wait_until("signed out", signed_out);
    account.send(crate::account::Cmd::Panic).unwrap();
    wait_until("stopped", || account.shared.is_stopped());
    *account.shared.named() = Named {
        revision: 7,
        ids: [("m1".to_owned(), Standing::Gone)].into(),
        again: false,
        user: Some("u1".to_owned()),
        gone: vec![GoneUnsent {
            id: "m1".to_owned(),
            ts: None,
            rid: "r1".into(),
            tmid: None,
            room_name: None,
        }],
        read: Some(read_of("u1", "m2")),
    };
    account.reconnect();
    wait_until("signed out again", signed_out);
    let a = account.clone();
    let told = rt.block_on(async move { a.kept_messages().await });
    assert_eq!(told, Ok(Vec::new()));
    assert_eq!(account.state().kept_revision, 8);
}
