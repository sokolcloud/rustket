#![allow(clippy::unwrap_used, clippy::expect_used)]

use rocketchat::models::{
    Message, MessageAttachment, Room, RoomType, Setting, Subscription, UpdatedSince, User,
};
use rusqlite::Connection;
use serde_json::json;

use super::*;
use crate::e2e::shown;
use crate::test_util::{fixture, me, msg, room, sub, ts};
use crate::workspace::Workspace;

fn open(dir: &Path, user: &str) -> CacheDb {
    CacheDb::open(dir, user).unwrap().0
}

fn fixture_state() -> CachedState {
    let me: User = serde_json::from_value(fixture("me.json")).unwrap();
    let subs: UpdatedSince<Subscription> =
        serde_json::from_value(fixture("subscriptions_get.json")).unwrap();
    let rooms: UpdatedSince<Room> = serde_json::from_value(fixture("rooms_get.json")).unwrap();
    CachedState {
        me: Some(me),
        settings: vec![Setting {
            id: "Site_Name".into(),
            value: json!("Rustket test"),
            ..Default::default()
        }],
        subscriptions: subs.update,
        rooms: rooms.update,
        ..Default::default()
    }
}

fn timeline(rid: &str, msgs: Vec<Message>) -> CachedTimeline {
    CachedTimeline {
        key: TimelineKey::room(rid),
        parent: None,
        messages: msgs,
    }
}

fn messages(rid: &str, n: usize) -> Vec<Message> {
    (0..n)
        .map(|i| {
            msg(
                &format!("{rid}-m{i:03}"),
                rid,
                1_000_000 + i as i64 * 1000,
                "u1",
            )
        })
        .collect()
}

/// An E2E message as the app shows it after decrypting it in place.
fn decrypted(id: &str, rid: &str, secret: &str) -> Message {
    let mut m = msg(id, rid, 2_000_000, "u1");
    m.t = Some("e2e".into());
    m.content = Some(json!({"algorithm": "rc.v2.aes-sha2", "ciphertext": "Q0lQSEVSVEVYVA=="}));
    m.msg = secret.into();
    m.attachments = Some(vec![MessageAttachment {
        title: Some(format!("{secret}.png")),
        ..Default::default()
    }]);
    shown::set_marker(&mut m, shown::DECRYPTED);
    m
}

#[test]
fn schema_and_file_modes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("srv");
    let db = open(&dir, "u1");
    assert_eq!(db.path(), dir.join(FILE_NAME));
    let conn = Connection::open(db.path()).unwrap();
    let v: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let d = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        let f = std::fs::metadata(db.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(d, 0o700);
        assert_eq!(f, 0o600);
    }
    // Reopening an up-to-date database keeps its data.
    let mut db = db;
    db.write(Batch {
        settings: Some(fixture_state().settings),
        ..Default::default()
    })
    .unwrap();
    drop(db);
    let (db, report) = CacheDb::open(&dir, "u1").unwrap();
    assert_eq!(report, OpenReport::default());
    assert_eq!(db.load_state().unwrap().settings.len(), 1);
}

#[test]
fn newer_schema_is_moved_aside() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("srv");
    drop(open(&dir, "u1"));
    let conn = Connection::open(dir.join(FILE_NAME)).unwrap();
    conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    drop(conn);
    let (mut db, report) = CacheDb::open(&dir, "u1").unwrap();
    assert_eq!(report.moved_aside, Some(dir.join("cache.sqlite.broken")));
    assert!(db.load_state().unwrap().is_empty());
    // "Clear" also deletes the database moved aside.
    db.clear().unwrap();
    assert!(!dir.join("cache.sqlite.broken").exists());
}

#[test]
fn corrupt_database_is_moved_aside() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("srv");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(FILE_NAME), vec![0x5au8; 8192]).unwrap();
    let (mut db, report) = CacheDb::open(&dir, "u1").unwrap();
    assert!(report.moved_aside.is_some());
    db.write(Batch {
        timelines: vec![timeline("R1", messages("R1", 3))],
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        db.load_timeline(&TimelineKey::room("R1"))
            .unwrap()
            .unwrap()
            .messages
            .len(),
        3
    );
}

#[test]
fn state_round_trip_with_server_fixtures() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let state = fixture_state();
    db.write(Batch {
        full: Some(Box::new(state.clone())),
        ..Default::default()
    })
    .unwrap();
    let loaded = db.load_state().unwrap();
    assert!(loaded.saved_at.is_some());
    let expect_subs: Vec<Subscription> = state
        .subscriptions
        .iter()
        .map(sanitize::subscription)
        .collect();
    let mut got_subs = loaded.subscriptions.clone();
    got_subs.sort_by(|a, b| a.rid.cmp(&b.rid));
    let mut expect_subs = expect_subs;
    expect_subs.sort_by(|a, b| a.rid.cmp(&b.rid));
    assert_eq!(got_subs, expect_subs);
    let mut got_rooms = loaded.rooms.clone();
    got_rooms.sort_by(|a, b| a.id.cmp(&b.id));
    let mut expect_rooms: Vec<Room> = state.rooms.iter().map(sanitize::room).collect();
    expect_rooms.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(got_rooms, expect_rooms);
    assert_eq!(loaded.me, state.me.as_ref().map(sanitize::user));
    assert_eq!(loaded.settings, state.settings);

    // Partial updates: one room changes, one is gone.
    let mut changed = state.subscriptions[0].clone();
    changed.unread = 42;
    let gone = state.subscriptions[1].rid.clone();
    db.write(Batch {
        rooms: vec![
            (changed.rid.clone(), Some(changed.clone()), None),
            (gone.clone(), None, None),
        ],
        ..Default::default()
    })
    .unwrap();
    let loaded = db.load_state().unwrap();
    assert!(loaded.subscriptions.iter().any(|s| s.unread == 42));
    assert!(!loaded.subscriptions.iter().any(|s| s.rid == gone));
    assert!(!loaded.rooms.iter().any(|r| r.id == gone));
}

#[test]
fn timelines_keep_the_newest_messages_and_evict_lru() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    db.write(Batch {
        timelines: vec![timeline("R1", messages("R1", 150))],
        ..Default::default()
    })
    .unwrap();
    let t = db.load_timeline(&TimelineKey::room("R1")).unwrap().unwrap();
    assert_eq!(t.messages.len(), MESSAGES_PER_TIMELINE);
    assert_eq!(t.messages[0].id, "R1-m050");
    assert_eq!(t.messages.last().unwrap().id, "R1-m149");
    // A message of another room is never stored under this one.
    db.write(Batch {
        timelines: vec![timeline("R1", vec![msg("x", "R2", 5, "u1")])],
        ..Default::default()
    })
    .unwrap();
    assert!(
        db.load_timeline(&TimelineKey::room("R1"))
            .unwrap()
            .is_none()
    );

    // At most 3 timelines: the least recently used goes.
    db.set_limits(u64::MAX, 3);
    for rid in ["A", "B", "C"] {
        db.write(Batch {
            timelines: vec![timeline(rid, messages(rid, 2))],
            ..Default::default()
        })
        .unwrap();
    }
    // Reading A makes B the least recently used.
    assert!(db.load_timeline(&TimelineKey::room("A")).unwrap().is_some());
    db.write(Batch {
        timelines: vec![timeline("D", messages("D", 2))],
        ..Default::default()
    })
    .unwrap();
    let keys: Vec<String> = db
        .timeline_keys()
        .unwrap()
        .into_iter()
        .map(|k| k.rid)
        .collect();
    assert_eq!(keys, vec!["D", "A", "C"]);

    // Byte budget: only what fits stays.
    let per = db.message_bytes().unwrap() / 3;
    db.set_limits(per * 2 + per / 2, 100);
    db.write(Batch {
        timelines: vec![timeline("E", messages("E", 2))],
        ..Default::default()
    })
    .unwrap();
    assert_eq!(db.timeline_keys().unwrap().len(), 2);
    assert!(db.message_bytes().unwrap() <= per * 2 + per / 2);
}

#[test]
fn thread_timelines_and_room_removal() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let parent = msg("P", "R1", 10, "u1");
    let mut reply = msg("r1", "R1", 20, "u2");
    reply.tmid = Some("P".into());
    db.write(Batch {
        timelines: vec![
            CachedTimeline {
                key: TimelineKey::thread("R1", "P"),
                parent: Some(parent.clone()),
                messages: vec![reply.clone()],
            },
            timeline("R1", vec![parent.clone()]),
        ],
        ..Default::default()
    })
    .unwrap();
    let t = db
        .load_timeline(&TimelineKey::thread("R1", "P"))
        .unwrap()
        .unwrap();
    assert_eq!(t.parent, Some(parent));
    assert_eq!(t.messages, vec![reply]);
    // The room is gone: its room and thread messages go with it.
    db.write(Batch {
        rooms: vec![("R1".into(), None, None)],
        ..Default::default()
    })
    .unwrap();
    assert!(db.timeline_keys().unwrap().is_empty());
    // A full snapshot drops messages of rooms it does not list.
    db.write(Batch {
        timelines: vec![timeline("R9", messages("R9", 1))],
        ..Default::default()
    })
    .unwrap();
    db.write(Batch {
        full: Some(Box::new(CachedState {
            subscriptions: vec![sub("R1", "one", RoomType::Channel)],
            ..Default::default()
        })),
        ..Default::default()
    })
    .unwrap();
    assert!(db.timeline_keys().unwrap().is_empty());
}

#[test]
fn another_account_starts_empty() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    db.write(Batch {
        full: Some(Box::new(fixture_state())),
        timelines: vec![timeline("R1", messages("R1", 2))],
        outbox: Some(vec![OutboxEntry {
            message: msg("o1", "R1", 5, "u1"),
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
    let (db, report) = CacheDb::open(tmp.path(), "u2").unwrap();
    assert!(report.user_changed);
    assert!(db.load_state().unwrap().is_empty());
    assert!(db.load_outbox().unwrap().is_empty());
    assert!(db.timeline_keys().unwrap().is_empty());
}

#[test]
fn outbox_survives_a_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let mut reply = msg("o2", "R1", 7, "u1");
    reply.tmid = Some("P".into());
    let entries = vec![
        OutboxEntry {
            message: msg("o1", "R1", 5, "u1"),
            queued: true,
            maybe_sent: false,
            error: None,
            send_at: None,
            scheduled: false,
            reactions: Vec::new(),
        },
        OutboxEntry {
            message: reply,
            queued: false,
            maybe_sent: false,
            error: Some("boom".into()),
            send_at: None,
            scheduled: false,
            reactions: Vec::new(),
        },
        OutboxEntry {
            message: msg("o3", "R1", 9, "u1"),
            queued: true,
            maybe_sent: true,
            error: None,
            send_at: None,
            scheduled: false,
            // A poll queued offline keeps its option reactions.
            reactions: vec![":one:".into(), ":two:".into()],
        },
    ];
    db.write(Batch {
        outbox: Some(entries.clone()),
        interrupted_uploads: Some(vec!["photo.jpg".into()]),
        ..Default::default()
    })
    .unwrap();
    drop(db);
    let mut db = open(tmp.path(), "u1");
    assert_eq!(db.load_outbox().unwrap(), entries);
    assert_eq!(db.take_interrupted_uploads().unwrap(), vec!["photo.jpg"]);
    assert!(db.take_interrupted_uploads().unwrap().is_empty());
    // "Clear cache" keeps unsent messages.
    db.write(Batch {
        full: Some(Box::new(fixture_state())),
        ..Default::default()
    })
    .unwrap();
    db.clear().unwrap();
    assert!(db.load_state().unwrap().is_empty());
    assert_eq!(db.load_outbox().unwrap().len(), 3);
    assert_eq!(db.load_outbox().unwrap()[2].reactions, [":one:", ":two:"]);
    // Rewritten without them: none are left behind.
    let mut plain = entries.clone();
    plain[2].reactions.clear();
    db.write(Batch {
        outbox: Some(plain),
        ..Default::default()
    })
    .unwrap();
    assert!(db.load_outbox().unwrap()[2].reactions.is_empty());
}

#[test]
fn e2e_plaintext_never_reaches_the_file() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let secret = "TOPSECRETPLAINTEXT";
    let kept = decrypted("e1", "R1", secret);
    let mut no_envelope = decrypted("e2", "R1", secret);
    no_envelope.content = None;
    let mut pinned = msg("e3", "R1", 2_000_100, "u1");
    pinned.t = Some("message_pinned_e2e".into());
    pinned.attachments = Some(vec![MessageAttachment {
        text: Some(secret.into()),
        ..Default::default()
    }]);
    shown::set_marker(&mut pinned, shown::DECRYPTED);
    let mut r: Room = room("R1", "secret-room", RoomType::Private);
    r.encrypted = Some(true);
    r.last_message = Some(Box::new(decrypted("e4", "R1", secret)));
    let mut s = sub("R1", "secret-room", RoomType::Private);
    s.e2e_key = Some("ENCRYPTEDROOMKEY".into());
    let mut user = me("u1", "alice");
    user.e2e = Some(json!({"private_key": "PRIVATEKEYMATERIAL"}));
    // A real pending message: plaintext, no `t`, no `content` (it is
    // encrypted at send time).
    let mut plain_pending = msg("o1", "R1", 5, "u1");
    plain_pending.msg = secret.into();
    let mut shaped_pending = msg("o2", "R2", 6, "u1");
    shaped_pending.msg = secret.into();
    shaped_pending.t = Some("e2e".into());
    db.write(Batch {
        full: Some(Box::new(CachedState {
            me: Some(user),
            subscriptions: vec![s],
            rooms: vec![r],
            ..Default::default()
        })),
        timelines: vec![CachedTimeline {
            key: TimelineKey::room("R1"),
            parent: None,
            messages: vec![kept, no_envelope, pinned],
        }],
        outbox: Some(vec![
            OutboxEntry {
                message: plain_pending,
                queued: true,
                maybe_sent: false,
                error: None,
                send_at: None,
                scheduled: false,
                reactions: Vec::new(),
            },
            OutboxEntry {
                message: shaped_pending,
                queued: true,
                maybe_sent: false,
                error: None,
                send_at: None,
                scheduled: false,
                reactions: Vec::new(),
            },
        ]),
        ..Default::default()
    })
    .unwrap();
    // Nothing of it in any file, the WAL included, before a checkpoint
    // folds it into the database.
    let scan = |stage: &str| {
        for entry in std::fs::read_dir(tmp.path()).unwrap() {
            let path = entry.unwrap().path();
            let bytes = std::fs::read(&path).unwrap();
            for needle in [secret, "ENCRYPTEDROOMKEY", "PRIVATEKEYMATERIAL"] {
                assert!(
                    !bytes.windows(needle.len()).any(|w| w == needle.as_bytes()),
                    "{needle} found in {} ({stage})",
                    path.display()
                );
            }
        }
    };
    assert!(tmp.path().join("cache.sqlite-wal").exists());
    scan("before checkpoint");
    let t = db.load_timeline(&TimelineKey::room("R1")).unwrap().unwrap();
    assert_eq!(
        t.messages.len(),
        1,
        "only the message with an envelope stays"
    );
    let m = &t.messages[0];
    assert_eq!(m.id, "e1");
    assert!(m.msg.is_empty() && m.attachments.is_none() && m.e2e.is_none());
    assert!(m.content.is_some(), "the ciphertext stays");
    let state = db.load_state().unwrap();
    let last = state.rooms[0].last_message.as_ref().unwrap();
    assert!(last.msg.is_empty() && last.content.is_some());
    assert_eq!(state.subscriptions[0].e2e_key, None);
    assert_eq!(state.me.unwrap().e2e, None);
    assert!(db.load_outbox().unwrap().is_empty());
    db.conn_checkpoint();
    scan("after checkpoint");
}

fn assert_not_on_disk(dir: &Path, needle: &str, stage: &str) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            !bytes.windows(needle.len()).any(|w| w == needle.as_bytes()),
            "{needle} found in {} ({stage})",
            path.display()
        );
    }
}

