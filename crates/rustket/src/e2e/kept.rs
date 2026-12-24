//! Which rooms were seen encrypted, and where the person agreed to write
//! readable text, kept beside the config over restarts, sign-outs and a
//! cleared or switched-off offline cache (docs/e2e.md §7.6.1; the memory is
//! the core's, [`rustket_core::e2e::memory`]). Read when an account's
//! workspace starts, before anything can be sent; what changes afterwards is
//! written by one background thread, in its order.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rustket_core::ServerId;
use rustket_core::e2e::memory::{Changes, Store};

use crate::workspace::ServerState;

enum Cmd {
    Save(ServerId, String, Changes),
    Remove(ServerId),
    /// Answers with the servers whose changes could not be written.
    Flush(mpsc::Sender<Vec<ServerId>>),
}

/// A write that failed is tried again after this, or with the next one.
const RETRY: Duration = Duration::from_secs(30);
/// A file that could not be read is tried again after this, at the next
/// update of the app.
const READ_AGAIN: Duration = Duration::from_secs(5);
/// Changes that come in this time are written together.
const GATHER: Duration = Duration::from_millis(200);

pub struct KeptRooms {
    store: Store,
    tx: mpsc::Sender<Cmd>,
    /// When a file that cannot be read was tried last.
    tried: HashMap<ServerId, Instant>,
    /// Rooms handed to the writer so far.
    #[cfg(test)]
    handed: usize,
}

impl KeptRooms {
    pub fn new(config_dir: &Path) -> Self {
        let store = Store::new(config_dir);
        let (tx, rx) = mpsc::channel();
        let files = store.clone();
        let spawned = std::thread::Builder::new()
            .name("rustket-e2e-rooms".into())
            .spawn(move || write_all(&files, &rx));
        if let Err(e) = spawned {
            tracing::error!(error = %e, "encrypted rooms are not remembered over a restart");
        }
        Self {
            store,
            tx,
            tried: HashMap::new(),
            #[cfg(test)]
            handed: 0,
        }
    }

    /// Gives a new workspace what is saved for its account `user`, and hands
    /// what it learnt since the last call to the writer. `kept`: the server's
    /// `encrypted_rooms_kept` of the config; returns whether that changed.
    pub fn follow(&mut self, s: &mut ServerState, user: &str, kept: &mut bool) -> bool {
        self.follow_at(s, user, kept, Instant::now())
    }

    fn follow_at(
        &mut self,
        s: &mut ServerState,
        user: &str,
        kept: &mut bool,
        now: Instant,
    ) -> bool {
        let before = *kept;
        let memory = s.workspace.encryption_memory();
        let again = memory.is_unread()
            && self
                .tried
                .get(&s.id)
                .is_none_or(|t| now.saturating_duration_since(*t) >= READ_AGAIN);
        if again || memory.user() != Some(user) {
            if let Some(before) = memory.user().map(str::to_owned) {
                *kept |= self.hand_over(s, &before);
            }
            *kept |= self.read(s, user, *kept, now);
        }
        *kept |= self.hand_over(s, user);
        *kept != before
    }

    /// Returns whether there is a file.
    fn read(&mut self, s: &mut ServerState, user: &str, kept: bool, now: Instant) -> bool {
        // The file has to know what is still on its way to it.
        let written = self.flush().is_some_and(|left| !left.contains(&s.id));
        let saved = if !written {
            None
        } else {
            match self.store.load(&s.id, user) {
                Ok(mut saved) => {
                    if kept && self.store.is_missing(&s.id) {
                        tracing::warn!(server = %s.id, "the remembered encrypted rooms are gone: unknown rooms ask");
                        saved.incomplete = true;
                    }
                    Some(saved)
                }
                Err(e) => {
                    tracing::warn!(server = %s.id, error = %e, "the remembered encrypted rooms cannot be read yet");
                    None
                }
            }
        };
        match saved {
            Some(_) => self.tried.remove(&s.id),
            None => self.tried.insert(s.id.clone(), now),
        };
        s.workspace.restore_encryption_memory(user, saved);
        !self.store.is_missing(&s.id)
    }

