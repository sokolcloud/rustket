//! What was typed and not sent, over a restart, a crash, a late open of the
//! cache and a sign-out by the server.

use std::collections::BTreeMap;
use std::path::Path;

use iced::widget::text_editor::{Action, Edit};

use super::*;
use crate::room::composer::Message as Cm;
use crate::room::panel::{self, Kind};
use rustket_core::cache::CachedDraft;

const THREAD: Option<&str> = Some("t1");

fn stored(e: &Env) -> Vec<(String, Option<String>, String)> {
    let mut v: Vec<_> = e
        .db()
        .load_drafts()
        .unwrap()
        .into_iter()
        .map(|d| (d.rid, d.tmid, d.text))
        .collect();
    v.sort();
    v
}

/// The bytes of a file that the cache may be writing: on Windows a write locks
/// a part of its file for its time, and a read then fails.
fn read_unlocked(p: &Path) -> Vec<u8> {
    const LOCK_VIOLATION: i32 = 33;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match std::fs::read(p) {
            Err(e)
                if cfg!(windows)
                    && e.raw_os_error() == Some(LOCK_VIOLATION)
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            read => return read.unwrap(),
        }
    }
}

fn draft(rid: &str, tmid: Option<&str>, text: &str) -> CachedDraft {
    CachedDraft {
        rid: rid.into(),
        tmid: tmid.map(str::to_owned),
        text: text.into(),
    }
}

/// Drafts left on the disk by an earlier run, with the cached rooms.
fn earlier_drafts(dir: &std::path::Path, rids: &[&str], drafts: Vec<CachedDraft>) {
    earlier_run(dir, UID, cached_rooms(rids), Vec::new());
    let (mut db, _) = CacheDb::open(dir, UID).unwrap();
    db.write(Batch {
        drafts: Some(drafts),
        ..Default::default()
    })
    .unwrap();
}

impl Env {
    fn open_room(&mut self, rid: &str) {
        let sid = self.sid.clone();
        let _ = self.app.open_room(&sid, rid);
    }

    fn room_message(&mut self, rid: &str, m: crate::room::Message) {
        let (sid, epoch) = (self.sid.clone(), self.s().generation);
        let _ = self.app.update(Message::Room(sid, epoch, rid.into(), m));
    }

    fn open_thread(&mut self, rid: &str, tmid: &str) {
        self.ws().apply_message(parent(tmid, rid, 5));
        self.room_message(
            rid,
            crate::room::Message::Panel(panel::Message::Open(Kind::Thread(tmid.into()))),
        );
        let generation = self.s().rooms[rid].panel.generation();
        self.room_message(
            rid,
            crate::room::Message::Panel(panel::Message::Activate(generation)),
        );
    }

    fn compose(&mut self, rid: &str, thread: bool, m: Cm) {
        let r = self.sm().rooms.get_mut(rid).unwrap();
        r.composer.rested();
        r.panel.composers_rested();
        let m = if thread {
            let generation = self.s().rooms[rid].panel.generation();
            crate::room::Message::Panel(panel::Message::Body(
                generation,
                panel::BodyMsg::Thread(panel::thread::Msg::Composer(m)),
            ))
        } else {
            crate::room::Message::Composer(m)
        };
        self.room_message(rid, m);
    }

    fn paste(&mut self, rid: &str, thread: bool, text: &str) {
        let edit = Edit::Paste(Arc::new(text.to_owned()));
        self.compose(rid, thread, Cm::Editor(Action::Edit(edit)));
    }

    /// The policy no longer allows the server.
    fn stopped_by_the_policy(&mut self) {
        use rustket_core::policy::{RawValue, Snapshot, SourceId, Trust, resolve};
        let other = RawValue::List(vec![RawValue::String("other.example".into())]);
        let snap = Snapshot::new(SourceId::Test("admin".into()), Trust::Full)
            .with("AllowedServers", other);
        let policy = resolve(&[snap], &crate::policy::context());
        let _ = self.app.set_policy(Arc::new(policy));
        assert!(self.app.is_suspended(&self.sid));
        assert!(!self.s().cache.is_open());
    }

