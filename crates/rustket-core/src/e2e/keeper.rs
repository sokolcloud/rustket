//! Reads and writes the remembered encrypted rooms ([`super::memory`]) for an
//! app: one thread writes what changed, in its order, beside the config.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::memory::{Changes, Saved, Store};
use crate::config::ServerId;

enum Cmd {
    Save(ServerId, String, Changes),
    Remove(ServerId),
    /// Answers with the servers whose changes could not be written.
    Flush(mpsc::Sender<Vec<ServerId>>),
}

/// A write that failed is tried again after this, or with the next one.
const RETRY: Duration = Duration::from_secs(30);
/// Changes that come in this time are written together.
const GATHER: Duration = Duration::from_millis(200);
/// How long a flush, or the drop, waits for the writer.
const FLUSH: Duration = Duration::from_secs(5);

/// How often the drop looks whether the writer ended.
const LOOK: Duration = Duration::from_millis(5);

/// The files of [`Store`] and their writer. Dropping it writes what is queued,
/// as far as that takes no longer than [`FLUSH`].
#[derive(Debug)]
pub struct Keeper {
    store: Store,
    /// `None` only while dropping.
    tx: Option<mpsc::Sender<Cmd>>,
    writer: Option<std::thread::JoinHandle<()>>,
}

impl Keeper {
    /// In the config directory `config_dir`. Reads nothing.
    pub fn new(config_dir: &Path) -> Self {
        let store = Store::new(config_dir);
        let (tx, rx) = mpsc::channel();
        let files = store.clone();
        let spawned = std::thread::Builder::new()
            .name("rustket-e2e-rooms".into())
            .spawn(move || write_all(&files, &rx));
        let writer = spawned
            .inspect_err(|e| {
                tracing::error!(error = %e, "encrypted rooms are not remembered over a restart");
            })
            .ok();
        Self {
            store,
            tx: Some(tx),
            writer,
        }
    }

    /// What is saved for account `user`; `None`: it cannot be read now. `kept`:
    /// the server's `encrypted_rooms_kept` of the config; a file that is not
    /// there then was lost. Blocks, at most a few seconds.
    pub fn read(&self, server: &ServerId, user: &str, kept: bool) -> Option<Saved> {
        // The file has to know what is still on its way to it.
        if self.flush().is_none_or(|left| left.contains(server)) {
            return None;
        }
        match self.store.load(server, user) {
            Ok(mut saved) => {
                if kept && self.store.is_missing(server) {
                    tracing::warn!(%server, "the remembered encrypted rooms are gone: unknown rooms ask");
                    saved.incomplete = true;
                }
                Some(saved)
            }
            Err(e) => {
                tracing::warn!(%server, error = %e, "the remembered encrypted rooms cannot be read yet");
                None
            }
        }
    }

    /// Whether the server has a file, as far as can be told.
    pub fn has_file(&self, server: &ServerId) -> bool {
        !self.store.is_missing(server)
    }

    /// Queues what account `user` learnt. Returns whether there is a file once
    /// it is written.
    pub fn save(&self, server: &ServerId, user: &str, changes: Changes) -> bool {
        if changes.is_empty() {
            return false;
        }
        let file = changes.leave_a_file();
        let _ = self.send(Cmd::Save(server.clone(), user.to_owned(), changes));
        file
    }

    /// The server left the app: the only thing that erases its rooms.
    pub fn remove(&self, server: &ServerId) {
        let _ = self.send(Cmd::Remove(server.clone()));
    }

    /// [`Store::sweep`] at the app's start. Blocks.
    pub fn sweep(&self, configured: impl FnOnce() -> Option<Vec<ServerId>>) {
        if let Err(e) = self.store.sweep(configured) {
            tracing::warn!(error = %e, "removing the encrypted rooms of removed servers failed");
        }
    }

    fn send(&self, cmd: Cmd) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.send(cmd).is_ok())
    }

    /// Waits until what was queued is written. Returns the servers for which
    /// that failed; `None`: it is not done yet.
    pub fn flush(&self) -> Option<Vec<ServerId>> {
        self.flush_within(FLUSH)
    }

    /// [`Self::flush`] that waits at most `limit`.
    pub fn flush_within(&self, limit: Duration) -> Option<Vec<ServerId>> {
        let (ack, done) = mpsc::channel();
        if !self.send(Cmd::Flush(ack)) {
            // No writer: nothing is on its way.
            return Some(Vec::new());
        }
        done.recv_timeout(limit).ok()
    }

    /// [`Self::flush`] before the app ends: a write that failed is tried once
    /// more.
    pub fn finish(&self) {
        self.finish_after(|| {});
    }

    /// [`Self::finish`]; `before_again` runs before the second try.
    pub fn finish_after(&self, before_again: impl FnOnce()) {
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

impl Keeper {
    /// Lets the writer end and waits for that at most `limit`: a disk that
    /// does not answer must not hold the end of the app. Whether it ended.
    fn end_within(&mut self, limit: Duration) -> bool {
        drop(self.tx.take());
        let Some(writer) = self.writer.take() else {
            return true;
        };
        let until = Instant::now() + limit;
        while !writer.is_finished() {
            if Instant::now() >= until {
                tracing::error!("the writer of the encrypted rooms did not end in time");
                return false;
            }
            std::thread::sleep(LOOK);
        }
        // The writer calls nothing of the app and has ended.
        if writer.join().is_err() {
            tracing::error!("the writer of the encrypted rooms panicked");
        }
        true
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.end_within(FLUSH);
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

    /// A writer that hangs in the file system does not hold the end of the app;
    /// one that is done is waited for.
    #[test]
    fn the_end_does_not_wait_for_a_hung_writer() {
        let dir = tempfile::tempdir().unwrap();
        let (release, hung) = mpsc::channel::<()>();
        let mut keeper = Keeper::new(dir.path());
        assert!(keeper.end_within(Duration::from_secs(60)));
        keeper.writer = Some(std::thread::spawn(move || {
            let _ = hung.recv();
        }));
        assert!(!keeper.end_within(Duration::from_millis(20)));
        drop(release);
    }

    /// The files of servers the config lost go, a damaged one kept aside too;
    /// a configured server's stay, and all where the config is not known.
    #[test]
    fn the_start_removes_the_files_of_removed_servers() {
        let dir = tempfile::tempdir().unwrap();
        let keeper = Keeper::new(dir.path());
        let (here, gone) = (ServerId("here".into()), ServerId("gone".into()));
        let mut files = Vec::new();
        for s in [&here, &gone] {
            let path = keeper.store.path(s);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            for end in ["", ".broken-7"] {
                let mut p = path.clone().into_os_string();
                p.push(end);
                std::fs::write(&p, "{}").unwrap();
                files.push(std::path::PathBuf::from(p));
            }
        }
        let there = || files.iter().map(|f| f.exists()).collect::<Vec<_>>();
        keeper.sweep(|| None);
        assert_eq!(there(), [true; 4]);
        keeper.sweep(|| Some(vec![here.clone()]));
        assert_eq!(there(), [true, true, false, false]);
    }
}