    /// Returns whether there is a file once this is written.
    fn hand_over(&mut self, s: &mut ServerState, user: &str) -> bool {
        let changes = s.workspace.take_encryption_changes();
        if changes.is_empty() {
            return false;
        }
        let file = changes.leave_a_file();
        #[cfg(test)]
        {
            self.handed += changes.len();
        }
        let _ = self
            .tx
            .send(Cmd::Save(s.id.clone(), user.to_owned(), changes));
        file
    }

    /// The server left the app: the only thing that erases its rooms.
    pub fn remove(&mut self, server: &ServerId) {
        self.tried.remove(server);
        let _ = self.tx.send(Cmd::Remove(server.clone()));
    }

    /// Waits until what was queued is written. Returns the servers for which
    /// that failed; `None`: it is not done yet.
    pub fn flush(&self) -> Option<Vec<ServerId>> {
        let (ack, done) = mpsc::channel();
        if self.tx.send(Cmd::Flush(ack)).is_err() {
            // No writer: nothing is on its way.
            return Some(Vec::new());
        }
        done.recv_timeout(Duration::from_secs(5)).ok()
    }

    /// [`Self::flush`] before the app ends: a write that failed is tried once
    /// more.
    pub fn finish(&self) {
        self.finish_after(|| {});
    }

    fn finish_after(&self, before_again: impl FnOnce()) {
        let mut left = self.flush();
        if left.as_ref().is_some_and(|l| !l.is_empty()) {
            before_again();
            left = self.flush();
        }
        match left {
            Some(l) if l.is_empty() => {}
            Some(l) => {
                tracing::error!(servers = ?l, "newly seen encrypted rooms could not be saved");
            }
            None => tracing::error!("newly seen encrypted rooms were not saved in time"),
        }
    }
}