    /// The server switches the encryption of room `a`.
    fn encrypt(&mut self, on: bool, at: i64) {
        let r = Room {
            encrypted: Some(on),
            updated_at: RcDate::from_millis(at),
            ..room("a")
        };
        self.ws().apply_room(Change::Updated, r);
        let _ = self.app.update(Message::Noop);
    }

    /// The files of the cache that hold `needle`.
    pub(super) fn files_with(&self, needle: &str) -> Vec<PathBuf> {
        let files = std::fs::read_dir(&self.dir).unwrap();
        files
            .map(|f| f.unwrap().path())
            .filter(|p| {
                let bytes = read_unlocked(p);
                bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
            })
            .collect()
    }

    /// The server ends the session.
    fn signed_out_by_the_server(&mut self) {
        let (sid, epoch) = (self.sid.clone(), self.s().generation);
        let e = rocketchat::SessionEvent::LoggedOut {
            reason: "expired".into(),
        };
        let e = crate::session::ServerEvent::Event(Box::new(e));
        let _ = self.app.update(Message::Server(sid, epoch, e.into()));
    }

    fn login_reason(&self) -> String {
        let login = self.s().login.as_ref().expect("the login screen");
        login.reason.clone().unwrap_or_default()
    }
}

/// Quitting right after a key press: the pause that stores a draft has not
/// come, and the text of the room and of its open thread is kept all the
/// same. The next run shows them, each in its own field.
#[tokio::test(flavor = "multi_thread")]
async fn quitting_right_after_a_key_press_keeps_the_text() {
    let mut e = Env::new();
    e.open().await;
    load_initial(e.ws(), &["a", "b"]);
    e.open_room("a");
    e.open_thread("a", "t1");
    e.paste("a", false, "to the room");
    e.paste("a", true, "to the thread");
    assert_eq!(e.s().workspace.draft("a", None), None, "no pause yet");
    // The tray's and the menu's Quit, and an installed update.
    let _ = e.app.quit_now();
    let kept = vec![
        ("a".to_owned(), None, "to the room".to_owned()),
        (
            "a".to_owned(),
            Some("t1".to_owned()),
            "to the thread".to_owned(),
        ),
    ];
    assert_eq!(stored(&e), kept);

    let mut next = Env::new();
    earlier_drafts(&next.dir, &["a", "b"], e.db().load_drafts().unwrap());
    next.open().await;
    assert!(
        next.s().workspace.from_cache(),
        "the server has not answered"
    );
    next.open_room("a");
    next.open_thread("a", "t1");
    let (sid, dir) = (next.sid.clone(), next.dir.clone());
    let rv = &next.app.servers[&sid].rooms["a"];
    assert_eq!(rv.composer.text(), "to the room");
    next.paste("a", false, ", more");
    // The window's close button.
    let close = Message::CloseRequested(iced::window::Id::unique());
    let _ = next.app.update(close);
    assert!(stored(&next).iter().any(|d| d.2.contains(", more")));
    assert_eq!(
        CacheDb::open(&dir, UID)
            .unwrap()
            .0
            .load_drafts()
            .unwrap()
            .len(),
        2
    );
}

/// The initial load comes first and the cache second: the room is open with
/// an empty field, which then shows the stored draft and does not wipe it.
#[tokio::test(flavor = "multi_thread")]
async fn a_draft_that_arrives_after_its_room_opened_is_shown() {
    let mut e = Env::new();
    let dir = e.dir.clone();
    earlier_drafts(
        &dir,
        &["a", "b"],
        vec![draft("a", None, "room text"), draft("a", THREAD, "reply")],
    );
    load_initial(e.ws(), &["a", "b"]);
    e.open_room("a");
    e.open_thread("a", "t1");
    assert_eq!(e.s().rooms["a"].composer.text(), "");
    e.open().await;
    assert_eq!(e.s().rooms["a"].composer.text(), "room text");
    // Leaving the room stores what its fields hold.
    let _ = e.sm().close_rooms();
    assert_eq!(e.s().workspace.draft("a", None), Some("room text"));
    assert_eq!(e.s().workspace.draft("a", THREAD), Some("reply"));
    let _ = e.app.update(Message::Noop);
    e.flush();
    assert_eq!(stored(&e).len(), 2);
}

