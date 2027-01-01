//! The memory of encrypted rooms (the core's `e2e::memory`, docs/e2e.md
//! §7.6.1) of the signed-in account: read from the host's config directory
//! when the account signs in, written by the app's one
//! `rustket_core::e2e::keeper::Keeper` (`AppShared::rooms_kept`).
//!
//! Until the first read ended the actor takes nothing from its session and
//! opens no offline cache ([`is_reading`]), so no room is shown or decided
//! without it. A file that cannot be read is tried again; every readable room
//! asks meanwhile. The read runs on a blocking thread and a write only queues:
//! no lock is held across either, and the actor waits for neither.

use std::sync::Arc;
use std::time::Duration;

use rustket_core::e2e::memory::Saved;
use tokio::task::AbortHandle;

use super::actor::{Actor, Done};
use super::lifecycle;
use crate::AppShared;

/// A file that could not be read is tried again after this.
const READ_AGAIN: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct KeptState {
    /// No read has ended since the sign-in.
    first: bool,
    /// The reads' task, among the actor's timers.
    task: Option<AbortHandle>,
}

/// One read of the file ended.
pub(crate) struct KeptDone {
    epoch: u64,
    user: String,
    /// `None`: it cannot be read now.
    saved: Option<Box<Saved>>,
    /// There is a file.
    file: bool,
}

/// The first read since the sign-in has not ended.
pub(super) fn is_reading(actor: &Actor) -> bool {
    actor.kept.first
}

/// The account signed in: its new workspace gets the memory.
pub(super) fn begin(actor: &mut Actor) {
    let Some(user) = actor.credentials.as_ref().map(|c| c.user_id.clone()) else {
        return;
    };
    // Whatever slips in before the file is read asks.
    actor.ws.restore_encryption_memory(&user, None);
    actor.kept.first = true;
    read(actor, user);
}

fn read(actor: &mut Actor, user: String) {
    let kept = kept_before(actor);
    let Some(keeper) = actor.with_app(|app| app.rooms_kept.clone()) else {
        return;
    };
    let (tx, epoch, sid) = (actor.done_tx.clone(), actor.epoch, actor.sid.clone());
    let task = actor.timers.spawn(async move {
        loop {
            let (k, s, u) = (keeper.clone(), sid.clone(), user.clone());
            let read = move || (k.read(&s, &u, kept).map(Box::new), k.has_file(&s));
            let (saved, file) = tokio::task::spawn_blocking(read)
                .await
                .unwrap_or((None, false));
            let done = saved.is_some();
            let sent = tx.send(Done::Kept(KeptDone {
                epoch,
                user: user.clone(),
                saved,
                file,
            }));
            if done || sent.is_err() {
                return;
            }
            tokio::time::sleep(READ_AGAIN).await;
        }
    });
    actor.kept.task = Some(task);
}

pub(super) fn done(actor: &mut Actor, done: KeptDone) {
    if done.epoch != actor.epoch {
        return;
    }
    actor.kept.first = false;
    // A read that ended as the app was suspended may have a second behind it:
    // what the server took back between the two stays taken back.
    if actor.ws.encryption_memory().is_unread() {
        let saved = done.saved.map(|s| *s);
        actor.ws.restore_encryption_memory(&done.user, saved);
        // What an open room asks before a text goes out hangs on it.
        actor.e2e.rev += 1;
    }
    if done.file {
        mark_kept(actor);
    }
}

/// After a batch, before anything of it is published: a key that came takes
/// its answers back, what the batch taught goes to the writer, and a read a
/// suspension stopped starts again.
pub(super) fn after_batch(actor: &mut Actor) {
    actor.ws.note_room_keys();
    hand_over(actor);
    let memory = actor.ws.encryption_memory();
    let Some(user) = memory.user().filter(|_| memory.is_unread()) else {
        return;
    };
    let stopped = actor
        .kept
        .task
        .as_ref()
        .is_none_or(AbortHandle::is_finished);
    let may_read = if actor.kept.first {
        !lifecycle::at_rest(actor)
    } else {
        !lifecycle::is_suspended(actor)
    };
    if stopped && may_read {
        let user = user.to_owned();
        read(actor, user);
    }
}