#[test]
fn private_settings_never_reach_the_file() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let needle = "SMTPPASSWORDNEEDLE";
    let setting = |id: &str, value: &str| Setting {
        id: id.into(),
        value: json!(value),
        ..Default::default()
    };
    // `private-settings-changed` gives an admin the value in clear; the
    // public event of another setting marks the settings dirty.
    let mut ws = Workspace::new();
    ws.apply_setting_event(crate::Change::Updated, setting("Site_Name", "Public"), true);
    ws.apply_setting_event(
        crate::Change::Inserted,
        setting("SMTP_Password", needle),
        false,
    );
    ws.apply_setting_event(
        crate::Change::Updated,
        setting("SMTP_Password", needle),
        false,
    );
    // What the app hands to the cache: the workspace's settings.
    let list = |ws: &Workspace| -> Vec<Setting> {
        ws.settings()
            .iter()
            .map(|(id, value)| Setting {
                id: id.to_owned(),
                value: value.clone(),
                ..Default::default()
            })
            .collect()
    };
    db.write(Batch {
        settings: Some(list(&ws)),
        ..Default::default()
    })
    .unwrap();
    assert_not_on_disk(tmp.path(), needle, "settings batch");
    db.write(Batch {
        full: Some(Box::new(CachedState {
            settings: list(&ws),
            ..Default::default()
        })),
        ..Default::default()
    })
    .unwrap();
    assert_not_on_disk(tmp.path(), needle, "full write");
    let stored = db.load_state().unwrap().settings;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].id, "Site_Name");
    db.conn_checkpoint();
    assert_not_on_disk(tmp.path(), needle, "after checkpoint");
}

#[test]
fn settings_of_schema_1_are_purged_on_upgrade() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("srv");
    let mut db = open(&dir, "u1");
    db.write(Batch {
        me: Some(me("u1", "alice")),
        settings: Some(fixture_state().settings),
        ..Default::default()
    })
    .unwrap();
    drop(db);
    // A schema 1 cache that stored a private setting.
    let needle = "S3SECRETKEYNEEDLE";
    let conn = Connection::open(dir.join(FILE_NAME)).unwrap();
    conn.execute(
        "INSERT INTO docs (kind, id, json) VALUES ('setting', 'FileUpload_S3_AWSSecretAccessKey', ?1)",
        [json!({"_id": "FileUpload_S3_AWSSecretAccessKey", "value": needle}).to_string()],
    )
    .unwrap();
    conn.pragma_update(None, "user_version", 1).unwrap();
    drop(conn);
    let on_disk = std::fs::read_dir(&dir).unwrap().any(|entry| {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
    });
    assert!(on_disk, "the old cache holds the value");

    let (db, report) = CacheDb::open(&dir, "u1").unwrap();
    assert_eq!(report, OpenReport::default());
    let v: i64 = db
        .conn_ref()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    let state = db.load_state().unwrap();
    assert!(state.settings.is_empty());
    assert!(state.me.is_some(), "other documents stay");
    assert_not_on_disk(&dir, needle, "after the upgrade");
    drop(db);
    assert_not_on_disk(&dir, needle, "after closing");
}

#[test]
fn coalesced_batches_do_not_bring_back_a_removed_room() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    db.write(Batch {
        full: Some(Box::new(fixture_state())),
        ..Default::default()
    })
    .unwrap();
    let mut a = Batch {
        timelines: vec![timeline("R1", messages("R1", 3))],
        ..Default::default()
    };
    a.merge(Batch {
        rooms: vec![("R1".into(), None, None)],
        ..Default::default()
    });
    assert!(a.timelines.is_empty());
    db.write(a).unwrap();
    assert!(
        db.load_timeline(&TimelineKey::room("R1"))
            .unwrap()
            .is_none()
    );
    // A later snapshot that no longer lists a room drops its timeline too.
    let mut b = Batch {
        timelines: vec![timeline("R9", messages("R9", 2))],
        ..Default::default()
    };
    b.merge(Batch {
        full: Some(Box::new(fixture_state())),
        ..Default::default()
    });
    assert!(b.timelines.is_empty());
}

#[test]
fn batches_merge_later_wins() {
    let mut a = Batch {
        rooms: vec![("R1".into(), Some(sub("R1", "a", RoomType::Channel)), None)],
        timelines: vec![timeline("R1", messages("R1", 1))],
        ..Default::default()
    };
    a.merge(Batch {
        rooms: vec![("R1".into(), None, None)],
        timelines: vec![timeline("R1", messages("R1", 2))],
        outbox: Some(Vec::new()),
        ..Default::default()
    });
    assert_eq!(a.rooms, vec![("R1".to_owned(), None, None)]);
    assert_eq!(a.timelines.len(), 1);
    assert_eq!(a.timelines[0].messages.len(), 2);
    a.merge(Batch {
        full: Some(Box::default()),
        ..Default::default()
    });
    assert!(a.rooms.is_empty() && a.full.is_some() && a.outbox.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn worker_reads_writes_and_destroys() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("srv");
    let opened = CacheHandle::open(dir.clone(), "u1".into(), None)
        .await
        .unwrap();
    assert!(opened.state.is_empty());
    let h = opened.handle;
    h.write(Batch {
        full: Some(Box::new(fixture_state())),
        timelines: vec![timeline("R1", messages("R1", 5))],
        ..Default::default()
    });
    assert!(h.flush_blocking(std::time::Duration::from_secs(5)));
    assert_eq!(
        h.timeline(TimelineKey::room("R1"))
            .await
            .unwrap()
            .messages
            .len(),
        5
    );
    assert!(h.size().await > 0);
    drop(h);
    // Reopened with the room preloaded.
    let opened = CacheHandle::open(dir.clone(), "u1".into(), Some(TimelineKey::room("R1")))
        .await
        .unwrap();
    assert!(!opened.state.subscriptions.is_empty());
    assert_eq!(opened.preloaded.unwrap().messages.len(), 5);
    opened.handle.clear().await.unwrap();
    opened.handle.destroy().await.unwrap();
    assert!(!dir.exists());
}

/// The read of a timeline, which stamps it as used, is queued by the call:
/// a flush after it covers it though nobody awaited the rows yet.
#[tokio::test]
async fn a_flush_covers_a_timeline_read_not_polled_yet() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("srv");
    let h = CacheHandle::open(dir.clone(), "u1".into(), None)
        .await
        .unwrap()
        .handle;
    for rid in ["A", "B"] {
        h.write(Batch {
            timelines: vec![timeline(rid, messages(rid, 2))],
            ..Default::default()
        });
        assert!(h.flush_blocking(std::time::Duration::from_secs(10)));
    }
    let rows = h.timeline(TimelineKey::room("A"));
    assert!(h.flush_blocking(std::time::Duration::from_secs(10)));
    let newest = open(&dir, "u1").timeline_keys().unwrap().remove(0);
    assert_eq!(newest.rid, "A");
    assert_eq!(rows.await.unwrap().messages.len(), 2);
}

// --- workspace -------------------------------------------------------------------

fn cached_workspace() -> Workspace {
    let mut a = sub("A", "a", RoomType::Channel);
    a.updated_at = Some(ts(100));
    a.unread = 3;
    let mut gone = sub("GONE", "gone", RoomType::Channel);
    gone.updated_at = Some(ts(100));
    let mut ws = Workspace::new();
    assert!(ws.apply_cached(CachedState {
        me: Some(me("u1", "alice")),
        subscriptions: vec![a, gone],
        rooms: vec![room("A", "a", RoomType::Channel)],
        ..Default::default()
    }));
    ws
}

#[test]
fn initial_load_replaces_the_cached_workspace() {
    let mut ws = cached_workspace();
    assert!(ws.from_cache());
    assert_eq!(ws.subscription("A").unwrap().unread, 3);
    // Applying again (or over live data) does nothing.
    assert!(!ws.apply_cached(CachedState::default()));
    // The server: same `_updatedAt` (a tie), but read meanwhile; GONE was left.
    let mut a = sub("A", "a", RoomType::Channel);
    a.updated_at = Some(ts(100));
    a.unread = 0;
    ws.apply_initial(crate::sync::InitialData {
        me: me("u1", "alice"),
        subscriptions: vec![a],
        rooms: vec![room("A", "a", RoomType::Channel)],
        next_since: Some(ts(1)),
        ..Default::default()
    });
    assert!(!ws.from_cache());
    assert_eq!(
        ws.subscription("A").unwrap().unread,
        0,
        "the server wins a tie"
    );
    assert!(ws.room("GONE").is_none(), "tombstones win");
}

#[test]
fn realtime_touch_keeps_the_newer_copy() {
    let mut ws = cached_workspace();
    // A realtime update after the cache was shown.
    let mut a = sub("A", "a", RoomType::Channel);
    a.updated_at = Some(ts(300));
    a.unread = 7;
    ws.apply_subscription(crate::Change::Updated, a);
    // The snapshot started before it (older copy).
    let mut old = sub("A", "a", RoomType::Channel);
    old.updated_at = Some(ts(200));
    ws.apply_initial(crate::sync::InitialData {
        me: me("u1", "alice"),
        subscriptions: vec![old],
        next_since: Some(ts(1)),
        ..Default::default()
    });
    assert_eq!(ws.subscription("A").unwrap().unread, 7);
}

#[test]
fn seeded_messages_give_way_to_the_first_page() {
    let mut ws = cached_workspace();
    ws.open_room("A");
    let cached = vec![
        msg("m1", "A", 1_000, "u2"),
        msg("m2", "A", 2_000, "u2"),
        msg("m3", "A", 3_000, "u2"),
    ];
    assert!(ws.seed_cached_messages("A", None, None, cached));
    let t = ws.timeline("A").unwrap();
    assert_eq!(t.len(), 3);
    assert!(t.has_seeded());
    assert_eq!(
        t.last_updated_at(),
        None,
        "no sync watermark from the cache"
    );
    // A pending message and a realtime message meanwhile.
    let pending = ws.new_local_message("A", "hi", None, false);
    ws.add_pending(pending.clone());
    ws.apply_message(msg("live", "A", 4_000, "u2"));
    // Offline: the first page fails; the cache stays.
    let (c, tk) = ws.begin_load_older_ticket("A").unwrap();
    ws.finish_load_older_ticket("A", tk, c, Err("not connected".into()));
    assert_eq!(ws.timeline("A").unwrap().len(), 5);
    // Online: m2 was deleted and m3 edited while offline.
    let mut m3 = msg("m3", "A", 3_000, "u2");
    m3.msg = "edited".into();
    m3.updated_at = Some(ts(9_000));
    let (c, tk) = ws.begin_load_older_ticket("A").unwrap();
    ws.finish_load_older_ticket("A", tk, c, Ok(vec![msg("m1", "A", 1_000, "u2"), m3]));
    let t = ws.timeline("A").unwrap();
    let ids: Vec<&str> = t.messages().map(|m| m.id.as_str()).collect();
    assert!(!ids.contains(&"m2"), "deleted while offline: {ids:?}");
    assert!(ids.contains(&"live") && ids.contains(&pending.id.as_str()));
    assert_eq!(t.get("m3").unwrap().message.msg, "edited");
    assert!(!t.has_seeded());
    // Seeding a loaded timeline does nothing.
    assert!(!ws.seed_cached_messages("A", None, None, vec![msg("m9", "A", 5, "u2")]));
}