/// What was typed before the cache was open stays; so does a text being
/// edited, and the stored draft comes back after the edit.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_draft_does_not_replace_what_is_in_the_field() {
    let mut e = Env::new();
    let dir = e.dir.clone();
    earlier_drafts(&dir, &["a", "b"], vec![draft("a", None, "older")]);
    load_initial(e.ws(), &["a", "b"]);
    e.open_room("a");
    e.paste("a", false, "typed now");
    e.open().await;
    assert_eq!(e.s().rooms["a"].composer.text(), "typed now");
    assert_eq!(e.s().workspace.draft("a", None), Some("typed now"));
}

/// Sent: the draft goes in the very write that brings the message, so no
/// crash leaves both or neither.
#[tokio::test(flavor = "multi_thread")]
async fn a_sent_draft_and_its_message_are_one_write() {
    let mut e = Env::new();
    e.open().await;
    load_initial(e.ws(), &["a"]);
    e.ws().set_draft("a", None, "hello");
    let _ = e.app.update(Message::Noop);
    e.flush();
    assert_eq!(stored(&e).len(), 1);
    let m = e.ws().new_local_message("a", "hello", None, false);
    e.ws().take_draft("a", None);
    e.ws().add_pending(m);
    let s = e.sm();
    follow_outbox(s);
    let batch = changed_batch(s);
    assert_eq!(batch.outbox.as_ref().map(Vec::len), Some(1));
    assert_eq!(batch.drafts.as_deref(), Some(&[][..]));
}

/// The composer's own way: typed, paused, sent. Nothing comes back.
#[tokio::test(flavor = "multi_thread")]
async fn a_sent_text_does_not_come_back_as_a_draft() {
    let mut l = Live::new(&[]).await;
    l.compose(Cm::Editor(Action::Edit(Edit::Paste(Arc::new(
        "hello".into(),
    )))));
    l.until("the pause stores it", |l| {
        l.e.s().workspace.draft("a", None).is_some()
    })
    .await;
    l.update(Message::Noop);
    l.e.flush();
    assert_eq!(stored(&l.e).len(), 1);
    l.compose(Cm::Send);
    l.e.flush();
    assert!(stored(&l.e).is_empty());
    on_quit(&mut l.e.app);
    assert!(stored(&l.e).is_empty());
}

/// A room that turns encrypted while the app runs: no file holds the text.
#[tokio::test(flavor = "multi_thread")]
async fn the_draft_of_a_room_turned_encrypted_leaves_the_disk() {
    let mut e = Env::new();
    e.open().await;
    load_initial(e.ws(), &["a", "b"]);
    e.open_room("a");
    e.paste("a", false, "TYPEDINTHEROOM");
    on_quit(&mut e.app);
    assert_eq!(stored(&e).len(), 1);
    e.ws().apply_room(Change::Updated, encrypted_a());
    let _ = e.app.update(Message::Noop);
    e.paste("a", false, "ANDMORE");
    on_quit(&mut e.app);
    for needle in ["TYPEDINTHEROOM", "ANDMORE"] {
        assert!(e.files_with(needle).is_empty(), "{needle}");
    }
    assert!(e.s().cache.kept_drafts(&e.s().workspace).is_empty());
    assert!(
        e.s().workspace.draft("a", None).is_some(),
        "still in the field"
    );
}

/// Settings, Clear keeps the drafts, also those of rooms it made unknown.
#[tokio::test(flavor = "multi_thread")]
async fn clear_keeps_the_drafts_over_an_offline_start() {
    let mut e = Env::new();
    let dir = e.dir.clone();
    earlier_drafts(&dir, &["a"], vec![draft("a", None, "kept")]);
    CacheDb::open(&dir, UID).unwrap().0.clear().unwrap();
    e.open().await;
    assert!(e.s().workspace.room("a").is_none(), "no rooms are cached");
    let _ = e.app.update(Message::Noop);
    on_quit(&mut e.app);
    assert_eq!(stored(&e).len(), 1);
    load_initial(e.ws(), &["a"]);
    e.open_room("a");
    assert_eq!(e.s().rooms["a"].composer.text(), "kept");
    // Left while the app was closed: nothing is kept for it.
    let mut e = Env::new();
    earlier_drafts(&e.dir, &["a", "b"], vec![draft("a", None, "left")]);
    e.open().await;
    load_initial(e.ws(), &["b"]);
    let _ = e.app.update(Message::Noop);
    e.flush();
    assert!(stored(&e).is_empty());
}