/// The app is suspended: the actor's timers ended, the reads' task with them.
/// It may not have finished yet, so it is forgotten: a resume right behind
/// reads again ([`after_batch`]).
pub(super) fn suspend(actor: &mut Actor) {
    actor.kept.task = None;
}

/// Queues what the workspace learnt for the writer.
fn hand_over(actor: &mut Actor) {
    let Some(user) = actor.ws.encryption_memory().user().map(str::to_owned) else {
        return;
    };
    let changes = actor.ws.take_encryption_changes();
    if changes.is_empty() {
        return;
    }
    let sid = actor.sid.clone();
    if actor.with_app(|app| app.rooms_kept.save(&sid, &user, changes)) == Some(true) {
        mark_kept(actor);
    }
}

/// The workspace is about to be replaced.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    hand_over(actor);
    actor.kept = KeptState::default();
}

/// The start's sweep (once per `Rustket`): the files of servers that are not
/// in the config go (`remove_server` was cut off before it removed them).
pub(crate) fn sweep(app: &Arc<AppShared>) {
    let (keeper, app) = (app.rooms_kept.clone(), Arc::downgrade(app));
    if let Ok(rt) = crate::runtime::runtime() {
        rt.spawn_blocking(move || {
            keeper.sweep(|| {
                let read = app.upgrade()?.config.read(|c| {
                    let ids = c.servers.iter().map(|s| s.id.clone());
                    ids.collect()
                });
                read.ok()
            });
        });
    }
}

/// The server's `encrypted_rooms_kept` of the config: a file missing then was
/// lost.
fn kept_before(actor: &Actor) -> bool {
    actor
        .with_app(|app| {
            app.config
                .read(|c| c.server(&actor.sid).is_some_and(|e| e.encrypted_rooms_kept))
        })
        .is_some_and(|r| r.unwrap_or(false))
}