#[test]
fn seeded_thread_gives_way_to_the_first_page() {
    let mut ws = cached_workspace();
    ws.open_thread("A", "P");
    let mut r1 = msg("r1", "A", 1_000, "u2");
    r1.tmid = Some("P".into());
    let mut r2 = msg("r2", "A", 2_000, "u2");
    r2.tmid = Some("P".into());
    let parent = msg("P", "A", 500, "u2");
    assert!(ws.seed_cached_messages("A", Some("P"), Some(parent.clone()), vec![r1.clone(), r2]));
    let t = ws.thread("P").unwrap();
    assert_eq!(t.len(), 2);
    assert_eq!(t.parent(), Some(&parent));
    let (_, tk) = ws.begin_load_thread_ticket("P").unwrap();
    let page = rocketchat::models::Paginated {
        items: vec![r1],
        count: 1,
        offset: 0,
        total: 1,
        raw_len: 1,
        refused: 0,
        dropped: 0,
    };
    ws.finish_load_thread_ticket("P", tk, Ok(page));
    let ids: Vec<&str> = ws
        .thread("P")
        .unwrap()
        .messages()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(ids, vec!["r1"]);
}

impl CacheDb {
    /// Moves the WAL into the database file (tests that scan the files).
    fn conn_checkpoint(&self) {
        let _: (i64, i64, i64) = self
            .conn_ref()
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
    }
}

// --- sidebar thread data ---------------------------------------------------------

fn thread_parent(id: &str, rid: &str, tlm: i64) -> Message {
    let mut m = msg(id, rid, 1000, "u2");
    m.tcount = Some(1);
    m.tlm = Some(ts(tlm));
    m.replies = Some(vec!["u1".into()]);
    m
}

fn threads_fixture() -> CachedThreads {
    CachedThreads {
        followed: vec![
            CachedFollowed {
                rid: "A".into(),
                tmids: vec!["t1".into(), "t2".into()],
                synced_activity: Some(ts(5000)),
                short: Some(crate::thread_index::ShortCrawl { count: 5, kept: 2 }),
            },
            CachedFollowed {
                rid: "B".into(),
                tmids: Vec::new(),
                synced_activity: None,
                short: None,
            },
        ],
        parents: vec![
            thread_parent("t1", "A", 4000),
            thread_parent("t2", "A", 3000),
        ],
        parents_synced: vec![CachedParentsSynced {
            rid: "A".into(),
            synced_activity: Some(ts(5000)),
        }],
        starred: vec![CachedStarred {
            rid: "A".into(),
            tmids: vec!["t1".into()],
            scanned_at: Some(ts(5100)),
            scanned_lm: Some(ts(4900)),
        }],
    }
}

fn sorted(mut t: CachedThreads) -> CachedThreads {
    t.followed.sort_by(|a, b| a.rid.cmp(&b.rid));
    t.parents.sort_by(|a, b| a.id.cmp(&b.id));
    t.parents_synced.sort_by(|a, b| a.rid.cmp(&b.rid));
    t.starred.sort_by(|a, b| a.rid.cmp(&b.rid));
    t
}