/// A policy's suspension keeps them, the last key press included.
#[tokio::test(flavor = "multi_thread")]
async fn a_policy_close_keeps_the_drafts() {
    let mut e = Env::new();
    e.open().await;
    load_initial(e.ws(), &["a"]);
    e.open_room("a");
    e.paste("a", false, "typed");
    e.stopped_by_the_policy();
    let dir = e.dir.clone();
    wait_until("the close's batch is written", || {
        CacheDb::open(&dir, UID)
            .and_then(|(db, _)| db.load_drafts())
            .is_ok_and(|d| d.len() == 1)
    })
    .await;
}

/// The server ends the session: the login screen says what was deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_by_the_server_tells_what_was_lost() {
    let mut e = Env::new();
    e.open().await;
    load_initial(e.ws(), &["a", "b"]);
    for text in ["one", "two"] {
        let m = e.ws().new_local_message("b", text, None, false);
        e.ws().add_pending(m);
    }
    e.open_room("a");
    e.paste("a", false, "typed just now");
    // The drafts list does not show it.
    e.ws().set_draft("gone", None, "of a room that is gone");
    e.signed_out_by_the_server();
    let reason = e.login_reason();
    let list = format!(
        "{}{}{}",
        t!("scheduled.lost_messages", count = 2),
        t!("scheduled.lost_separator"),
        t!("scheduled.lost_drafts", count = 1)
    );
    assert!(reason.contains(&list), "{reason}");
    assert!(reason.starts_with(&*t!("app.session_expired")), "{reason}");
    assert!(e.s().workspace.drafts().is_empty());
}

/// The token turns out expired before the cache is open: what it held is told
/// when the open arrives. A sign-out of the user's own tells nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_before_the_cache_opened_tells_it_afterwards() {
    for by_server in [true, false] {
        let mut e = Env::new();
        earlier_drafts(
            &e.dir,
            &["a"],
            vec![
                draft("a", None, "x"),
                draft("a", THREAD, "y"),
                draft("gone", None, "z"),
            ],
        );
        let r = CacheHandle::open(e.dir.clone(), UID.into(), None).await;
        if by_server {
            e.signed_out_by_the_server();
        } else {
            let sid = e.sid.clone();
            let _ = purge(&mut e.app, &sid);
            e.sm().credentials = None;
            let _ = e.app.update(Message::Noop);
        }
        outputs(e.opened(UID, r.map_err(|x| x.to_string()))).await;
        let list = t!("scheduled.lost_drafts", count = 2);
        let told = e
            .s()
            .login
            .as_ref()
            .and_then(|l| l.reason.as_ref())
            .is_some_and(|r| r.contains(&*list));
        assert_eq!(told, by_server);
        assert_eq!(
            e.app.toasts.iter().any(|t| t.body.contains(&*list)),
            by_server
        );
    }
}

/// Typed while the room was encrypted, and encryption goes off before the
/// pause that stores a draft: the text stays off the disk.
#[tokio::test(flavor = "multi_thread")]
async fn a_text_typed_while_encrypted_stays_off_the_disk() {
    for thread in [false, true] {
        for begun_before in [false, true] {
            let mut e = Env::new();
            e.open().await;
            load_initial(e.ws(), &["a", "b"]);
            e.open_room("a");
            if thread {
                e.open_thread("a", "t1");
            }
            if begun_before {
                e.paste("a", thread, "plain, ");
            }
            e.encrypt(true, 100);
            e.paste("a", thread, "TYPEDWHILEENCRYPTED");
            e.encrypt(false, 200);
            e.paste("a", thread, " and on");
            let _ = e.app.quit_now();
            let tmid = if thread { THREAD } else { None };
            assert!(e.s().workspace.draft("a", tmid).is_some(), "taken in");
            let files = e.files_with("TYPEDWHILEENCRYPTED");
            assert!(files.is_empty(), "{thread} {begun_before} {files:?}");
        }
    }
}