fn write_all(store: &Store, rx: &mpsc::Receiver<Cmd>) {
    let mut left: BTreeMap<(ServerId, String), Changes> = BTreeMap::new();
    loop {
        let first = if left.is_empty() {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        } else {
            match rx.recv_timeout(RETRY) {
                Ok(c) => Some(c),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        };
        let mut flushes = Vec::new();
        let until = Instant::now() + GATHER;
        let mut next = first;
        while let Some(c) = next {
            match c {
                Cmd::Save(sid, user, changes) => {
                    left.entry((sid, user)).or_default().join(changes);
                }
                Cmd::Remove(sid) => {
                    left.retain(|(s, _), _| *s != sid);
                    if let Err(e) = store.remove(&sid) {
                        tracing::warn!(server = %sid, error = %e, "removing the remembered encrypted rooms failed");
                    }
                }
                Cmd::Flush(ack) => flushes.push(ack),
            }
            // Somebody waits for a flush: nothing more is gathered.
            next = if flushes.is_empty() {
                rx.recv_timeout(until.saturating_duration_since(Instant::now()))
                    .ok()
            } else {
                rx.try_recv().ok()
            };
        }
        left.retain(|(sid, user), changes| match store.save(sid, user, changes) {
            Ok(()) => false,
            Err(e) => {
                tracing::warn!(server = %sid, error = %e, "saving the remembered encrypted rooms failed");
                true
            }
        });
        for ack in flushes {
            let _ = ack.send(left.keys().map(|(sid, _)| sid.clone()).collect());
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::models::{Room, RoomType, Setting, Subscription};
    use rustket_core::Change;
    use rustket_core::config::{AppConfig, ServerEntry};
    use rustket_core::e2e::memory::Why;
    use rustket_core::e2e::outgoing::{Blocked, Mode, blocked, mode};

    use crate::app::{App, Flags, SecretsMode};
    use crate::message::Message;

    fn config(dir: &Path) -> ServerId {
        let mut cfg = AppConfig::default();
        crate::legal::accept_terms(&mut cfg);
        let mut entry = ServerEntry::new("http://localhost:3000", "Local");
        entry.user_id = Some("U1".into());
        let sid = cfg.add_server(entry);
        cfg.save(dir).unwrap();
        sid
    }

    /// The app started from `dir`, its offline cache gone when `cleared`.
    fn start(dir: &Path, cleared: bool) -> App {
        let cache = dir.join("cache");
        if cleared {
            let _ = std::fs::remove_dir_all(&cache);
        }
        let (mut app, _) = App::new(Flags {
            config_dir: Some(dir.to_owned()),
            cache_dir: Some(cache),
            secrets: SecretsMode::Memory,
            ..Flags::default()
        });
        let _ = app.update(Message::Noop);
        app
    }

    fn said(app: &mut App, sid: &ServerId, encrypted: bool) {
        room(app, sid, "r", encrypted);
    }

    fn room(app: &mut App, sid: &ServerId, rid: &str, encrypted: bool) {
        let ws = &mut app.servers.get_mut(sid).unwrap().workspace;
        ws.apply_setting(
            Change::Updated,
            Setting {
                id: "E2E_Enable".into(),
                value: true.into(),
                ..Default::default()
            },
        );
        ws.apply_subscription(
            Change::Updated,
            Subscription {
                rid: rid.into(),
                t: RoomType::Private,
                ..Default::default()
            },
        );
        ws.apply_room(
            Change::Updated,
            Room {
                id: rid.into(),
                t: RoomType::Private,
                encrypted: Some(encrypted),
                ..Default::default()
            },
        );
        let _ = app.update(Message::Noop);
    }

    fn asks(app: &App, sid: &ServerId) -> bool {
        asks_in(app, sid, "r")
    }

    fn asks_in(app: &App, sid: &ServerId, rid: &str) -> bool {
        let ws = &app.servers[sid].workspace;
        let asks = blocked(ws, rid) == Blocked::Ask(Why::RoomOff);
        assert_eq!(asks, matches!(mode(ws, rid), Mode::Blocked));
        asks
    }

    /// Open and answered questions outlive a restart, a cleared offline cache
    /// and a sign-out; only the removal of the server forgets them.
    #[test]
    fn an_answered_question_is_not_asked_again() {
        let dir = tempfile::tempdir().unwrap();
        let sid = config(dir.path());
        let mut app = start(dir.path(), false);
        said(&mut app, &sid, true);
        app.flush_config();
        drop(app);

        // The switch-off happens while the app is closed.
        let mut app = start(dir.path(), true);
        said(&mut app, &sid, false);
        assert!(asks(&app, &sid), "seen encrypted before the restart");
        app.flush_config();
        drop(app);
        let mut app = start(dir.path(), true);
        said(&mut app, &sid, false);
        assert!(asks(&app, &sid), "an open question stays open");
        let ws = &mut app.servers.get_mut(&sid).unwrap().workspace;
        assert!(ws.agree_to_readable("r", Why::RoomOff));
        let _ = app.update(Message::Noop);

        // Signed out and in again at once.
        app.servers.get_mut(&sid).unwrap().reset();
        let _ = app.update(Message::Noop);
        said(&mut app, &sid, false);
        assert!(!asks(&app, &sid));
        app.flush_config();
        drop(app);
        for cleared in [false, true] {
            let mut app = start(dir.path(), cleared);
            said(&mut app, &sid, false);
            assert!(!asks(&app, &sid), "answered");
        }

        // On again: the next switch-off is a new question, also later.
        let mut app = start(dir.path(), false);
        said(&mut app, &sid, true);
        app.flush_config();
        drop(app);
        let mut app = start(dir.path(), false);
        said(&mut app, &sid, false);
        assert!(asks(&app, &sid));

        let store = Store::new(dir.path());
        app.flush_config();
        assert_eq!(store.load(&sid, "U1").unwrap().rooms.len(), 1);
        let _ = app.remove_server(&sid);
        app.flush_config();
        assert!(store.load(&sid, "U1").unwrap().rooms.is_empty());
    }

    /// A login that ends in another user id: what was encrypted is still
    /// known, the first person's yes is not the second one's.
    #[test]
    fn another_account_of_the_server_is_asked_for_itself() {
        let dir = tempfile::tempdir().unwrap();
        let sid = config(dir.path());
        let mut app = start(dir.path(), false);
        said(&mut app, &sid, true);
        said(&mut app, &sid, false);
        let agree = |app: &mut App| {
            let ws = &mut app.servers.get_mut(&sid).unwrap().workspace;
            assert!(ws.agree_to_readable("r", Why::RoomOff));
            let _ = app.update(Message::Noop);
        };
        agree(&mut app);
        let sign_in = |app: &mut App, user: &str| {
            app.config.server_mut(&sid).unwrap().user_id = Some(user.into());
            app.servers.get_mut(&sid).unwrap().reset();
            let _ = app.update(Message::Noop);
            said(app, &sid, false);
        };
        sign_in(&mut app, "U2");
        assert!(asks(&app, &sid));
        sign_in(&mut app, "U1");
        assert!(!asks(&app, &sid), "their own answer");
        sign_in(&mut app, "U2");
        agree(&mut app);
        assert!(!asks(&app, &sid));
        // On again while the second is signed in: nobody's answer holds.
        said(&mut app, &sid, true);
        for user in ["U2", "U1"] {
            sign_in(&mut app, user);
            assert!(asks(&app, &sid), "{user}");
        }
    }

    /// The key of the room arrives: the yes given without it ends, and the
    /// next time the key is missing the person is asked.
    #[tokio::test]
    async fn a_key_that_arrives_ends_the_answer() {
        use crate::e2e::shown::tests::{locked_manager, ready_manager_with_key};
        let dir = tempfile::tempdir().unwrap();
        let sid = config(dir.path());
        let mut app = start(dir.path(), false);
        said(&mut app, &sid, true);
        let locked = locked_manager().await;
        let (ready, ..) = ready_manager_with_key("r").await;
        let ws = |app: &mut App, f: &dyn Fn(&mut rustket_core::Workspace)| {
            f(&mut app.servers.get_mut(&sid).unwrap().workspace);
            let _ = app.update(Message::Noop);
        };
        ws(&mut app, &|ws| {
            ws.apply_setting(
                Change::Updated,
                Setting {
                    id: "E2E_Allow_Unencrypted_Messages".into(),
                    value: true.into(),
                    ..Default::default()
                },
            );
            ws.set_e2e(Some(locked.clone()));
            assert!(ws.agree_to_readable("r", Why::NoKey));
        });
        ws(&mut app, &|ws| {
            assert!(matches!(mode(ws, "r"), Mode::Unencrypted))
        });
        ws(&mut app, &|ws| ws.set_e2e(Some(ready.clone())));
        ws(&mut app, &|ws| ws.set_e2e(Some(locked.clone())));
        ws(&mut app, &|ws| {
            assert_eq!(blocked(ws, "r"), Blocked::Ask(Why::NoKey));
        });
    }

    /// What was learnt a moment before the app ends is in the file when the
    /// flush returns.
    #[test]
    fn the_flush_waits_for_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let sid = config(dir.path());
        let mut app = start(dir.path(), false);
        for i in 0..5 {
            let rid = format!("r{i}");
            room(&mut app, &sid, &rid, true);
            app.flush_config();
            let saved = Store::new(dir.path()).load(&sid, "U1").unwrap();
            assert!(saved.rooms.contains(&rid));
        }
    }

    /// The file cannot be read at the start and can be later: until then
    /// every readable room asks, and nothing is written over it.
    #[test]
    fn a_file_read_later_brings_its_rooms() {
        let dir = tempfile::tempdir().unwrap();
        let sid = config(dir.path());
        let mut app = start(dir.path(), false);
        said(&mut app, &sid, true);
        said(&mut app, &sid, false);
        app.flush_config();
        drop(app);
        let store = Store::new(dir.path());
        let (path, away) = (store.path(&sid), dir.path().join("away"));
        std::fs::rename(&path, &away).unwrap();
        std::fs::create_dir(&path).unwrap();

        let mut app = start(dir.path(), true);
        for rid in ["plain", "r"] {
            room(&mut app, &sid, rid, false);
            assert!(asks_in(&app, &sid, rid), "{rid}");
        }
        room(&mut app, &sid, "new", true);
        app.flush_config();
        assert!(path.is_dir());
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&away, &path).unwrap();
        let mut kept = app.kept_rooms.take().unwrap();
        let s = app.servers.get_mut(&sid).unwrap();
        let tried = kept.tried[&sid];
        kept.follow_at(s, "U1", &mut true, tried + READ_AGAIN / 2);
        assert!(s.workspace.encryption_memory().is_unread(), "not yet");
        kept.follow_at(s, "U1", &mut true, tried + READ_AGAIN);
        app.kept_rooms = Some(kept);
        assert!(!asks_in(&app, &sid, "plain") && asks(&app, &sid));
        assert_eq!(store.load(&sid, "U1").unwrap().rooms.len(), 2);
    }

    /// The file is gone although there was one: any room may have been
    /// encrypted. Without encrypted rooms there never is one, and none is
    /// missed.
    #[test]
    fn a_lost_file_asks() {
        let dir = tempfile::tempdir().unwrap();
        let sid = config(dir.path());
        let path = Store::new(dir.path()).path(&sid);
        let mut app = start(dir.path(), false);
        said(&mut app, &sid, false);
        app.flush_config();
        drop(app);
        let mut app = start(dir.path(), true);
        said(&mut app, &sid, false);
        assert!(!asks(&app, &sid));
        said(&mut app, &sid, true);
        app.flush_config();
        assert!(path.exists());
        // Signed in anew: the file is there.
        app.servers.get_mut(&sid).unwrap().reset();
        let _ = app.update(Message::Noop);
        room(&mut app, &sid, "plain", false);
        assert!(!asks_in(&app, &sid, "plain"));
        app.flush_config();
        drop(app);

        std::fs::remove_file(&path).unwrap();
        for _ in 0..2 {
            let mut app = start(dir.path(), true);
            for rid in ["plain", "r"] {
                room(&mut app, &sid, rid, false);
                assert!(asks_in(&app, &sid, rid), "{rid}");
            }
            app.flush_config();
            assert!(path.exists(), "and says so from now on");
        }
        // The server added anew has none to miss.
        let mut app = start(dir.path(), true);
        let _ = app.remove_server(&sid);
        app.flush_config();
        assert!(!path.exists());
        drop(app);
        let sid = config(dir.path());
        let mut app = start(dir.path(), true);
        said(&mut app, &sid, false);
        assert!(!asks(&app, &sid));
    }

    /// A file of an earlier run is missed too, when nothing new was learnt.
    #[test]
    fn a_file_that_was_only_read_is_missed_too() {
        let dir = tempfile::tempdir().unwrap();
        let sid = config(dir.path());
        let mut app = start(dir.path(), false);
        said(&mut app, &sid, true);
        app.config.server_mut(&sid).unwrap().encrypted_rooms_kept = false;
        let _ = app.save_config();
        app.flush_config();
        drop(app);
        let mut app = start(dir.path(), true);
        let _ = app.update(Message::Noop);
        app.flush_config();
        assert!(app.config.server(&sid).unwrap().encrypted_rooms_kept);
        let saved = AppConfig::load(dir.path()).unwrap();
        assert!(saved.server(&sid).unwrap().encrypted_rooms_kept);
    }

    /// Something stands in the file's place while the app ends: tried once
    /// more, and not a second time.
    #[test]
    fn a_failed_write_is_tried_once_more_at_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let sid = config(dir.path());
        let mut app = start(dir.path(), false);
        let store = Store::new(dir.path());
        let path = store.path(&sid);
        std::fs::create_dir_all(&path).unwrap();
        said(&mut app, &sid, true);
        let kept = app.kept_rooms.as_ref().unwrap();
        kept.finish();
        assert!(path.is_dir());
        kept.finish_after(|| std::fs::remove_dir(&path).unwrap());
        assert_eq!(store.load(&sid, "U1").unwrap().rooms.len(), 1);
    }

    /// What still waits for the disk goes with the server.
    #[test]
    fn a_removed_server_comes_back_with_no_late_write() {
        let dir = tempfile::tempdir().unwrap();
        let sid = config(dir.path());
        let mut app = start(dir.path(), false);
        let path = Store::new(dir.path()).path(&sid);
        std::fs::create_dir_all(&path).unwrap();
        said(&mut app, &sid, true);
        let kept = app.kept_rooms.as_mut().unwrap();
        assert_eq!(kept.flush(), Some(vec![sid.clone()]));
        kept.remove(&sid);
        assert_eq!(kept.flush(), Some(Vec::new()));
        std::fs::remove_dir(&path).unwrap();
        assert_eq!(kept.flush(), Some(Vec::new()));
        assert!(!path.exists());
    }

    /// A room that was asked for as encrypted counts as that also when its
    /// dialog was closed before the server answered, or another one is open.
    #[test]
    fn a_late_created_room_is_remembered() {
        use crate::dialogs::create_room::{self, CreateRoom, Kind};
        for another in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let sid = config(dir.path());
            let mut app = start(dir.path(), false);
            let created = create_room::Message::Created(
                Box::new(Ok(rustket_core::open::Opened {
                    room: Room {
                        id: "r".into(),
                        t: RoomType::Private,
                        encrypted: Some(false),
                        ..Default::default()
                    },
                    sub: None,
                })),
                true,
            );
            let late = Box::new(Message::CreateRoom(sid.clone(), created));
            let _ = if another {
                let dialog = Box::new(CreateRoom::new(Kind::Channel));
                let _ = app.update(Message::CreateRoom(
                    sid.clone(),
                    create_room::Message::Close,
                ));
                app.modals
                    .push(crate::app::Modal::CreateRoom(sid.clone(), dialog));
                app.update(Message::Dialog(u64::MAX, late))
            } else {
                app.update(*late)
            };
            said(&mut app, &sid, false);
            assert!(asks(&app, &sid), "{another}");
        }
    }

    /// What is handed over is what changed, not the memory.
    #[test]
    fn a_change_costs_only_itself() {
        let dir = tempfile::tempdir().unwrap();
        let sid = config(dir.path());
        let mut app = start(dir.path(), false);
        let mut kept = app.kept_rooms.take().unwrap();
        for i in 0..3_000 {
            room(&mut app, &sid, &format!("r{i}"), true);
            let s = app.servers.get_mut(&sid).unwrap();
            kept.follow(s, "U1", &mut false);
        }
        assert_eq!(kept.handed, 3_000);
        let s = app.servers.get_mut(&sid).unwrap();
        for _ in 0..3 {
            kept.follow(s, "U1", &mut false);
        }
        assert_eq!(kept.handed, 3_000);
        assert_eq!(kept.flush(), Some(Vec::new()));
        let saved = Store::new(dir.path()).load(&sid, "U1").unwrap();
        assert_eq!(saved.rooms.len(), 3_000);
    }

    /// No encrypted room: no file.
    #[test]
    fn nothing_is_written_without_an_encrypted_room() {
        let dir = tempfile::tempdir().unwrap();
        let sid = config(dir.path());
        let mut app = start(dir.path(), false);
        said(&mut app, &sid, false);
        app.flush_config();
        assert!(!dir.path().join("encrypted-rooms").exists());
        assert!(!asks(&app, &sid));
    }
}