#[test]
fn thread_data_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    db.write(Batch {
        threads: Some(threads_fixture()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(sorted(db.load_state().unwrap().threads), threads_fixture());
    drop(db);
    // Survives a restart; a full snapshot keeps it for rooms it still lists.
    let mut db = open(tmp.path(), "u1");
    assert_eq!(sorted(db.load_state().unwrap().threads), threads_fixture());
    let mut with_b = threads_fixture();
    with_b.parents.push(thread_parent("t5", "B", 100));
    with_b.parents_synced.push(CachedParentsSynced {
        rid: "B".into(),
        synced_activity: Some(ts(100)),
    });
    with_b.starred.push(CachedStarred {
        rid: "B".into(),
        tmids: vec!["t5".into()],
        scanned_at: None,
        scanned_lm: None,
    });
    db.write(Batch {
        threads: Some(with_b.clone()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(sorted(db.load_state().unwrap().threads), sorted(with_b));
    db.write(Batch {
        full: Some(Box::new(CachedState {
            subscriptions: vec![sub("A", "a", RoomType::Channel)],
            ..Default::default()
        })),
        ..Default::default()
    })
    .unwrap();
    let t = sorted(db.load_state().unwrap().threads);
    let mut only_a = threads_fixture();
    only_a.retain_rooms(|rid| rid == "A");
    assert_eq!(only_a.followed.len(), 1);
    assert_eq!(t, only_a, "B is no longer listed");
    // A room that is gone takes its thread data along.
    db.write(Batch {
        rooms: vec![("A".into(), None, None)],
        ..Default::default()
    })
    .unwrap();
    assert!(db.load_state().unwrap().threads.is_empty());
    // A new set replaces the old one, writing only what changed; "clear"
    // drops it.
    db.write(Batch {
        threads: Some(threads_fixture()),
        ..Default::default()
    })
    .unwrap();
    let before = db.conn_ref().total_changes();
    db.write(Batch {
        threads: Some(threads_fixture()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(db.conn_ref().total_changes(), before, "nothing changed");
    let mut next = threads_fixture();
    next.parents[0].tcount = Some(7);
    db.write(Batch {
        threads: Some(next),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(db.conn_ref().total_changes(), before + 1, "one parent");
    db.write(Batch {
        threads: Some(CachedThreads {
            parents: vec![thread_parent("t9", "A", 1)],
            ..Default::default()
        }),
        ..Default::default()
    })
    .unwrap();
    let t = db.load_state().unwrap().threads;
    assert!(t.followed.is_empty() && t.parents_synced.is_empty());
    assert_eq!(t.parents.len(), 1);
    db.clear().unwrap();
    assert!(db.load_state().unwrap().threads.is_empty());
}

#[test]
fn thread_parents_keep_no_e2e_plaintext() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let mut p = decrypted("t1", "A", "top secret thread");
    p.tcount = Some(2);
    db.write(Batch {
        threads: Some(CachedThreads {
            parents: vec![p],
            ..Default::default()
        }),
        ..Default::default()
    })
    .unwrap();
    let raw: String = db
        .conn_ref()
        .query_row(
            "SELECT json FROM docs WHERE kind = 'thread_parent'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!raw.contains("top secret"));
}

#[test]
fn batches_merge_thread_data_and_full_snapshots() {
    let mut a = Batch {
        threads: Some(threads_fixture()),
        ..Default::default()
    };
    a.merge(Batch {
        full: Some(Box::new(CachedState {
            subscriptions: vec![sub("B", "b", RoomType::Channel)],
            ..Default::default()
        })),
        ..Default::default()
    });
    let t = a.threads.as_ref().unwrap();
    assert_eq!(t.followed.len(), 1);
    assert_eq!(t.followed[0].rid, "B");
    assert!(t.parents.is_empty() && t.parents_synced.is_empty());
    // A room that is gone in a later batch: its thread data of the
    // earlier batch must not bring it back.
    let mut a = Batch {
        threads: Some(threads_fixture()),
        ..Default::default()
    };
    a.merge(Batch {
        rooms: vec![("A".into(), None, None)],
        ..Default::default()
    });
    let t = a.threads.as_ref().unwrap();
    assert_eq!(t.followed.len(), 1);
    assert_eq!(t.followed[0].rid, "B");
    assert!(t.parents.is_empty() && t.parents_synced.is_empty());
    a.merge(Batch {
        threads: Some(CachedThreads::default()),
        ..Default::default()
    });
    assert_eq!(a.threads, Some(CachedThreads::default()));
}

/// A cached workspace in Following mode with thread data: A had a reply
/// after its crawl (at 6000), B did not.
fn cached_thread_workspace(mode: crate::sidebar_layout::ThreadsMode) -> Workspace {
    let mut a = sub("A", "a", RoomType::Channel);
    a.lr = Some(ts(5000));
    a.tunread = Some(vec!["t2".into()]);
    let mut b = sub("B", "b", RoomType::Channel);
    b.lr = Some(ts(2000));
    let mut ws = Workspace::new();
    ws.set_thread_config(mode, []);
    let mut threads = threads_fixture();
    threads.followed[1].synced_activity = Some(ts(2000));
    threads.followed.push(CachedFollowed {
        rid: "LEFT".into(),
        tmids: vec!["t3".into()],
        synced_activity: None,
        short: None,
    });
    threads.parents.push(thread_parent("t3", "LEFT", 1));
    assert!(ws.apply_cached(CachedState {
        me: Some(me("u1", "alice")),
        subscriptions: vec![a, b],
        threads,
        ..Default::default()
    }));
    ws
}

#[test]
fn restored_thread_data_is_confirmed_by_the_initial_load() {
    use crate::sidebar_layout::ThreadsMode;
    let mut ws = cached_thread_workspace(ThreadsMode::Following);
    let idx = ws.thread_index();
    assert!(idx.parent("t1").is_some());
    assert!(idx.parent("t3").is_none(), "rooms the account has not");
    assert!(idx.followed("LEFT").is_none());
    let a = idx.followed("A").unwrap();
    assert!(a.stale, "not current until the initial load");
    assert_eq!(a.tmids.len(), 2);
    assert!(!idx.is_stale("t2"));

    // The server: A had a reply at 6000 (in t2), B had none.
    let mut a = sub("A", "a", RoomType::Channel);
    a.lr = Some(ts(6000));
    a.tunread = Some(vec!["t2".into()]);
    let mut b = sub("B", "b", RoomType::Channel);
    b.lr = Some(ts(2000));
    ws.take_changes();
    ws.apply_initial(crate::sync::InitialData {
        me: me("u1", "alice"),
        subscriptions: vec![a, b],
        next_since: Some(ts(1)),
        ..Default::default()
    });
    let idx = ws.thread_index();
    assert!(idx.followed("A").unwrap().stale, "replies since its crawl");
    assert!(!idx.followed("B").unwrap().stale);
    assert!(idx.is_stale("t2") && idx.is_stale("t1"));
    // A newer copy of a stale parent makes it current.
    ws.apply_thread_parents(vec![thread_parent("t2", "A", 6000)]);
    assert!(!ws.thread_index().is_stale("t2"));
    // An identical copy too.
    let t1 = ws.thread_index().parent("t1").unwrap().clone();
    ws.apply_thread_parents(vec![t1]);
    assert!(!ws.thread_index().is_stale("t1"));
}

/// Cached thread ids over the id bound (an older build stored what a
/// server sent) are dropped on read-back, from followed and starred sets
/// alike, and a room keeps at most 3,000 starred ones (the first stored).
#[test]
fn cached_followed_tmids_over_the_id_bound_are_dropped() {
    use crate::sidebar_layout::ThreadsMode;
    let long = "t".repeat(rocketchat::bound::MAX_ID + 1);
    let mut ws = Workspace::new();
    ws.set_thread_config(ThreadsMode::Following, []);
    ws.set_starred_threads(true);
    let mut threads = threads_fixture();
    threads.followed[0].tmids.push(long.clone());
    threads.starred[0].tmids.push(long.clone());
    let many: Vec<String> = (0..3_100).map(|i| format!("s{i:04}")).collect();
    threads.starred.push(CachedStarred {
        rid: "B".into(),
        tmids: many.clone(),
        scanned_at: None,
        scanned_lm: None,
    });
    assert!(ws.apply_cached(CachedState {
        me: Some(me("u1", "alice")),
        subscriptions: vec![
            sub("A", "a", RoomType::Channel),
            sub("B", "b", RoomType::Channel),
        ],
        threads,
        ..Default::default()
    }));
    let idx = ws.thread_index();
    let a = idx.followed("A").unwrap();
    assert_eq!(a.tmids.iter().collect::<Vec<_>>(), ["t1", "t2"]);
    let starred: Vec<(&str, &str)> = idx.starred().collect();
    assert!(starred.contains(&("A", "t1")));
    assert!(
        starred
            .iter()
            .all(|(_, t)| t.len() <= rocketchat::bound::MAX_ID)
    );
    let b: Vec<&str> = starred
        .iter()
        .filter(|(r, _)| *r == "B")
        .map(|(_, t)| *t)
        .collect();
    assert_eq!(b.len(), 3_000);
    assert!(b.iter().all(|t| many[..3_000].iter().any(|m| m == t)));
}

#[test]
fn restored_followed_sets_need_following_mode() {
    use crate::sidebar_layout::ThreadsMode;
    let ws = cached_thread_workspace(ThreadsMode::UnreadKept);
    assert!(ws.thread_index().followed("A").is_none());
    assert!(ws.thread_index().parent("t2").is_some());
    let ws = cached_thread_workspace(ThreadsMode::Off);
    assert!(ws.thread_index().is_empty());
}

#[test]
fn restored_starred_threads_with_threads_off() {
    use crate::sidebar_layout::ThreadsMode;
    let cached = |pins: bool| {
        let mut ws = Workspace::new();
        ws.set_thread_config(ThreadsMode::Off, []);
        ws.set_starred_threads(pins);
        let mut threads = threads_fixture();
        threads.starred.push(CachedStarred {
            rid: "LEFT".into(),
            tmids: vec!["t3".into()],
            scanned_at: None,
            scanned_lm: None,
        });
        assert!(ws.apply_cached(CachedState {
            me: Some(me("u1", "alice")),
            subscriptions: vec![sub("A", "a", RoomType::Channel)],
            threads,
            ..Default::default()
        }));
        ws
    };
    let ws = cached(true);
    let idx = ws.thread_index();
    assert_eq!(idx.starred().collect::<Vec<_>>(), [("A", "t1")]);
    assert!(idx.parent("t1").is_some() && idx.parent("t2").is_none());
    assert_eq!(idx.starred_scan("A").unwrap().lm, Some(ts(4900)));
    assert!(idx.starred_scan("LEFT").is_none());
    let ws = cached(false);
    assert!(ws.thread_index().is_empty());
    assert_eq!(ws.thread_index().starred().count(), 0);
    // The cached settings disallow starring: nothing is restored.
    let mut ws = Workspace::new();
    ws.set_thread_config(ThreadsMode::Off, []);
    ws.set_starred_threads(true);
    assert!(ws.thread_index().pins_enabled());
    assert!(ws.apply_cached(CachedState {
        me: Some(me("u1", "alice")),
        settings: vec![Setting {
            id: "Message_AllowStarring".into(),
            value: json!(false),
            ..Default::default()
        }],
        subscriptions: vec![sub("A", "a", RoomType::Channel)],
        threads: threads_fixture(),
        ..Default::default()
    }));
    assert!(!ws.thread_index().pins_enabled());
    assert_eq!(ws.thread_index().starred().count(), 0);
}

#[test]
fn restored_flags_pin_their_threads() {
    use crate::sidebar_layout::ThreadsMode;
    let mut svc = sub("SVC", "rustket-sync-u1", RoomType::Private);
    svc.u.id = "u1".into();
    svc.open = false;
    svc.roles = Some(vec!["owner".into()]);
    let mut fields = rocketchat::models::ServiceFields::new("u1");
    fields.set(
        rocketchat::models::FLAGS_KEY,
        json!({ "threads": { "t2": { "c": "red", "rid": "A", "t": 1 } } }),
    );
    svc.custom_fields = Some(fields.to_custom_fields());
    let mut ws = Workspace::new();
    ws.set_thread_config(ThreadsMode::Off, []);
    assert!(ws.apply_cached(CachedState {
        me: Some(me("u1", "alice")),
        rooms: vec![crate::test_util::service_room(&svc, "u1", 1)],
        subscriptions: vec![sub("A", "a", RoomType::Channel), svc],
        threads: threads_fixture(),
        ..Default::default()
    }));
    assert_eq!(ws.service_rooms(), ["SVC"]);
    assert_eq!(ws.thread_flag("t2"), Some(crate::flags::FlagColor::Red));
    let idx = ws.thread_index();
    assert!(idx.is_flagged("t2") && !idx.pins_enabled());
    assert!(idx.parent("t2").is_some() && idx.parent("t1").is_none());
}

#[test]
fn restored_parents_are_current_up_to_their_mark() {
    use crate::sidebar_layout::ThreadsMode;
    // A's parents were written before a reply the cached subscription has
    // (lr 5000): stale although the server's lr is the cached one.
    let mut a = sub("A", "a", RoomType::Channel);
    a.lr = Some(ts(5000));
    let mut b = sub("B", "b", RoomType::Channel);
    b.lr = Some(ts(2000));
    let mut threads = threads_fixture();
    threads.parents_synced[0].synced_activity = Some(ts(4500));
    // B's parent has no mark: not known to be current.
    threads.parents.push(thread_parent("t4", "B", 1500));
    let mut ws = Workspace::new();
    ws.set_thread_config(ThreadsMode::Unread, []);
    assert!(ws.apply_cached(CachedState {
        me: Some(me("u1", "alice")),
        subscriptions: vec![a.clone(), b.clone()],
        threads,
        ..Default::default()
    }));
    ws.apply_initial(crate::sync::InitialData {
        me: me("u1", "alice"),
        subscriptions: vec![a, b],
        next_since: Some(ts(1)),
        ..Default::default()
    });
    let idx = ws.thread_index();
    assert!(idx.is_stale("t1") && idx.is_stale("t2") && idx.is_stale("t4"));
}

/// Later's messages and scans survive a restart, follow the rooms of full
/// snapshots and of removals, keep no E2E plaintext and restore into a
/// workspace that tracks stars.
#[test]
fn later_data_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let mut starred = msg("s1", "A", 1000, "u2");
    starred.starred = Some(vec![rocketchat::models::IdRef { id: "u1".into() }]);
    let later = CachedLater {
        messages: vec![
            starred.clone(),
            msg("c1", "B", 1000, "u2"),
            decrypted("e1", "A", "top secret later"),
        ],
        scans: vec![CachedLaterScan {
            rid: "A".into(),
            scanned_at: Some(ts(5000)),
            scanned_lm: Some(ts(900)),
        }],
        ..Default::default()
    };
    db.write(Batch {
        later: Some(later),
        ..Default::default()
    })
    .unwrap();
    let raw: Vec<String> = {
        let mut st = db
            .conn_ref()
            .prepare("SELECT json FROM docs WHERE kind = 'later_msg'")
            .unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    assert_eq!(raw.len(), 3);
    assert!(!raw.iter().any(|j| j.contains("top secret")));
    drop(db);
    let mut db = open(tmp.path(), "u1");
    let state = db.load_state().unwrap();
    assert_eq!(state.later.messages.len(), 3);
    assert_eq!(state.later.scans.len(), 1);
    // Restored into a workspace (cache first, then tracking on).
    let mut ws = Workspace::new();
    ws.apply_me(me("u1", "alice"));
    ws.set_later_tracking(true);
    let mut state = state;
    state.me = Some(me("u1", "alice"));
    state.subscriptions = vec![sub("A", "a", RoomType::Channel)];
    assert!(ws.apply_cached(state));
    assert!(ws.later_index().is_starred("s1"));
    assert!(ws.starred_scan("A").is_some());
    // A copy without a reminder is not kept.
    assert!(ws.later_message("c1").is_none());
    // A full snapshot keeps the rooms it lists; a removal takes them along.
    db.write(Batch {
        full: Some(Box::new(CachedState {
            subscriptions: vec![sub("A", "a", RoomType::Channel)],
            ..Default::default()
        })),
        ..Default::default()
    })
    .unwrap();
    let l = db.load_state().unwrap().later;
    assert_eq!(l.messages.len(), 2, "B is no longer listed");
    db.write(Batch {
        rooms: vec![("A".into(), None, None)],
        ..Default::default()
    })
    .unwrap();
    assert!(db.load_state().unwrap().later.is_empty());
}

/// A delta write changes and drops only the messages it names (batches
/// waiting for the writer fold into one), and Later's messages count
/// against the message budget.
#[test]
fn later_delta_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let scan = |rid: &str| CachedLaterScan {
        rid: rid.into(),
        scanned_at: Some(ts(5000)),
        scanned_lm: Some(ts(900)),
    };
    db.write(Batch {
        later: Some(CachedLater {
            messages: vec![msg("a", "A", 1000, "u2"), msg("b", "A", 1001, "u2")],
            scans: vec![scan("A")],
            ..Default::default()
        }),
        ..Default::default()
    })
    .unwrap();
    let mut first = Batch {
        later: Some(CachedLater {
            messages: vec![msg("c", "A", 1002, "u2")],
            removed: vec!["a".into()],
            scans: vec![scan("A")],
            delta: true,
        }),
        ..Default::default()
    };
    let mut edited = msg("b", "A", 1001, "u2");
    edited.msg = "edited".into();
    first.merge(Batch {
        later: Some(CachedLater {
            messages: vec![edited],
            removed: vec!["c".into()],
            scans: vec![scan("A"), scan("B")],
            delta: true,
        }),
        ..Default::default()
    });
    db.write(first).unwrap();
    let mut l = db.load_state().unwrap().later;
    l.messages.sort_by(|x, y| x.id.cmp(&y.id));
    let ids: Vec<&str> = l.messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["b"]);
    assert_eq!(l.messages[0].msg, "edited");
    assert_eq!(l.scans.len(), 2);
}

#[test]
fn scheduled_entries_keep_their_send_time() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let entries = vec![
        OutboxEntry {
            message: msg("o1", "R1", 5, "u1"),
            queued: true,
            maybe_sent: false,
            error: None,
            send_at: None,
            scheduled: false,
            reactions: Vec::new(),
        },
        OutboxEntry {
            message: msg("s1", "R1", 6, "u1"),
            queued: false,
            maybe_sent: false,
            error: None,
            send_at: Some(1_900_000_000_000),
            scheduled: false,
            reactions: Vec::new(),
        },
        // Fell due and queued: it stays known as a scheduled one.
        OutboxEntry {
            message: msg("d1", "R1", 7, "u1"),
            queued: true,
            maybe_sent: false,
            error: None,
            send_at: None,
            scheduled: true,
            reactions: Vec::new(),
        },
        OutboxEntry {
            message: msg("d2", "R1", 8, "u1"),
            queued: true,
            maybe_sent: true,
            error: None,
            send_at: None,
            scheduled: true,
            reactions: Vec::new(),
        },
    ];
    db.write(Batch {
        outbox: Some(entries.clone()),
        ..Default::default()
    })
    .unwrap();
    drop(db);
    let db = open(tmp.path(), "u1");
    // Outbox rows first, then the scheduled table.
    let mut expected = entries.clone();
    let s1 = expected.remove(1);
    expected.push(s1);
    assert_eq!(db.load_outbox().unwrap(), expected);
    // An older Rustket reads any non-zero `queued` as queued.
    let mut st = db
        .conn_ref()
        .prepare("SELECT queued FROM outbox ORDER BY id")
        .unwrap();
    let v: Vec<i64> = st
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(v, [5, 6, 1]);
}

#[test]
fn scheduled_table_needs_no_schema_bump() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("srv");
    let mut db = open(&dir, "u1");
    db.write(Batch {
        outbox: Some(vec![
            OutboxEntry {
                message: msg("o1", "R1", 5, "u1"),
                queued: true,
                maybe_sent: false,
                error: None,
                send_at: None,
                scheduled: false,
                reactions: Vec::new(),
            },
            OutboxEntry {
                message: msg("s1", "R1", 6, "u1"),
                queued: false,
                maybe_sent: false,
                error: None,
                send_at: Some(9_000),
                scheduled: false,
                reactions: Vec::new(),
            },
        ]),
        ..Default::default()
    })
    .unwrap();
    let v: i64 = db
        .conn_ref()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, 2, "an older Rustket still opens the cache");
    drop(db);
    // What v0.2.7 does with the file: rewrite the outbox, switch account.
    let conn = Connection::open(dir.join(FILE_NAME)).unwrap();
    conn.execute_batch("DELETE FROM outbox; UPDATE meta SET value = 'u2' WHERE key = 'user_id';")
        .unwrap();
    drop(conn);
    // The scheduled row survived the old outbox rewrite, but belongs to u1.
    let (db, _) = CacheDb::open(&dir, "u2").unwrap();
    assert!(db.load_outbox().unwrap().is_empty());
    drop(db);
    let (db, report) = CacheDb::open(&dir, "u1").unwrap();
    assert!(report.user_changed, "the account switch empties everything");
    assert!(db.load_outbox().unwrap().is_empty());
    // A database without the table (made by an older version) gets it.
    let dir2 = tmp.path().join("old");
    drop(open(&dir2, "u1"));
    let conn = Connection::open(dir2.join(FILE_NAME)).unwrap();
    conn.execute_batch("DROP TABLE scheduled;").unwrap();
    drop(conn);
    let db = open(&dir2, "u1");
    assert!(db.load_outbox().unwrap().is_empty());
}

#[tokio::test]
async fn search_finds_plain_messages_once_and_never_ciphertext() {
    use crate::search::{LocalMatcher, MatchCtx, SearchQuery};
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("srv");
    let h = CacheHandle::open(dir, "u1".into(), None)
        .await
        .unwrap()
        .handle;
    let mut plain = messages("R1", 3);
    plain[0].msg = "the kumquat harvest".into();
    plain[2].msg = "another Kumquat".into();
    let mut reply = plain[2].clone();
    reply.tmid = Some("R1-m000".into());
    let thread = CachedTimeline {
        key: TimelineKey::thread("R1", "R1-m000"),
        parent: None,
        messages: vec![reply],
    };
    let mut other = messages("R2", 1);
    other[0].msg = "kumquat elsewhere".into();
    h.write(Batch {
        timelines: vec![
            timeline("R1", plain),
            thread,
            timeline("R2", other),
            timeline("R3", vec![decrypted("e1", "R3", "secret kumquat")]),
        ],
        ..Default::default()
    });
    assert!(h.flush_blocking(std::time::Duration::from_secs(5)));
    let ctx = MatchCtx {
        user_id: "u1".into(),
        username: "u1".into(),
        offset: chrono::FixedOffset::east_opt(0).unwrap(),
    };
    let m = LocalMatcher::new(&SearchQuery::parse("kumquat"), &ctx).unwrap();
    let found = h.search(m.clone(), None, 10).await;
    let ids: Vec<&str> = found.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["R1-m002", "R1-m000", "R2-m000"]);
    let only = std::collections::HashSet::from(["R2".to_owned()]);
    let found = h.search(m.clone(), Some(only), 10).await;
    assert_eq!(found.len(), 1);
    assert_eq!(h.search(m, None, 1).await.len(), 1);
}

#[test]
fn search_stops_early_filters_in_sql_and_can_be_cancelled() {
    use crate::search::{LocalMatcher, MatchCtx, SearchQuery};
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let mut all = Vec::new();
    for rid in ["R1", "R2", "R3"] {
        let mut list = messages(rid, 100);
        for m in &mut list {
            m.msg = format!("Deploy note {}", m.id);
        }
        all.push(timeline(rid, list));
    }
    db.write(Batch {
        timelines: all,
        ..Default::default()
    })
    .unwrap();
    let ctx = MatchCtx {
        user_id: "u1".into(),
        username: "u1".into(),
        offset: chrono::FixedOffset::east_opt(0).unwrap(),
    };
    let m = LocalMatcher::new(&SearchQuery::parse("deploy"), &ctx).unwrap();
    let never = || false;
    // Newest first, stopped at the limit.
    let found = db.search(&m, None, 5, &never).unwrap();
    let ids: Vec<&str> = found.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["R1-m099", "R2-m099", "R3-m099", "R1-m098", "R2-m098"]);
    // A word no message has: nothing decoded, nothing found.
    let none = LocalMatcher::new(&SearchQuery::parse("kumquat"), &ctx).unwrap();
    assert!(db.search(&none, None, 5, &never).unwrap().is_empty());
    // A replaced search stops.
    assert!(db.search(&m, None, 500, &|| true).unwrap().is_empty());
    assert_eq!(db.search(&m, None, 500, &never).unwrap().len(), 300);
}

/// A stored document that does not parse: the error text quotes none of it.
#[test]
fn json_error_text_holds_no_stored_content() {
    // A quoted value: serde's own text would repeat it.
    let e = serde_json::from_str::<u32>(r#""SECRET""#).unwrap_err();
    let text = CacheError::from(e).to_string();
    assert!(!text.contains("SECRET"), "{text}");
    assert!(
        text.starts_with("cache data: invalid type: string, expected u32"),
        "{text}"
    );
}

/// Marks every field of `MessageMarks` can hold that a plain row keeps
/// after `fit_to` (no attachment index, no reaction; the totals only on a
/// row with its lists, see [`with_lists`]; `md_dropped` not beside a cut
/// text).
fn stored_marks() -> rocketchat::bound::MessageMarks {
    rocketchat::bound::MessageMarks {
        text_cut: Some(5_000_000),
        more_attachments: 3,
        more_reactions: 2,
        replies_total: Some(30_000),
        starred_total: Some(40_000),
        part_hidden: true,
        payload_pruned: true,
        encrypted_too_large: true,
        ..Default::default()
    }
}

/// `m` with the (empty) replies and starred lists its totals count.
fn with_lists(mut m: Message) -> Message {
    m.replies = Some(Vec::new());
    m.starred = Some(Vec::new());
    m
}

/// The rows of `sql` (one text column).
fn rows(db: &CacheDb, sql: &str) -> Vec<String> {
    let mut st = db.conn_ref().prepare(sql).unwrap();
    st.query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// What the gate marked survives a restart: timeline rows, the thread
/// parent, sidebar thread parents and the Later view's messages are read
/// back through `from_cache`, which merges the stored marks.
#[test]
fn marks_survive_the_cache() {
    use rocketchat::bound;
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let mut marked = with_lists(msg("R1-a", "R1", 1_000, "u2"));
    marked.bounded = stored_marks();
    // A text the gate cut (its marks derived, not stored by hand).
    let long = serde_json::json!({"_id": "R1-b", "rid": "R1", "ts": {"$date": 2_000},
        "msg": "y".repeat((1 << 20) + 5), "u": {"_id": "u2", "username": "u2"}});
    let cut: Message = bound::from_value(long, &bound::MESSAGE).unwrap();
    assert_eq!(cut.bounded.text_cut, Some((1 << 20) + 5));
    let mut parent = with_lists(msg("P", "R1", 500, "u2"));
    parent.bounded = stored_marks();
    db.write(Batch {
        timelines: vec![
            timeline("R1", vec![marked.clone(), cut.clone()]),
            CachedTimeline {
                key: TimelineKey::thread("R1", "P"),
                parent: Some(parent.clone()),
                messages: vec![msg("R1-r", "R1", 600, "u2")],
            },
        ],
        threads: Some(CachedThreads {
            parents: vec![parent.clone()],
            ..Default::default()
        }),
        later: Some(CachedLater {
            messages: vec![marked.clone()],
            ..Default::default()
        }),
        ..Default::default()
    })
    .unwrap();
    // Written under `_rustketBounded`, only where there are marks.
    let json = rows(&db, "SELECT json FROM messages WHERE id = 'R1-a'");
    assert!(json[0].contains("\"_rustketBounded\":{"), "{}", json[0]);
    let plain = rows(&db, "SELECT json FROM messages WHERE id = 'R1-r'");
    assert!(!plain[0].contains("_rustketBounded"), "{}", plain[0]);
    drop(db);
    let mut db = open(tmp.path(), "u1");
    let t = db.load_timeline(&TimelineKey::room("R1")).unwrap().unwrap();
    assert_eq!(t.messages, vec![marked.clone(), cut]);
    assert_eq!(t.messages[0].bounded, stored_marks());
    let th = db
        .load_timeline(&TimelineKey::thread("R1", "P"))
        .unwrap()
        .unwrap();
    assert_eq!(th.parent.unwrap().bounded, stored_marks());
    let state = db.load_state().unwrap();
    assert_eq!(state.threads.parents, vec![parent]);
    assert_eq!(state.later.messages, vec![marked]);
}

/// A message row is stored as it was before the gate, byte for byte, when
/// it carries no marks: the gated model of every captured message
/// serializes as the model the derived code builds.
#[test]
fn ordinary_rows_are_stored_as_before() {
    fn values(v: &serde_json::Value, out: &mut Vec<serde_json::Value>) {
        match v {
            serde_json::Value::Object(o) => {
                if o.contains_key("_id") && o.contains_key("rid") && o.contains_key("u") {
                    out.push(v.clone());
                }
                o.values().for_each(|c| values(c, out));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|c| values(c, out)),
            _ => {}
        }
    }
    let mut list = Vec::new();
    for name in [
        "channels_history.json",
        "load_history.json",
        "load_history_system.json",
        "chat_get_message.json",
        "chat_get_pinned.json",
        "chat_get_starred.json",
        "chat_get_mentioned.json",
        "chat_get_thread_messages.json",
        "chat_get_threads_list.json",
        "chat_search.json",
        "chat_sync_messages.json",
        "chat_send_message.json",
        "chat_update.json",
        "message_forwarded.json",
        "rooms_media_confirm.json",
        "e2e/chat_get_message_e2e.json",
        "e2e/chat_get_message_e2e_upload.json",
    ] {
        values(&fixture(name), &mut list);
    }
    assert!(list.len() > 30, "{}", list.len());
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    for (i, v) in list.into_iter().enumerate() {
        // The derived parse, without the gate (what the cache stored before).
        let before = Message::deserialize(v.clone()).unwrap();
        let gated: Message = serde_json::from_value(v).unwrap();
        assert!(
            rocketchat::bound::Marks::is_empty(&gated.bounded),
            "{}",
            gated.id
        );
        let expected = serde_json::to_string(&before).unwrap();
        assert_eq!(
            serde_json::to_string(&gated).unwrap(),
            expected,
            "{}",
            gated.id
        );
        if gated.is_encrypted() {
            continue;
        }
        let rid = format!("T{i}");
        let mut m = gated;
        m.rid.clone_from(&rid);
        let expected = serde_json::to_string(&m).unwrap();
        db.write(Batch {
            timelines: vec![timeline(&rid, vec![m.clone()])],
            ..Default::default()
        })
        .unwrap();
        let stored = rows(
            &db,
            &format!(
                "SELECT m.json FROM messages m JOIN timelines t ON t.key = m.tl WHERE t.rid = '{rid}'"
            ),
        );
        assert_eq!(stored, vec![expected], "{}", m.id);
        let back = db.load_timeline(&TimelineKey::room(&rid)).unwrap().unwrap();
        assert_eq!(back.messages, vec![m]);
    }
}

/// A forged row with every mark set (a tampered cache file) still shows
/// its text and attachments: a mark only adds notes or removes actions. An
/// envelope is never hidden by `encrypted_too_large`.
#[test]
fn forged_marks_still_show_the_content() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let mut m = msg("R1-f", "R1", 1_000, "u2");
    m.attachments = Some(vec![MessageAttachment {
        title: Some("kept card".into()),
        text: Some("kept text".into()),
        ..Default::default()
    }]);
    m.reactions = Some(
        [(
            ":x:".to_owned(),
            rocketchat::models::Reaction {
                usernames: vec!["a".into(), "b".into(), "c".into()],
                names: None,
            },
        )]
        .into(),
    );
    let mut e2e = msg("R1-e", "R1", 2_000, "u2");
    e2e.t = Some("e2e".into());
    e2e.msg.clear();
    e2e.content = Some(
        json!({"algorithm": "rc.v2.aes-sha2", "kid": "k", "iv": "aXY=", "ciphertext": "Y2lwaGVy"}),
    );
    db.write(Batch {
        timelines: vec![timeline("R1", vec![m.clone(), e2e.clone()])],
        ..Default::default()
    })
    .unwrap();
    let mut forged = serde_json::to_value(stored_marks()).unwrap();
    forged["cutAttachments"] = json!([0, 7]);
    // Below the three listed reactors: it would lower the shown count.
    forged["reactionTotals"] = json!({":x:": 1});
    let set = |id: &str| {
        db.conn_ref()
            .execute(
                "UPDATE messages SET json = json_set(json, '$._rustketBounded', json(?1)) WHERE id = ?2",
                rusqlite::params![forged.to_string(), id],
            )
            .unwrap();
    };
    set("R1-f");
    set("R1-e");
    let t = db.load_timeline(&TimelineKey::room("R1")).unwrap().unwrap();
    let (f, e) = (&t.messages[0], &t.messages[1]);
    assert_eq!(f.msg, m.msg);
    assert_eq!(f.attachments, m.attachments);
    // Read, fitted to the row: the index past its attachments and the
    // total below its listed reactors are dropped.
    assert_eq!(f.bounded.text_cut, Some(5_000_000));
    assert_eq!(f.bounded.cut_attachments, vec![0]);
    assert!(f.bounded.reaction_totals.is_empty());
    assert_eq!(crate::own_state::reaction_count(f, ":x:"), 3);
    assert_eq!(e.content, e2e.content);
    assert!(e.bounded.encrypted_too_large);
    assert!(!crate::e2e::shown::is_stub(e));
}

/// What the user typed is never cut on its way through the cache
/// (`OUTBOX` keeps `msg` up to 16 MiB), unsent or scheduled.
#[test]
fn the_outbox_keeps_a_long_unsent_text() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let text = "ж".repeat(1 << 20); // 2 MiB of UTF-8
    let mut unsent = msg("o1", "R1", 5, "u1");
    unsent.msg.clone_from(&text);
    let mut later = msg("o2", "R1", 6, "u1");
    later.msg.clone_from(&text);
    let entries = vec![
        OutboxEntry {
            message: unsent,
            queued: true,
            maybe_sent: false,
            error: None,
            send_at: None,
            scheduled: false,
            reactions: Vec::new(),
        },
        OutboxEntry {
            message: later,
            queued: false,
            maybe_sent: false,
            error: None,
            send_at: Some(10_000),
            scheduled: false,
            reactions: Vec::new(),
        },
    ];
    db.write(Batch {
        outbox: Some(entries.clone()),
        ..Default::default()
    })
    .unwrap();
    drop(db);
    let db = open(tmp.path(), "u1");
    let back = db.load_outbox().unwrap();
    assert_eq!(back.len(), 2);
    for e in &back {
        assert_eq!(e.message.msg.len(), text.len());
        assert_eq!(e.message.bounded.text_cut, None);
    }
    assert_eq!(back, entries);
}

/// A stored row the gate refuses (an id over 255 bytes) is skipped; the
/// others are read.
#[test]
fn refused_rows_are_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    db.write(Batch {
        timelines: vec![timeline("R1", messages("R1", 3))],
        ..Default::default()
    })
    .unwrap();
    db.conn_ref()
        .execute(
            "UPDATE messages SET json = json_set(json, '$.tmid', ?1) WHERE id = 'R1-m001'",
            ["t".repeat(300)],
        )
        .unwrap();
    let t = db.load_timeline(&TimelineKey::room("R1")).unwrap().unwrap();
    let ids: Vec<&str> = t.messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["R1-m000", "R1-m002"]);
}

/// The marks a decrypted payload brought describe plaintext: the stored
/// form of a processed message keeps only those of the server's own lists.
#[test]
fn payload_marks_never_reach_the_file() {
    let mut m = decrypted("e1", "R1", "secret");
    m.bounded = stored_marks();
    m.bounded.reaction_totals.insert(":a:".into(), 12_000);
    let stored = sanitize::message(&m).unwrap();
    assert_eq!(
        stored.bounded,
        rocketchat::bound::MessageMarks {
            more_reactions: 2,
            reaction_totals: [(":a:".to_owned(), 12_000)].into(),
            replies_total: Some(30_000),
            starred_total: Some(40_000),
            encrypted_too_large: true,
            ..Default::default()
        }
    );
    // An unprocessed message keeps its marks as they are.
    let mut raw = msg("p", "R1", 1, "u1");
    raw.bounded = stored_marks();
    assert_eq!(sanitize::message(&raw).unwrap().bounded, stored_marks());
}

/// The marks of a room (with its last message's), a subscription and `me`
/// survive a restart: `load_state` reads them back through `from_cache`.
#[test]
fn load_state_keeps_room_marks() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let room: Room = serde_json::from_value(json!({
        "_id": "R1", "t": "c", "name": "general",
        "topic": "t".repeat(70_000),
        "fname": "f".repeat(400),
        "lastMessage": {"_id": "L1", "rid": "R1", "ts": {"$date": 1_000},
            "msg": "y".repeat(5_000), "u": {"_id": "u2", "username": "u2"}},
    }))
    .unwrap();
    assert!(room.bounded.topic_cut && room.bounded.fname_cut);
    let last_cut = room.last_message.as_ref().unwrap().bounded.text_cut;
    assert!(last_cut.is_some());
    let sub: Subscription = serde_json::from_value(json!({
        "_id": "S1", "rid": "R1", "t": "c", "name": "general",
        "fname": "f".repeat(400),
    }))
    .unwrap();
    assert!(sub.bounded.fname_cut);
    let me: User = serde_json::from_value(json!({
        "_id": "u1", "username": "me", "name": "n".repeat(400),
        "nickname": "k".repeat(400),
    }))
    .unwrap();
    assert!(me.bounded.name_cut && me.bounded.nickname_cut);
    db.write(Batch {
        me: Some(me.clone()),
        rooms: vec![("R1".into(), Some(sub.clone()), Some(room.clone()))],
        ..Default::default()
    })
    .unwrap();
    drop(db);
    let db = open(tmp.path(), "u1");
    let state = db.load_state().unwrap();
    assert_eq!(state.rooms, vec![room]);
    assert_eq!(
        state.rooms[0]
            .last_message
            .as_ref()
            .unwrap()
            .bounded
            .text_cut,
        last_cut
    );
    assert_eq!(state.subscriptions, vec![sub]);
    assert_eq!(state.me, Some(me));
}