/// The same for a text that waits behind an open edit, where no pause
/// stores it.
#[tokio::test(flavor = "multi_thread")]
async fn a_text_behind_an_edit_stays_off_the_disk() {
    let mut e = Env::new();
    e.open().await;
    load_initial(e.ws(), &["a", "b"]);
    let editing = serde_json::json!({"_id": "Message_AllowEditing", "value": true});
    let editing = serde_json::from_value(editing).unwrap();
    e.ws().apply_setting_event(Change::Updated, editing, true);
    let mut m = msg("m1", "a", chrono::Utc::now().timestamp_millis());
    m.u.id = UID.into();
    m.msg = "sent before".into();
    first_page(e.ws(), "a", vec![m]);
    e.open_room("a");
    e.paste("a", false, "BEHINDTHEEDIT");
    let app = &mut e.app;
    let s = app.servers.get_mut(&e.sid).unwrap();
    let rv = s.rooms.get_mut("a").unwrap();
    let mut ctx = crate::room::UpdateCtx {
        server_id: &s.id,
        server: &s.url,
        rid: "a",
        workspace: &mut s.workspace,
        session: s.session.as_ref(),
        images: &app.images,
        prefs: &app.config.ui,
    };
    let edit = crate::room::ComposeIntent::Edit("m1".into());
    let _ = rv.composer.intent(edit, &mut ctx);
    assert!(rv.composer.is_editing());
    e.encrypt(true, 100);
    e.encrypt(false, 200);
    let _ = e.app.quit_now();
    let kept = e.s().workspace.draft("a", None);
    assert_eq!(kept, Some("BEHINDTHEEDIT"), "not the edit's text");
    assert!(e.files_with("BEHINDTHEEDIT").is_empty());
}

/// A message that still waits when its room turns encrypted leaves the disk
/// as a draft does, the journal included.
#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_message_of_a_room_turned_encrypted_leaves_the_disk() {
    let mut e = Env::new();
    e.open().await;
    load_initial(e.ws(), &["a", "b"]);
    let m = e.ws().new_local_message("a", "WRITTENOFFLINE", None, false);
    e.ws().add_pending(m);
    let _ = e.app.update(Message::Noop);
    e.flush();
    assert!(!e.files_with("WRITTENOFFLINE").is_empty());
    e.encrypt(true, 100);
    e.flush();
    assert_eq!(e.s().workspace.outbox_items().count(), 1, "still waits");
    assert!(e.files_with("WRITTENOFFLINE").is_empty());
}

/// "Clear" of a server whose cache is not open keeps what was not sent and
/// drops the rest.
#[tokio::test(flavor = "multi_thread")]
async fn clear_keeps_the_drafts_of_a_closed_cache() {
    let mut e = Env::new();
    earlier_drafts(&e.dir, &["a", "b"], Vec::new());
    e.open().await;
    load_initial(e.ws(), &["a", "b"]);
    let m = e.ws().new_local_message("a", "waits", None, false);
    e.ws().add_pending(m);
    e.open_room("a");
    e.paste("a", false, "typed");
    e.stopped_by_the_policy();
    // The closed cache's thread writes its last batch on its own.
    wait_until("the last write", || stored(&e).len() == 1).await;
    for m in outputs(clear_all(&mut e.app)).await {
        let _ = e.app.update(m);
    }
    assert_eq!(stored(&e).len(), 1);
    assert_eq!(e.db().load_outbox().unwrap().len(), 1);
    assert!(e.stored().rooms.is_empty(), "cleared");
    assert!(!e.app.offline.clearing && !e.app.offline.purged.busy(&e.dir));
}