fn mark_kept(actor: &Actor) {
    if kept_before(actor) {
        return;
    }
    let edited = actor.with_app(|app| {
        app.config.edit(|c| {
            if let Some(e) = c.server_mut(&actor.sid) {
                e.encrypted_rooms_kept = true;
            }
        })
    });
    if let Some(Err(e)) = edited {
        tracing::debug!(server = %actor.sid, error = %e, "the kept rooms were not noted");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use rocketchat::Credentials;
    use rustket_core::ServerId;

    use super::*;
    use crate::account::actor::tests::{app, bare_actor, next_done, takes_from_the_session};
    use crate::account::cache;
    use crate::runtime;

    fn signed_in(app: &Arc<AppShared>) -> Actor {
        let (mut actor, _cmd) = bare_actor(app, ServerId("kept".into()), "http://127.0.0.1:1");
        actor.credentials = Some(Credentials::new("u1", "token-1"));
        actor
    }

    /// What an earlier sign-in read is not the next one's: its answers are
    /// another person's. Red without the look at the epoch.
    #[test]
    fn a_read_of_an_earlier_sign_in_changes_nothing() {
        let (_rk, app, _listener) = app();
        let _rt = runtime::runtime().unwrap().enter();
        let mut actor = signed_in(&app);
        begin(&mut actor);
        let late = KeptDone {
            epoch: actor.epoch,
            user: "u0".into(),
            saved: Some(Box::default()),
            file: false,
        };
        actor.epoch += 1;
        done(&mut actor, late);
        assert!(is_reading(&actor));
        let memory = actor.ws.encryption_memory();
        assert_eq!(memory.user(), Some("u1"));
        assert!(memory.is_unread());
    }

    /// The memory is read once: a second read that began before the first was
    /// taken in does not bring back what the server took back since. Red
    /// without the look at `is_unread`.
    #[test]
    fn a_second_read_brings_nothing_back() {
        use rustket_core::e2e::memory::{Saved, Why};
        let (_rk, app, _listener) = app();
        let _rt = runtime::runtime().unwrap().enter();
        let mut actor = signed_in(&app);
        actor.ws.restore_encryption_memory("u1", None);
        actor.ws.switched_room_on("Room1");
        actor.ws.switched_room_off("Room1");
        let given = actor.ws.encryption_memory().answers().clone();
        assert!(!given.is_empty());
        let read = |actor: &Actor| KeptDone {
            epoch: actor.epoch,
            user: "u1".into(),
            saved: Some(Box::new(Saved {
                rooms: ["Room1".to_owned()].into(),
                answers: given.clone(),
                ..Saved::default()
            })),
            file: false,
        };
        let (first, second) = (read(&actor), read(&actor));
        done(&mut actor, first);
        actor.ws.switched_room_on("Room1");
        after_batch(&mut actor);
        done(&mut actor, second);
        let memory = actor.ws.encryption_memory();
        assert!(memory.asks("Room1") && !memory.answered("Room1", Why::RoomOff));
    }

    /// What the last batch taught is written although the workspace goes
    /// before the batch ends. Red without `hand_over` in `workspace_replaced`.
    #[test]
    fn a_replaced_workspace_hands_over_what_it_learnt() {
        let (_rk, app, _listener) = app();
        let mut actor = signed_in(&app);
        actor.ws.restore_encryption_memory("u1", None);
        actor.ws.switched_room_on("SeenRoom1");
        workspace_replaced(&mut actor);
        let keeper = &app.rooms_kept;
        assert_eq!(keeper.flush(), Some(Vec::new()));
        let saved = keeper.read(&actor.sid, "u1", false).unwrap();
        assert!(saved.rooms.contains("SeenRoom1"));
    }

    /// A resume right behind a suspension reads again, also while the aborted
    /// read has not finished. Red without [`suspend`].
    #[test]
    fn a_resume_behind_a_suspension_reads_again() {
        let (_rk, app, _listener) = app();
        let _rt = runtime::runtime().unwrap().enter();
        let mut actor = signed_in(&app);
        actor.ws.restore_encryption_memory("u1", None);
        // A read that does not end when it is aborted.
        let (release, held) = std::sync::mpsc::channel::<()>();
        let task = actor.timers.spawn_blocking(move || {
            let _ = held.recv();
        });
        actor.kept.task = Some(task);
        lifecycle::suspend(&mut actor);
        actor.life = Default::default();
        after_batch(&mut actor);
        assert!(matches!(next_done(&mut actor), Done::Kept(d) if d.saved.is_some()));
        drop(release);
    }

    /// No saved row is asked for before the memory was read. Red without
    /// `is_reading` in `cache::pass`.
    #[test]
    fn the_cache_opens_after_the_memory() {
        let (_rk, app, _listener) = app();
        let _rt = runtime::runtime().unwrap().enter();
        let mut actor = signed_in(&app);
        actor.kept.first = true;
        cache::pass(&mut actor);
        assert!(!cache::is_opening(&actor));
        actor.kept.first = false;
        cache::pass(&mut actor);
        assert!(cache::is_opening(&actor));
    }

    /// The session's events wait until the memory was read. Red without either
    /// `is_reading` of the actor's loop.
    #[test]
    fn the_session_waits_for_the_memory() {
        let (_rk, app, _listener) = app();
        let _rt = runtime::runtime().unwrap().enter();
        let sid = ServerId("kept".into());
        let (mut actor, _cmd) = bare_actor(&app, sid, "http://127.0.0.1:1");
        actor.credentials = Some(Credentials::new("u1", "token-1"));
        crate::account::session::start(&mut actor);
        let window = Duration::from_millis(300);
        for reading in [true, false] {
            actor.kept.first = reading;
            assert_eq!(
                takes_from_the_session(&mut actor, window),
                [!reading; 2],
                "{reading}"
            );
        }
    }
}