/// A stored row whose marks were forged (a tampered cache file) only locks:
/// the text stays whole.
#[test]
fn forged_room_marks_only_lock_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let mut room = room("R1", "general", RoomType::Channel);
    room.topic = Some("a short topic".into());
    room.bounded.topic_cut = true;
    db.write(Batch {
        rooms: vec![("R1".into(), None, Some(room))],
        ..Default::default()
    })
    .unwrap();
    drop(db);
    let state = open(tmp.path(), "u1").load_state().unwrap();
    assert_eq!(state.rooms[0].topic.as_deref(), Some("a short topic"));
    assert!(state.rooms[0].bounded.topic_cut);
}

/// Rows of an ordinary workspace read back as written, with no marks.
#[test]
fn ordinary_state_reads_back_without_marks() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let state = fixture_state();
    db.write(Batch {
        full: Some(Box::new(state.clone())),
        ..Default::default()
    })
    .unwrap();
    drop(db);
    let back = open(tmp.path(), "u1").load_state().unwrap();
    let me = back.me.unwrap();
    assert!(rocketchat::bound::Marks::is_empty(&me.bounded));
    assert_eq!(me, sanitize::user(state.me.as_ref().unwrap()));
    assert_eq!(back.rooms.len(), state.rooms.len());
    assert_eq!(back.subscriptions.len(), state.subscriptions.len());
    assert!(
        back.rooms
            .iter()
            .all(|r| rocketchat::bound::Marks::is_empty(&r.bounded))
    );
    assert!(
        back.subscriptions
            .iter()
            .all(|s| rocketchat::bound::Marks::is_empty(&s.bounded))
    );
}