/// A closed cache that cannot be opened does not keep "Clear" from the others.
#[tokio::test(flavor = "multi_thread")]
async fn clear_goes_on_after_a_cache_that_fails() {
    let mut e = Env::new();
    e.stopped_by_the_policy();
    let base = e.dir.parent().unwrap().to_owned();
    let mut dirs = BTreeMap::from([(e.sid.clone(), e.dir.clone())]);
    for n in ["two", "three"] {
        let mut entry = rustket_core::config::ServerEntry::new(format!("http://{n}.example"), n);
        entry.user_id = Some(UID.into());
        let mut s = ServerState::from_entry(&entry, &Default::default()).unwrap();
        let sid = e.app.config.add_server(entry);
        s.id = sid.clone();
        e.app.servers.insert(sid.clone(), s);
        dirs.insert(sid.clone(), server_dir(&base, &sid));
    }
    let first = e.app.servers.keys().next().unwrap().clone();
    let broken = dirs.remove(&first).unwrap();
    // No file, so nothing opens it and nothing is moved aside.
    let _ = std::fs::remove_dir_all(&broken);
    std::fs::create_dir_all(broken.join("cache.sqlite")).unwrap();
    for d in dirs.values() {
        let _ = std::fs::remove_dir_all(d);
        earlier_run(d, UID, cached_rooms(&["a"]), Vec::new());
    }
    for m in outputs(clear_all(&mut e.app)).await {
        assert!(matches!(&m, Message::Cache(Msg::Cleared(Err(_)))));
        let _ = e.app.update(m);
    }
    for d in dirs.values() {
        let (db, _) = CacheDb::open(d, UID).unwrap();
        assert!(db.load_state().unwrap().rooms.is_empty(), "cleared");
    }
}

/// The window loses the focus: what is typed is written now, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_window_left_stores_the_text() {
    let mut e = Env::new();
    e.open().await;
    load_initial(e.ws(), &["a"]);
    e.open_room("a");
    e.paste("a", false, "typed");
    let _ = e.app.update(Message::WindowFocused(false));
    e.flush();
    assert_eq!(stored(&e).len(), 1);
    let written = e.s().workspace.revision(rustket_core::Dirty::DRAFTS);
    let _ = e.app.update(Message::WindowFocused(true));
    let _ = e.app.update(Message::WindowFocused(false));
    let now = e.s().workspace.revision(rustket_core::Dirty::DRAFTS);
    assert_eq!(now, written, "nothing changed, nothing is written");
}

/// An edit in a thread waits for its thread, apart from the room, and the
/// answer that comes to an earlier view of the thread reaches the later one.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_in_a_thread_waits_for_the_thread() {
    for saved in [false, true] {
        let mut e = Env::new();
        e.open().await;
        load_initial(e.ws(), &["a"]);
        e.open_room("a");
        e.open_thread("a", "t1");
        let mut m = reply("r1", "a", "t1", chrono::Utc::now().timestamp_millis());
        m.u.id = UID.into();
        m.msg = "first".into();
        e.ws().apply_message(m.clone());
        let kept = |e: &Env, tmid| -> Vec<(String, Option<u64>)> {
            let all = e.s().workspace.kept_edits_of("a", tmid);
            all.map(|k| (k.text.clone(), k.saving)).collect()
        };
        let whole = "first more".to_owned();

        e.compose("a", true, Cm::EditLast);
        e.paste("a", true, " more");
        assert!(kept(&e, THREAD).is_empty());
        e.open_thread("a", "t2");
        assert_eq!(kept(&e, THREAD), [(whole.clone(), None)]);
        assert!(kept(&e, None).is_empty());

        e.open_thread("a", "t1");
        assert!(kept(&e, THREAD).is_empty(), "open again");
        e.compose("a", true, Cm::Send);
        let number = kept(&e, THREAD)[0].1.expect("a request");
        let generation = e.s().rooms["a"].panel.generation();
        e.open_thread("a", "t2");
        e.open_thread("a", "t1");
        assert_eq!(kept(&e, THREAD), [(whole.clone(), Some(number))]);
        m.msg.clone_from(&whole);
        let r = if saved {
            Ok(Box::new(m))
        } else {
            Err(rocketchat::Error::Timeout("test").into())
        };
        let answer = panel::thread::Msg::Composer(Cm::Updated(number, r));
        let answer = panel::Message::Body(generation, panel::BodyMsg::Thread(answer));
        e.room_message("a", crate::room::Message::Panel(answer));
        assert!(kept(&e, THREAD).is_empty(), "{saved}");
        e.open_thread("a", "t2");
        let left = if saved { vec![] } else { vec![(whole, None)] };
        assert_eq!(kept(&e, THREAD), left, "{saved}");
        assert!(e.s().workspace.draft("a", THREAD).is_none());
        assert!(e.files_with("first more").is_empty() || saved);
    }
}