/// Forged `customFieldsDropped` marks on both cache rows of the user's own
/// solo private group do not hide it at a start from the cache: a mark never
/// hides a room the account did not bind.
#[test]
fn forged_dropped_marks_do_not_hide_a_room() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let mut s = sub("N", "notes", RoomType::Private);
    s.u.id = "u1".into();
    s.roles = Some(vec!["owner".into()]);
    s.bounded.custom_fields_dropped = true;
    let mut r = crate::test_util::service_room(&s, "u1", 1);
    r.bounded.custom_fields_dropped = true;
    db.write(Batch {
        me: Some(me("u1", "alice")),
        rooms: vec![("N".into(), Some(s), Some(r))],
        ..Default::default()
    })
    .unwrap();
    drop(db);
    let state = open(tmp.path(), "u1").load_state().unwrap();
    assert!(state.rooms[0].bounded.custom_fields_dropped);
    assert!(state.subscriptions[0].bounded.custom_fields_dropped);
    let mut ws = Workspace::new();
    assert!(ws.apply_cached(state));
    assert!(!ws.is_service_room("N"));
    assert!(!ws.service_data_unreadable());
    assert!(ws.service_rooms().is_empty());
}

// ===== rows read within the stored weight cap (commit 8) =====

/// `[{}, …]` of `n` empty objects, as JSON text.
fn empty_objects(n: usize) -> String {
    let mut s = String::with_capacity(3 * n + 2);
    s.push('[');
    for i in 0..n {
        if i > 0 {
            s.push(',');
        }
        s.push_str("{}");
    }
    s.push(']');
    s
}

/// Adds an unknown key `"pad"` of `n` empty objects to column `col` of the
/// rows of `table` that `cond` selects.
fn pad(db: &CacheDb, table: &str, col: &str, cond: &str, n: usize) {
    let changed = db
        .conn_ref()
        .execute(
            &format!("UPDATE {table} SET {col} = json_set({col}, '$.pad', json(?1)) WHERE {cond}"),
            [empty_objects(n)],
        )
        .unwrap();
    assert_eq!(changed, 1, "{table} {cond}");
}

/// The most empty objects `pad` can add to that row while its raw weight
/// stays within `MAX_STORED_WEIGHT`.
fn pad_within(db: &CacheDb, table: &str, col: &str, cond: &str) -> usize {
    use rocketchat::bound::{MAX_STORED_WEIGHT, Stored, VALUE_COST, read_stored};
    let json: String = db
        .conn_ref()
        .query_row(
            &format!("SELECT {col} FROM {table} WHERE {cond}"),
            [],
            |r| r.get(0),
        )
        .unwrap();
    let Stored::Kept(_, w) = read_stored(&json).unwrap() else {
        panic!("the row is over the cap");
    };
    let room = MAX_STORED_WEIGHT - w - "pad".len() as u64 - VALUE_COST as u64;
    (room / VALUE_COST as u64) as usize
}

/// A cache with a row of every gated kind: a room timeline of three
/// messages (one word each), a thread timeline with its parent, rooms `A`
/// and `B` with their subscriptions, `me`, two sidebar thread parents, two
/// Later messages (starred by `u1`) with their rooms' scans, two outbox
/// rows and two scheduled messages.
fn every_gated_kind(dir: &Path) -> CacheDb {
    let mut db = open(dir, "u1");
    let mut msgs = messages("A", 3);
    for (m, word) in msgs.iter_mut().zip(["plum", "kumquat", "plum"]) {
        m.msg = format!("{word} {}", m.id);
    }
    let star = |id: &str, rid: &str| {
        let mut m = msg(id, rid, 1000, "u2");
        m.starred = Some(vec![rocketchat::models::IdRef { id: "u1".into() }]);
        m
    };
    let entry = |id: &str| OutboxEntry {
        message: msg(id, "A", 3000, "u1"),
        queued: true,
        maybe_sent: false,
        error: None,
        send_at: None,
        scheduled: false,
        reactions: Vec::new(),
    };
    db.write(Batch {
        full: Some(Box::new(CachedState {
            me: Some(me("u1", "alice")),
            subscriptions: vec![
                sub("A", "a", RoomType::Channel),
                sub("B", "b", RoomType::Channel),
            ],
            rooms: vec![
                room("A", "a", RoomType::Channel),
                room("B", "b", RoomType::Channel),
            ],
            ..Default::default()
        })),
        threads: Some(CachedThreads {
            parents: vec![
                thread_parent("t1", "A", 4000),
                thread_parent("t2", "A", 3000),
            ],
            ..Default::default()
        }),
        later: Some(CachedLater {
            messages: vec![star("s1", "A"), star("s2", "B")],
            scans: ["A", "B"]
                .map(|rid| CachedLaterScan {
                    rid: rid.into(),
                    scanned_at: Some(ts(5000)),
                    scanned_lm: Some(ts(900)),
                })
                .into(),
            ..Default::default()
        }),
        timelines: vec![
            timeline("A", msgs),
            CachedTimeline {
                key: TimelineKey::thread("A", "P"),
                parent: Some(thread_parent("P", "A", 2000)),
                messages: vec![msg("r1", "A", 2100, "u2")],
            },
        ],
        outbox: Some(vec![
            entry("o1"),
            entry("o2"),
            OutboxEntry {
                send_at: Some(9000),
                ..entry("q1")
            },
            OutboxEntry {
                send_at: Some(9500),
                ..entry("q2")
            },
        ]),
        ..Default::default()
    })
    .unwrap();
    db
}

/// Every row `pad` changes in [`oversized_rows_are_skipped_on_every_read`]
/// and [`rows_under_the_read_cap_still_read`]: table, column, condition.
const PADDED: [(&str, &str, &str); 10] = [
    ("messages", "json", "id = 'A-m001'"),
    ("timelines", "parent", "tmid = 'P'"),
    ("docs", "json", "kind = 'room' AND id = 'A'"),
    ("docs", "json", "kind = 'sub' AND id = 'B'"),
    ("docs", "json", "kind = 'me'"),
    ("docs", "json", "kind = 'thread_parent' AND id = 't1'"),
    ("docs", "json", "kind = 'later_msg' AND id = 's1'"),
    ("outbox", "json", "id = 'o1'"),
    ("scheduled", "json", "id = 'q1'"),
    ("messages", "json", "id = 'r1'"),
];

fn search_ids(db: &CacheDb, word: &str) -> Vec<String> {
    use crate::search::{LocalMatcher, MatchCtx, SearchQuery};
    let ctx = MatchCtx {
        user_id: "u1".into(),
        username: "u1".into(),
        offset: chrono::FixedOffset::east_opt(0).unwrap(),
    };
    let m = LocalMatcher::new(&SearchQuery::parse(word), &ctx).unwrap();
    let mut ids: Vec<String> = db
        .search(&m, None, 50, &|| false)
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    ids.sort();
    ids
}

/// A row whose raw weight passes `MAX_STORED_WEIGHT` (an unknown key of
/// `MAX_STORED_WEIGHT / 256 + 1` empty objects, about 1.5 MB of JSON) is
/// skipped by every read of its kind, and the other rows still read: a
/// timeline message, a thread's parent, a room, a subscription, `me`, a
/// sidebar thread parent, a Later message, an outbox row, a scheduled
/// message, and a search hit.
#[test]
fn oversized_rows_are_skipped_on_every_read() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = every_gated_kind(tmp.path());
    assert_eq!(search_ids(&db, "kumquat"), ["A-m001"]);
    let n = (rocketchat::bound::MAX_STORED_WEIGHT / 256 + 1) as usize;
    for (table, col, cond) in PADDED {
        pad(&db, table, col, cond, n);
    }
    let t = db.load_timeline(&TimelineKey::room("A")).unwrap().unwrap();
    let ids: Vec<&str> = t.messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["A-m000", "A-m002"]);
    let t = db
        .load_timeline(&TimelineKey::thread("A", "P"))
        .unwrap()
        .unwrap();
    assert!(t.parent.is_none() && t.messages.is_empty());
    let s = db.load_state().unwrap();
    assert!(s.me.is_none());
    let ids = |v: Vec<&str>| v.join(",");
    assert_eq!(ids(s.rooms.iter().map(|r| r.id.as_str()).collect()), "B");
    assert_eq!(
        ids(s.subscriptions.iter().map(|x| x.rid.as_str()).collect()),
        "A"
    );
    assert_eq!(
        ids(s.threads.parents.iter().map(|m| m.id.as_str()).collect()),
        "t2"
    );
    assert_eq!(
        ids(s.later.messages.iter().map(|m| m.id.as_str()).collect()),
        "s2"
    );
    let outbox = db.load_outbox().unwrap();
    assert_eq!(
        ids(outbox.iter().map(|e| e.message.id.as_str()).collect()),
        "o2,q2"
    );
    assert!(search_ids(&db, "kumquat").is_empty());
    assert_eq!(search_ids(&db, "plum"), ["A-m000", "A-m002"]);
}

/// The same rows padded to just within `MAX_STORED_WEIGHT` (about 1.5 MB of
/// JSON each) still read, every record as it was written (the gate drops
/// the unknown key).
#[test]
fn rows_under_the_read_cap_still_read() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = every_gated_kind(tmp.path());
    let before = (
        db.load_timeline(&TimelineKey::room("A")).unwrap(),
        db.load_timeline(&TimelineKey::thread("A", "P")).unwrap(),
        db.load_state().unwrap(),
        db.load_outbox().unwrap(),
    );
    for (table, col, cond) in PADDED {
        let n = pad_within(&db, table, col, cond);
        assert!(n > 500_000, "{n}");
        pad(&db, table, col, cond, n);
    }
    let after = (
        db.load_timeline(&TimelineKey::room("A")).unwrap(),
        db.load_timeline(&TimelineKey::thread("A", "P")).unwrap(),
        db.load_state().unwrap(),
        db.load_outbox().unwrap(),
    );
    assert_eq!(after.0, before.0);
    assert_eq!(after.1, before.1);
    assert_eq!(after.2, before.2);
    assert_eq!(after.3, before.3);
    assert_eq!(after.2.later.scans.len(), 2);
    assert!(after.2.later.scans.iter().all(|s| s.scanned_at.is_some()));
    assert_eq!(search_ids(&db, "kumquat"), ["A-m001"]);
}

/// The Later entry of a message whose cached row is skipped at a restart is
/// not an orphan: its room's scan comes back without a time (the room is
/// scanned again), other rooms keep theirs. A skipped row whose room cannot
/// be read leaves no scan with a time. Once a full Later write has replaced
/// the rows, the scans keep their times again (no rescan at every start).
#[test]
fn a_later_message_skipped_at_a_restart_is_no_orphan() {
    use crate::later::{LaterBlob, LaterEdit, LaterStatus};
    let tmp = tempfile::tempdir().unwrap();
    let db = every_gated_kind(tmp.path());
    let n = (rocketchat::bound::MAX_STORED_WEIGHT / 256 + 1) as usize;
    pad(&db, "docs", "json", "kind = 'later_msg' AND id = 's1'", n);
    let restart = |state: CachedState| {
        let mut ws = Workspace::new();
        ws.apply_me(me("u1", "alice"));
        ws.set_later_tracking(true);
        let mut overlay = LaterBlob::default();
        for (rid, mid) in [("A", "s1"), ("B", "s2")] {
            let done = LaterEdit::Status {
                rid: rid.into(),
                mid: mid.into(),
                ts_ms: None,
                status: LaterStatus::Done,
            };
            overlay
                .edit(&LaterBlob::default(), &done, 1000, "dev")
                .unwrap();
        }
        ws.set_later_overlay(overlay);
        assert!(ws.apply_cached(state));
        ws
    };
    let scanned = |ws: &Workspace, rid: &str| ws.starred_scan(rid).and_then(|s| s.scanned_at);
    let ws = restart(db.load_state().unwrap());
    assert!(ws.later_orphans().is_empty(), "{:?}", ws.later_orphans());
    assert!(scanned(&ws, "A").is_none(), "A is scanned again");
    assert_eq!(scanned(&ws, "B"), Some(ts(5000)));
    assert!(ws.later_index().is_starred("s2"));

    // A skipped row without a readable room: no scan keeps its time.
    db.conn_ref()
        .execute(
            "UPDATE docs SET json = json_set(json, '$.rid', ?1) WHERE kind = 'later_msg' AND id = 's2'",
            ["r".repeat(300)],
        )
        .unwrap();
    let ws = restart(db.load_state().unwrap());
    assert!(ws.later_orphans().is_empty(), "{:?}", ws.later_orphans());
    assert!(scanned(&ws, "A").is_none() && scanned(&ws, "B").is_none());

    // The first full Later write online replaces the skipped rows.
    let mut db = db;
    let mut s2 = msg("s2", "B", 1000, "u2");
    s2.starred = Some(vec![rocketchat::models::IdRef { id: "u1".into() }]);
    db.write(Batch {
        later: Some(CachedLater {
            messages: vec![s2],
            scans: ["A", "B"]
                .map(|rid| CachedLaterScan {
                    rid: rid.into(),
                    scanned_at: Some(ts(6000)),
                    scanned_lm: Some(ts(900)),
                })
                .into(),
            ..Default::default()
        }),
        ..Default::default()
    })
    .unwrap();
    let ws = restart(db.load_state().unwrap());
    assert_eq!(scanned(&ws, "A"), Some(ts(6000)));
    assert_eq!(scanned(&ws, "B"), Some(ts(6000)));
}

/// A skipped `me` row restores no Later scan: no message reads as starred
/// without the own user, so a scan kept would make its room's Later
/// entries orphans. The rooms are scanned again.
#[test]
fn a_skipped_me_row_restores_no_later_scan() {
    use crate::later::{LaterBlob, LaterEdit, LaterStatus};
    let tmp = tempfile::tempdir().unwrap();
    let db = every_gated_kind(tmp.path());
    let n = (rocketchat::bound::MAX_STORED_WEIGHT / 256 + 1) as usize;
    pad(&db, "docs", "json", "kind = 'me'", n);
    let state = db.load_state().unwrap();
    assert!(state.me.is_none());
    assert!(state.later.scans.iter().all(|s| s.scanned_at.is_some()));
    let mut ws = Workspace::new();
    ws.set_later_tracking(true);
    let mut overlay = LaterBlob::default();
    let done = LaterEdit::Status {
        rid: "A".into(),
        mid: "s1".into(),
        ts_ms: None,
        status: LaterStatus::Done,
    };
    overlay
        .edit(&LaterBlob::default(), &done, 1000, "dev")
        .unwrap();
    ws.set_later_overlay(overlay);
    assert!(ws.apply_cached(state));
    assert!(ws.later_orphans().is_empty(), "{:?}", ws.later_orphans());
    assert!(ws.starred_scan("A").is_none());
    // With the own user the scans come back as before.
    let mut ws = Workspace::new();
    ws.apply_me(me("u1", "alice"));
    ws.set_later_tracking(true);
    assert!(ws.apply_cached(db.load_state().unwrap()));
    assert!(ws.starred_scan("A").and_then(|s| s.scanned_at).is_some());
}

/// Peak resident memory (`VmHWM`) and current (`VmRSS`) of this process, in
/// bytes (Linux only; 0 elsewhere).
fn rss() -> (u64, u64) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = |key: &str| {
        status
            .lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0)
            * 1024
    };
    (kb("VmHWM:"), kb("VmRSS:"))
}

/// Commit 8's measurements M1 and M2 (`RUSTKET_M_CASE`: `m1`, `m2a`,
/// `m2b`; `RUSTKET_M_DIR`: the cache's directory): `m1` times ordinary
/// cached reads; `m2a-write` and `m2b-write` write a cache with one old
/// oversized row, and `m2a` and `m2b`, run as another process, give the
/// peak memory of reading it over the baseline after opening the cache.
/// Run in a release build.
#[test]
#[ignore]
fn probe_m1_m2_stored_reads() {
    let case = std::env::var("RUSTKET_M_CASE").unwrap_or_default();
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::env::var("RUSTKET_M_DIR")
        .ok()
        .filter(|d| !d.is_empty())
        .map_or_else(|| tmp.path().to_owned(), std::path::PathBuf::from);
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let measure = |what: &str, read: &mut dyn FnMut() -> usize| {
        std::fs::write("/proc/self/clear_refs", "5").unwrap();
        let (_, base) = rss();
        let at = std::time::Instant::now();
        let kept = read();
        let took = at.elapsed().as_secs_f64() * 1e3;
        let (peak, _) = rss();
        println!(
            "{what}: kept {kept}, {took:.1} ms, baseline {} MB, peak over baseline {} MB",
            base / 1_000_000,
            peak.saturating_sub(base) / 1_000_000
        );
    };
    match case.as_str() {
        "m1" | "m2a-write" | "m2b-write" => {}
        "m2a" => {
            let mut db = open(&dir, "u1");
            measure("M2a load_timeline", &mut || {
                db.load_timeline(&TimelineKey::room("A"))
                    .unwrap()
                    .unwrap()
                    .messages
                    .len()
            });
            return;
        }
        "m2b" => {
            let db = open(&dir, "u1");
            measure("M2b load_state", &mut || {
                db.load_state().unwrap().subscriptions.len()
            });
            return;
        }
        _ => {
            println!("set RUSTKET_M_CASE to m1, m2a-write, m2a, m2b-write or m2b");
            return;
        }
    }
    let mut db = open(&dir, "u1");
    let history: Vec<Message> =
        serde_json::from_value(fixture("channels_history.json")["messages"].clone()).unwrap();
    let rooms: UpdatedSince<Room> = serde_json::from_value(fixture("rooms_get.json")).unwrap();
    let subs: UpdatedSince<Subscription> =
        serde_json::from_value(fixture("subscriptions_get.json")).unwrap();
    let msgs: Vec<Message> = (0..100)
        .map(|i| {
            let mut m = history[i % history.len()].clone();
            m.id = format!("m{i:03}");
            m.rid = "A".into();
            m.ts = Some(ts(1_000_000 + i as i64));
            m
        })
        .collect();
    let rooms: Vec<Room> = (0..500)
        .map(|i| {
            let mut r = rooms.update[i % rooms.update.len()].clone();
            r.id = format!("R{i:03}");
            r
        })
        .collect();
    let subs: Vec<Subscription> = (0..500)
        .map(|i| {
            let mut s = subs.update[i % subs.update.len()].clone();
            s.id = format!("S{i:03}");
            s.rid = format!("R{i:03}");
            s
        })
        .collect();
    db.write(Batch {
        full: Some(Box::new(CachedState {
            me: Some(serde_json::from_value(fixture("me.json")).unwrap()),
            rooms,
            subscriptions: subs,
            ..Default::default()
        })),
        timelines: vec![timeline("A", msgs)],
        ..Default::default()
    })
    .unwrap();
    match case.as_str() {
        "m1" => {
            let key = TimelineKey::room("A");
            let mut t = Vec::new();
            for _ in 0..300 {
                let at = std::time::Instant::now();
                let tl = db.load_timeline(&key).unwrap().unwrap();
                t.push(at.elapsed().as_secs_f64() * 1e3);
                assert_eq!(tl.messages.len(), 100);
            }
            let mut s = Vec::new();
            for _ in 0..60 {
                let at = std::time::Instant::now();
                let st = db.load_state().unwrap();
                s.push(at.elapsed().as_secs_f64() * 1e3);
                assert_eq!((st.rooms.len(), st.subscriptions.len()), (500, 500));
            }
            println!(
                "M1: load_timeline of 100 rows {:.3} ms, load_state of 500 rooms, 500 subscriptions and me {:.3} ms (medians)",
                median(t),
                median(s)
            );
        }
        "m2a-write" => {
            // One old timeline row of 16 MiB of tiny objects (a DDP frame's worth).
            pad(&db, "messages", "json", "id = 'm050'", (16 << 20) / 3);
            let bytes: i64 = db
                .conn_ref()
                .query_row(
                    "SELECT length(json) FROM messages WHERE id = 'm050'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            println!("M2a row: {bytes} bytes");
        }
        _ => {
            // A subscription row of 1M small `oldRoomKeys` (about 52.9 MB).
            let key = r#"{"e2eKeyId":"abc","ts":{"$date":1},"E2EKey":"x"}"#;
            let n = 1_000_000;
            let mut list = String::with_capacity(n * (key.len() + 1) + 2);
            list.push('[');
            for i in 0..n {
                if i > 0 {
                    list.push(',');
                }
                list.push_str(key);
            }
            list.push(']');
            let changed = db
                .conn_ref()
                .execute(
                    "UPDATE docs SET json = json_set(json, '$.oldRoomKeys', json(?1)) WHERE kind = 'sub' AND id = 'R000'",
                    [list],
                )
                .unwrap();
            assert_eq!(changed, 1);
            let bytes: i64 = db
                .conn_ref()
                .query_row(
                    "SELECT length(json) FROM docs WHERE kind = 'sub' AND id = 'R000'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            println!("M2b row: {bytes} bytes");
        }
    }
}

fn service_copy(owner: &str, pad: usize) -> rocketchat::models::ServiceFields {
    let mut f = rocketchat::models::ServiceFields::new(owner);
    f.set(
        rocketchat::models::FLAGS_KEY,
        json!({ "rooms": { "A": { "c": "red", "t": 5 } }, "pad": "x".repeat(pad) }),
    );
    f
}

fn stored_copies(db: &CacheDb) -> Option<String> {
    use rusqlite::OptionalExtension;
    db.conn_ref()
        .query_row(
            "SELECT value FROM meta WHERE key = 'service_copies'",
            [],
            |r| r.get(0),
        )
        .optional()
        .unwrap()
}

/// The service copies come back as written (a full snapshot leaves them
/// alone; a subscription the gate made unreadable comes back unreadable).
/// A list past [`MAX_SERVICE_COPIES_BYTES`] is not written and deletes the
/// older row; a stored row past it, one that does not parse or is not a
/// list is skipped whole, an entry without a bounded rid or a marker
/// alone. An account change and "Clear" remove the row.
#[test]
fn service_copies_roundtrip_and_are_capped() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("srv");
    let mut db = open(&dir, "u1");
    let copies = vec![
        ("S1".to_owned(), service_copy("u1", 10)),
        ("S2".to_owned(), service_copy("u1", 20)),
    ];
    db.write(Batch {
        service_copies: Some(copies.clone()),
        ..Default::default()
    })
    .unwrap();
    db.write(Batch {
        full: Some(Box::new(fixture_state())),
        ..Default::default()
    })
    .unwrap();
    let mut unreadable = sub("S1", "rustket-sync-u1", RoomType::Private);
    unreadable.bounded.custom_fields_dropped = true;
    db.write(Batch {
        rooms: vec![("S1".into(), Some(unreadable), None)],
        ..Default::default()
    })
    .unwrap();
    let back = db.load_state().unwrap();
    assert_eq!(back.service_copies, copies);
    let s1 = back.subscriptions.iter().find(|s| s.rid == "S1").unwrap();
    assert!(s1.bounded.custom_fields_dropped && s1.custom_fields.is_none());

    // Two copies of 600 KiB: over the bound, not written, the older row gone.
    db.write(Batch {
        service_copies: Some(vec![
            ("S1".into(), service_copy("u1", 600 << 10)),
            ("S2".into(), service_copy("u1", 600 << 10)),
        ]),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(stored_copies(&db), None);
    assert!(db.load_state().unwrap().service_copies.is_empty());
    // Just within the bound: kept.
    let near = MAX_SERVICE_COPIES_BYTES - 300;
    db.write(Batch {
        service_copies: Some(vec![("S1".into(), service_copy("u1", near))]),
        ..Default::default()
    })
    .unwrap();
    let text = stored_copies(&db).unwrap();
    assert!(text.len() <= MAX_SERVICE_COPIES_BYTES && text.len() > near);
    assert_eq!(db.load_state().unwrap().service_copies.len(), 1);
    // None to keep: the row goes.
    db.write(Batch {
        service_copies: Some(Vec::new()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(stored_copies(&db), None);

    // Rows written by someone else.
    let put = |db: &CacheDb, text: &str| {
        db.conn_ref()
            .execute(
                "INSERT INTO meta (key, value) VALUES ('service_copies', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [text],
            )
            .unwrap();
    };
    let good = json!({ "rid": "S1", "customFields": service_copy("u1", 0).to_custom_fields() });
    let big = json!([good, { "rid": "S2", "customFields": {
        "rustketService": { "v": 1, "owner": "u1" }, "pad": "x".repeat(2 << 20)
    } }]);
    put(&db, &big.to_string());
    assert!(db.load_state().unwrap().service_copies.is_empty(), "2 MiB");
    put(&db, "[{\"rid\": \"S1\", ");
    assert!(db.load_state().unwrap().service_copies.is_empty(), "broken");
    put(&db, &json!({ "rid": "S1" }).to_string());
    assert!(
        db.load_state().unwrap().service_copies.is_empty(),
        "no list"
    );
    let mixed = json!([
        good,
        { "rid": "x".repeat(256), "customFields": service_copy("u1", 0).to_custom_fields() },
        { "rid": "", "customFields": service_copy("u1", 0).to_custom_fields() },
        { "rid": "S3", "customFields": { "rustketFlags": {} } },
        { "rid": "S4" },
        { "rid": 5, "customFields": service_copy("u1", 0).to_custom_fields() },
        "S5",
    ]);
    put(&db, &mixed.to_string());
    let back = db.load_state().unwrap().service_copies;
    assert_eq!(back, [("S1".to_owned(), service_copy("u1", 0))]);

    // "Clear", and another account, remove it.
    db.clear().unwrap();
    assert_eq!(stored_copies(&db), None);
    put(&db, &json!([good]).to_string());
    drop(db);
    let db = open(&dir, "u2");
    assert_eq!(stored_copies(&db), None);
}

fn draft(rid: &str, tmid: Option<&str>, text: &str) -> CachedDraft {
    CachedDraft {
        rid: rid.into(),
        tmid: tmid.map(str::to_owned),
        text: text.into(),
    }
}

fn write_drafts(db: &mut CacheDb, list: &[CachedDraft]) {
    db.write(Batch {
        drafts: Some(list.to_vec()),
        ..Default::default()
    })
    .unwrap();
}

/// Drafts come back for their account only, a room's and its threads' apart;
/// a write replaces the set, "Clear" keeps it.
#[test]
fn drafts_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let all = [
        draft("R1", None, "room"),
        draft("R1", Some("T1"), "in a thread"),
        draft("R2", None, "line one\nline two \u{1F980}"),
    ];
    write_drafts(&mut db, &all);
    drop(db);
    let mut db = open(tmp.path(), "u1");
    assert_eq!(db.load_drafts().unwrap(), all);
    db.clear().unwrap();
    assert_eq!(db.load_drafts().unwrap(), all, "kept by Clear");
    let changed = [draft("R1", None, "room, longer")];
    write_drafts(&mut db, &changed);
    assert_eq!(db.load_drafts().unwrap(), changed);
    // A write of something else leaves them alone.
    db.write(Batch {
        full: Some(Box::new(fixture_state())),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(db.load_drafts().unwrap(), changed);
    drop(db);
    let (db, report) = CacheDb::open(tmp.path(), "u2").unwrap();
    assert!(report.user_changed);
    assert!(db.load_drafts().unwrap().is_empty());
    assert_not_on_disk(tmp.path(), "room, longer", "another account");
}

/// A database of an older version gets the table without a new schema
/// version, and drafts it left there of another account go.
#[test]
fn the_drafts_table_needs_no_schema_bump() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    write_drafts(&mut db, &[draft("R1", None, "OFTHEFIRSTUSER")]);
    let v: i64 = db
        .conn_ref()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, 2, "an older Rustket still opens the cache");
    drop(db);
    // An older version does not know the table when it switches the account.
    let conn = Connection::open(tmp.path().join(FILE_NAME)).unwrap();
    conn.execute_batch("UPDATE meta SET value = 'u2' WHERE key = 'user_id';")
        .unwrap();
    drop(conn);
    let (db, report) = CacheDb::open(tmp.path(), "u2").unwrap();
    assert!(!report.user_changed);
    assert!(db.load_drafts().unwrap().is_empty());
    assert_not_on_disk(tmp.path(), "OFTHEFIRSTUSER", "opened for the second user");
    db.conn_ref().execute_batch("DROP TABLE drafts;").unwrap();
    drop(db);
    let db = open(tmp.path(), "u2");
    assert!(db.load_drafts().unwrap().is_empty());
}

/// Neither the database nor its journal holds a draft of a room stored as
/// encrypted, nor one that was removed by a scrubbing write.
#[test]
fn a_draft_of_an_encrypted_room_is_in_no_file() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    // One within a page and one over many.
    let long = "TYPEDINTHREAD ".repeat(2_000);
    let list = [
        draft("R1", None, "TYPEDINROOM"),
        draft("R1", Some("T"), &long),
    ];
    write_drafts(&mut db, &list);
    let mut r = room("R1", "r1", RoomType::Private);
    r.encrypted = Some(true);
    let rooms = vec![("R1".to_owned(), None, Some(r))];
    db.write(Batch {
        rooms,
        drafts: Some(Vec::new()),
        scrub: true,
        ..Default::default()
    })
    .unwrap();
    for needle in ["TYPEDINROOM", "TYPEDINTHREAD"] {
        assert_not_on_disk(tmp.path(), needle, "after the scrub");
    }
    // The storage's own check.
    write_drafts(&mut db, &list);
    for needle in ["TYPEDINROOM", "TYPEDINTHREAD"] {
        assert_not_on_disk(tmp.path(), needle, "a write around the rule");
    }
    assert!(db.load_drafts().unwrap().is_empty());
}

/// Rows over the bounds, whoever wrote them, are not read.
#[test]
fn oversized_draft_rows_are_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    write_drafts(&mut db, &[draft("R1", None, "ordinary")]);
    let insert = |rid: &str, tmid: &str, text: &str| {
        db.conn_ref()
            .execute(
                "INSERT INTO drafts (uid, rid, tmid, text) VALUES ('u1', ?1, ?2, ?3)",
                [rid, tmid, text],
            )
            .unwrap();
    };
    insert("R2", "", &"x".repeat(drafts::MAX_DRAFT_CHARS + 1));
    insert(&"r".repeat(256), "", "a long id");
    insert("R3", &"t".repeat(256), "a long id");
    insert("R4", "", "  ");
    db.conn_ref()
        .execute(
            "INSERT INTO drafts (uid, rid, tmid, text) VALUES ('u1', 'R5', '', x'ff')",
            [],
        )
        .unwrap();
    assert_eq!(db.load_drafts().unwrap(), [draft("R1", None, "ordinary")]);
    let full = "x".repeat(drafts::MAX_DRAFT_CHARS);
    for i in 0..40 {
        insert(&format!("F{i}"), "", &full);
    }
    let read = db.load_drafts().unwrap();
    assert_eq!(read.len(), 1 + drafts::MAX_DRAFTS_BYTES / full.len());
    assert_eq!(read[1].text, full);
}

/// A sent draft and its message are one write, also when batches wait
/// behind each other.
#[test]
fn a_coalesced_batch_keeps_the_newest_drafts() {
    let mut a = Batch {
        drafts: Some(vec![draft("R1", None, "hello")]),
        ..Default::default()
    };
    assert!(!a.is_empty());
    a.merge(Batch {
        drafts: Some(Vec::new()),
        outbox: Some(Vec::new()),
        scrub: true,
        ..Default::default()
    });
    a.merge(Batch::default());
    assert_eq!(a.drafts, Some(Vec::new()));
    assert!(a.outbox.is_some() && a.scrub);
}

#[test]
fn debug_of_a_draft_holds_no_text() {
    let out = format!("{:?}", draft("RIDVALUE", Some("TMIDVALUE"), "TYPED"));
    for s in ["RIDVALUE", "TMIDVALUE", "TYPED"] {
        assert!(!out.contains(s), "{out}");
    }
}

/// Another process reads while a scrubbing write takes a row away: the
/// journal is emptied by a later write.
#[test]
fn a_scrub_that_was_held_up_is_done_later() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    write_drafts(&mut db, &[draft("R1", None, "TYPEDWHILEPLAIN")]);
    let reader = Connection::open(tmp.path().join(FILE_NAME)).unwrap();
    reader
        .execute_batch("BEGIN; SELECT count(*) FROM drafts;")
        .unwrap();
    db.write(Batch {
        drafts: Some(Vec::new()),
        scrub: true,
        ..Default::default()
    })
    .unwrap();
    let left = |dir: &Path| {
        std::fs::read_dir(dir).unwrap().any(|f| {
            let bytes = std::fs::read(f.unwrap().path()).unwrap();
            bytes.windows(15).any(|w| w == b"TYPEDWHILEPLAIN")
        })
    };
    assert!(left(tmp.path()), "the reader holds it up");
    reader.execute_batch("COMMIT;").unwrap();
    write_drafts(&mut db, &[draft("R2", None, "other")]);
    assert!(!left(tmp.path()));
}

/// The app ended between a scrubbing write and the emptying of the journal:
/// the next start does it.
#[test]
fn a_scrub_the_end_cut_off_is_done_at_the_next_start() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    write_drafts(&mut db, &[draft("R1", None, "TYPEDWHILEPLAIN")]);
    db.write(Batch {
        scrub: true,
        ..Default::default()
    })
    .unwrap();
    let reader = Connection::open(tmp.path().join(FILE_NAME)).unwrap();
    reader
        .execute_batch("BEGIN; SELECT count(*) FROM drafts;")
        .unwrap();
    db.write(Batch {
        drafts: Some(Vec::new()),
        scrub: true,
        ..Default::default()
    })
    .unwrap();
    // The files as they stand then.
    let later = tempfile::tempdir().unwrap();
    for name in [FILE_NAME.to_owned(), format!("{FILE_NAME}-wal")] {
        std::fs::copy(tmp.path().join(&name), later.path().join(&name)).unwrap();
    }
    let holds = |name: &str| {
        let bytes = std::fs::read(later.path().join(name)).unwrap();
        bytes.windows(15).any(|w| w == b"TYPEDWHILEPLAIN")
    };
    assert!(holds(FILE_NAME), "cut off");
    let db = open(later.path(), "u1");
    assert!(db.load_drafts().unwrap().is_empty());
    assert_not_on_disk(later.path(), "TYPEDWHILEPLAIN", "the next start");
}

/// A stored key that is not text costs the drafts, not the messages.
#[test]
fn a_damaged_draft_row_does_not_stop_the_outbox() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    db.conn_ref()
        .execute(
            "INSERT INTO drafts (uid, rid, tmid, text) VALUES ('u1', x'ff', '', 'x')",
            [],
        )
        .unwrap();
    db.write(Batch {
        outbox: Some(vec![waiting("o1")]),
        drafts: Some(vec![draft("R1", None, "typed")]),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(db.load_outbox().unwrap().len(), 1);
    assert_eq!(db.load_drafts().unwrap(), [draft("R1", None, "typed")]);
}

fn waiting(id: &str) -> OutboxEntry {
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

/// "Clear" of a cache that is not open: what was not sent stays when the
/// account is known, else the directory goes.
#[test]
fn a_closed_cache_is_cleared_for_its_account() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("srv");
    clear_closed(&dir, Some("u1")).unwrap();
    assert!(!dir.exists(), "none is made");
    let mut db = open(&dir, "u1");
    db.write(Batch {
        full: Some(Box::new(fixture_state())),
        outbox: Some(vec![waiting("o1")]),
        drafts: Some(vec![draft("R1", None, "typed")]),
        ..Default::default()
    })
    .unwrap();
    drop(db);
    clear_closed(&dir, Some("u1")).unwrap();
    let db = open(&dir, "u1");
    assert!(db.load_state().unwrap().rooms.is_empty());
    assert_eq!(db.load_outbox().unwrap().len(), 1);
    assert_eq!(db.load_drafts().unwrap().len(), 1);
    drop(db);
    clear_closed(&dir, None).unwrap();
    assert!(!dir.exists());
}

/// "Clear" of a closed cache that somebody else writes to right now fails and
/// leaves what was not sent.
#[test]
fn a_closed_cache_in_use_is_not_deleted() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("srv");
    let mut db = open(&dir, "u1");
    db.write(Batch {
        outbox: Some(vec![waiting("o1")]),
        drafts: Some(vec![draft("R1", None, "typed")]),
        ..Default::default()
    })
    .unwrap();
    let other = Connection::open(dir.join(FILE_NAME)).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(clear_closed(&dir, Some("u1")).is_err());
    other.execute_batch("ROLLBACK").unwrap();
    assert_eq!(db.load_outbox().unwrap().len(), 1);
    assert_eq!(db.load_drafts().unwrap().len(), 1);
}

/// Every write waits for another process that writes, also one that carries
/// drafts alone and so begins with a read.
#[test]
fn a_write_of_drafts_waits_for_the_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = open(tmp.path(), "u1");
    let other = Connection::open(tmp.path().join(FILE_NAME)).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let ends = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        other.execute_batch("ROLLBACK").unwrap();
    });
    let written = db.write(Batch {
        drafts: Some(vec![draft("R1", None, "typed")]),
        ..Default::default()
    });
    ends.join().unwrap();
    written.unwrap();
    assert_eq!(db.load_drafts().unwrap().len(), 1);
}
