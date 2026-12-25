//! What is known of a server's rooms, whatever the server says later
//! (docs/e2e.md §7.6.1): which were seen encrypted, by any account of that
//! server, which only bear a sign of it, and where each person agreed to write
//! readable text. No event erases a room from it; an answer holds until the
//! encryption it was given for is back.
//!
//! [`Memory`] lives in the workspace and says what changed ([`Changes`]);
//! [`Store`] joins that into one small file per server beside the config: room
//! ids and answers only, no text and no name.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::{ConfigError, ServerId, write_atomic};

/// Why the person is asked before readable text goes into a room.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Why {
    /// The room was encrypted, or bears a sign of it, and is not encrypted.
    RoomOff,
    /// The room is encrypted and the server has encryption switched off.
    ServerOff,
    /// The room is encrypted, this device has no key for it, and the server
    /// takes unencrypted messages there.
    NoKey,
}

impl Why {
    pub const ALL: [Self; 3] = [Self::RoomOff, Self::ServerOff, Self::NoKey];
}

/// Where the person agreed to write readable text in one room.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Answers {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    room_off: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    server_off: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    no_key: bool,
}

impl Answers {
    fn of(&mut self, why: Why) -> &mut bool {
        match why {
            Why::RoomOff => &mut self.room_off,
            Why::ServerOff => &mut self.server_off,
            Why::NoKey => &mut self.no_key,
        }
    }

    pub fn given(mut self, why: Why) -> bool {
        *self.of(why)
    }

    fn any(self) -> bool {
        self != Self::default()
    }

    /// Adds what `other` has.
    fn add(&mut self, mut other: Self) {
        for why in Why::ALL {
            *self.of(why) |= *other.of(why);
        }
    }

    /// Takes away what `other` has.
    fn take(&mut self, mut other: Self) {
        for why in Why::ALL {
            *self.of(why) &= !*other.of(why);
        }
    }

    /// What holds for every account of the server: the key is each one's own.
    fn shared(mut self) -> Self {
        self.no_key = false;
        self
    }
}

/// The rooms with an answer, by id.
pub type Answered = BTreeMap<String, Answers>;

/// The most rooms remembered for a server. Past it a new room is not
/// remembered and none is dropped to make place for another; the memory is
/// incomplete from then on ([`Memory::asks`]).
pub const MAX_ROOMS: usize = 50_000;

/// The longest room id that is remembered. Rocket.Chat makes ids of 17 letters
/// and digits (`Random.id`), a direct message's from two user ids.
const MAX_RID: usize = 128;

/// Whether `rid` looks like the id of a room. Another one is never written
/// down, so its room counts as one that may have been encrypted.
fn usual(rid: &str) -> bool {
    !rid.is_empty()
        && rid.len() <= MAX_RID
        && rid
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
}

/// What happened to one room.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Change {
    /// It was seen encrypted.
    seen: bool,
    /// It bears a sign of encryption.
    sign: bool,
    /// Answers taken back, for every account but for [`Why::NoKey`].
    back: Answers,
    /// Answers given after that.
    given: Answers,
}

/// What a memory learnt since it was asked last ([`Memory::take_changes`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    rooms: BTreeMap<String, Change>,
    /// Rooms are missing in the memory.
    incomplete: bool,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.rooms.is_empty() && !self.incomplete
    }

    /// Whether there is a file once they are saved.
    pub fn leave_a_file(&self) -> bool {
        let kept = |c: &Change| c.seen || c.sign || c.given.any();
        self.incomplete || self.rooms.values().any(kept)
    }

    /// How many rooms they are about.
    pub fn len(&self) -> usize {
        self.rooms.len()
    }

    /// Adds what came `later`.
    pub fn join(&mut self, later: Self) {
        self.incomplete |= later.incomplete;
        for (rid, l) in later.rooms {
            let c = self.rooms.entry(rid).or_default();
            c.seen |= l.seen;
            c.sign |= l.sign;
            c.back.add(l.back);
            c.given.take(l.back);
            c.given.add(l.given);
        }
    }
}

/// What is saved for one account of a server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Saved {
    /// The rooms seen encrypted by any account.
    pub rooms: BTreeSet<String>,
    /// The rooms with only a sign of encryption.
    pub signs: BTreeSet<String>,
    /// The account's own answers.
    pub answers: Answered,
    /// The answers of the server's other accounts, joined.
    pub others: Answered,
    /// Rooms are missing: the memory was full, or its file was damaged or
    /// lost.
    pub incomplete: bool,
}

/// See the module's text.
#[derive(Debug, Clone, Default)]
pub struct Memory {
    /// The account whose answers are in it.
    user: Option<String>,
    rooms: BTreeSet<String>,
    /// Rooms with a sign and no more, none of [`Self::rooms`].
    signs: BTreeSet<String>,
    answers: Answered,
    /// Where the server's other accounts agreed: only what is taken back from
    /// them when the encryption is back.
    others: Answered,
    incomplete: bool,
    /// There is a file and it could not be read yet.
    unread: bool,
    changes: Changes,
}

impl Memory {
    /// The account whose saved answers were added ([`Self::restore`]).
    pub fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }

    /// The rooms seen encrypted.
    pub fn rooms(&self) -> &BTreeSet<String> {
        &self.rooms
    }

    /// The account's answers.
    pub fn answers(&self) -> &Answered {
        &self.answers
    }

    /// The file of the server could not be read ([`Self::restore_unread`]).
    pub fn is_unread(&self) -> bool {
        self.unread
    }

    /// What changed since the last [`Self::take_changes`].
    pub fn changes(&self) -> &Changes {
        &self.changes
    }

    pub(crate) fn take_changes(&mut self) -> Changes {
        std::mem::take(&mut self.changes)
    }

    /// The room was seen encrypted once, bears a sign of it, or was answered
    /// for.
    pub fn holds(&self, rid: &str) -> bool {
        self.knows(rid) || self.answers.contains_key(rid)
    }

    fn knows(&self, rid: &str) -> bool {
        self.rooms.contains(rid) || self.signs.contains(rid)
    }

    fn is_full(&self) -> bool {
        self.rooms.len() + self.signs.len() >= MAX_ROOMS
    }

    /// Whether the person is asked before the room gets readable text: it was
    /// seen encrypted, or it cannot be said that it was not.
    pub fn asks(&self, rid: &str) -> bool {
        self.incomplete || self.unread || !usual(rid) || self.holds(rid)
    }

    pub fn answered(&self, rid: &str, why: Why) -> bool {
        self.answers.get(rid).is_some_and(|a| a.given(why))
    }

    fn change(&mut self, rid: &str) -> Option<&mut Change> {
        usual(rid).then(|| self.changes.rooms.entry(rid.to_owned()).or_default())
    }

    fn lacks_rooms(&mut self) {
        if !self.incomplete {
            tracing::warn!("too many encrypted rooms: a new one is not remembered");
            self.incomplete = true;
            self.changes.incomplete = true;
        }
    }

    fn set_user(&mut self, user: &str) {
        if self.user.as_deref().is_some_and(|u| u != user) {
            // The rooms are the server's, the answers the other person's.
            self.answers.clear();
            self.others.clear();
            for c in self.changes.rooms.values_mut() {
                c.given = Answers::default();
            }
        }
        self.user = Some(user.to_owned());
    }

    /// Adds what was saved for the server and its account `user`. Rooms seen
    /// before it are kept, the answers of another account are not.
    pub(crate) fn restore(&mut self, user: &str, saved: Saved) {
        self.set_user(user);
        self.unread = false;
        self.incomplete |= saved.incomplete;
        self.changes.incomplete |= saved.incomplete;
        for rid in saved.rooms {
            if self.signs.remove(&rid) || !self.is_full() {
                self.rooms.insert(rid);
            } else if !self.rooms.contains(&rid) {
                self.lacks_rooms();
            }
        }
        for rid in saved.signs {
            if self.knows(&rid) {
                continue;
            }
            if self.is_full() {
                self.lacks_rooms();
            } else {
                self.signs.insert(rid);
            }
        }
        for (into, from) in [
            (&mut self.answers, saved.answers),
            (&mut self.others, saved.others),
        ] {
            for (rid, mut a) in from {
                if let Some(c) = self.changes.rooms.get(&rid) {
                    a.take(c.back);
                }
                if a.any() {
                    into.entry(rid).or_default().add(a);
                }
            }
        }
    }

    /// What is saved for account `user` cannot be read now: any room may have
    /// been encrypted until [`Self::restore`].
    pub(crate) fn restore_unread(&mut self, user: &str) {
        self.set_user(user);
        self.unread = true;
    }

    /// The room was encrypted once.
    pub(crate) fn note(&mut self, rid: &str) {
        if !usual(rid) || self.rooms.contains(rid) {
            return;
        }
        if !self.signs.remove(rid) && self.is_full() {
            self.lacks_rooms();
            return;
        }
        self.rooms.insert(rid.to_owned());
        if let Some(c) = self.change(rid) {
            c.seen = true;
        }
    }

    /// Something of the room says that it may have been encrypted.
    pub(crate) fn note_sign(&mut self, rid: &str) {
        if !usual(rid) || self.knows(rid) {
            return;
        }
        if self.is_full() {
            self.lacks_rooms();
            return;
        }
        self.signs.insert(rid.to_owned());
        if let Some(c) = self.change(rid) {
            c.sign = true;
        }
    }

    /// The server says encryption is on: the next switch-off asks again.
    pub(crate) fn server_on(&mut self) {
        let rids: BTreeSet<String> = [&self.answers, &self.others]
            .into_iter()
            .flatten()
            .filter(|(_, a)| a.given(Why::ServerOff))
            .map(|(rid, _)| rid.clone())
            .collect();
        for rid in rids {
            self.take_back(&rid, Why::ServerOff);
        }
    }

    /// The answer `why` of the room no longer holds, for no account where the
    /// room or the server is encrypted again.
    pub(crate) fn take_back(&mut self, rid: &str, why: Why) {
        let mut what = Answers::default();
        *what.of(why) = true;
        let mut any = false;
        for (list, what) in [(&mut self.answers, what), (&mut self.others, what.shared())] {
            if let Some(a) = list.get_mut(rid) {
                let was = *a;
                a.take(what);
                any |= *a != was;
                if !a.any() {
                    list.remove(rid);
                }
            }
        }
        // Until the file is read, somebody may have answered.
        if (any || self.unread || self.user.is_none())
            && let Some(c) = self.change(rid)
        {
            c.back.add(what);
            c.given.take(what);
        }
    }

    /// The person agreed to write readable text in the room. Kept also while
    /// the memory is full; of a room with an unusual id only until the end of
    /// the process.
    pub(crate) fn answer(&mut self, rid: &str, why: Why) {
        let a = self.answers.entry(rid.to_owned()).or_default();
        if !std::mem::replace(a.of(why), true)
            && let Some(c) = self.change(rid)
        {
            *c.given.of(why) = true;
        }
    }
}

/// The directory of the files in the config directory.
const DIR: &str = "encrypted-rooms";
/// A file past this size is not one of ours.
const MAX_FILE: u64 = 32 * 1024 * 1024;
/// The most that is written: [`MAX_ROOMS`] ids of [`MAX_RID`] bytes take 7 MB.
const MAX_SAVED: usize = 16 * 1024 * 1024;
/// Held while a file is read, joined and replaced.
const LOCK: &str = ".lock";
/// How long a save waits for another process of the app.
const LOCK_WAIT: Duration = Duration::from_secs(1);

/// One server's file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct File {
    /// The rooms seen encrypted by any account.
    rooms: BTreeSet<String>,
    /// The rooms with only a sign of encryption.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    signs: BTreeSet<String>,
    /// The answers by account.
    users: BTreeMap<String, Answered>,
    /// See [`Saved::incomplete`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    incomplete: bool,
}

impl File {
    /// What was read, with every room in its place and within the bounds.
    fn tidy(mut self) -> Self {
        for answers in self.users.values_mut() {
            answers.retain(|rid, a| a.any() && usual(rid));
        }
        self.users.retain(|_, a| !a.is_empty());
        self.rooms.retain(|rid| usual(rid));
        self.signs
            .retain(|rid| usual(rid) && !self.rooms.contains(rid));
        while self.rooms.len() + self.signs.len() > MAX_ROOMS {
            if self.signs.pop_last().is_none() {
                self.rooms.pop_last();
            }
            self.incomplete = true;
        }
        self
    }

    fn join(&mut self, user: &str, changes: &Changes) {
        self.incomplete |= changes.incomplete;
        for (rid, c) in &changes.rooms {
            if (c.seen || c.sign) && !self.rooms.contains(rid) {
                let known = self.signs.contains(rid);
                if !known && self.rooms.len() + self.signs.len() >= MAX_ROOMS {
                    self.incomplete = true;
                } else if c.seen {
                    self.signs.remove(rid);
                    self.rooms.insert(rid.clone());
                } else {
                    self.signs.insert(rid.clone());
                }
            }
            for (who, answers) in &mut self.users {
                if let Some(a) = answers.get_mut(rid) {
                    a.take(if who == user { c.back } else { c.back.shared() });
                    if !a.any() {
                        answers.remove(rid);
                    }
                }
            }
            if c.given.any() {
                let own = self.users.entry(user.to_owned()).or_default();
                own.entry(rid.clone()).or_default().add(c.given);
            }
        }
        self.users.retain(|_, a| !a.is_empty());
    }
}

/// The files, one per server of the config.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// In the config directory `config_dir`.
    pub fn new(config_dir: &Path) -> Self {
        Self {
            dir: config_dir.join(DIR),
        }
    }

    pub fn path(&self, server: &ServerId) -> PathBuf {
        crate::cache::server_dir(&self.dir, server).with_extension("json")
    }

    /// Runs `f` while no other process changes a file. Where the file system
    /// has no locks it runs without one.
    fn locked<T>(&self, f: impl FnOnce() -> Result<T, ConfigError>) -> Result<T, ConfigError> {
        let path = self.dir.join(LOCK);
        let io = |source| ConfigError::Io {
            path: path.clone(),
            source,
        };
        std::fs::create_dir_all(&self.dir).map_err(io)?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(io)?;
        let until = Instant::now() + LOCK_WAIT;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    return Err(io(std::io::ErrorKind::WouldBlock.into()));
                }
                Err(std::fs::TryLockError::Error(e)) => {
                    tracing::debug!(error = %e, "no lock for the remembered encrypted rooms");
                    break;
                }
            }
        }
        f()
    }

    /// The file; an empty one where there is none. An error: it cannot be read
    /// now, and nothing may be written over it. The second value: it was read
    /// and cannot be understood.
    fn read(&self, server: &ServerId) -> Result<(File, bool), ConfigError> {
        let path = self.path(server);
        let mut bytes = Vec::new();
        match std::fs::File::open(&path).and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut bytes))
        {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok((File::default(), false));
            }
            Err(source) => return Err(ConfigError::Io { path, source }),
        }
        let file = (bytes.len() as u64 <= MAX_FILE)
            .then(|| serde_json::from_slice::<File>(&bytes).ok())
            .flatten();
        Ok(match file {
            Some(f) => (f.tidy(), false),
            None => (
                File {
                    incomplete: true,
                    ..File::default()
                },
                true,
            ),
        })
    }

    /// [`Self::read`] under the lock; a damaged file is kept aside and one that
    /// says so takes its place.
    fn read_mended(&self, server: &ServerId) -> Result<File, ConfigError> {
        let (file, damaged) = self.read(server)?;
        if damaged {
            let path = self.path(server);
            let mut aside = path.clone().into_os_string();
            aside.push(format!(".broken-{}", chrono::Utc::now().timestamp()));
            tracing::warn!(path = %path.display(), "the remembered encrypted rooms are damaged: unknown rooms ask");
            // Copied, not moved: at no moment does the file seem to be none.
            std::fs::copy(&path, &aside).map_err(|source| ConfigError::Io {
                path: path.clone(),
                source,
            })?;
            write(&path, &file)?;
        }
        Ok(file)
    }

    /// What is saved for `user`. An error: there is something and it cannot be
    /// read now.
    pub fn load(&self, server: &ServerId, user: &str) -> Result<Saved, ConfigError> {
        let mut file = match self.read(server)? {
            (f, false) => f,
            (_, true) => self.locked(|| self.read_mended(server))?,
        };
        let answers = file.users.remove(user).unwrap_or_default();
        let mut others = Answered::new();
        for (rid, a) in file.users.into_values().flatten() {
            others.entry(rid).or_default().add(a.shared());
        }
        others.retain(|_, a| a.any());
        Ok(Saved {
            rooms: file.rooms,
            signs: file.signs,
            answers,
            others,
            incomplete: file.incomplete,
        })
    }

    /// Whether the server has no file. `false` where that cannot be told.
    pub fn is_missing(&self, server: &ServerId) -> bool {
        matches!(self.path(server).try_exists(), Ok(false))
    }

    /// Joins what account `user` learnt into what stands in the file by now.
    pub fn save(
        &self,
        server: &ServerId,
        user: &str,
        changes: &Changes,
    ) -> Result<(), ConfigError> {
        if changes.is_empty() {
            return Ok(());
        }
        self.locked(|| {
            let was = self.read_mended(server)?;
            let mut file = was.clone();
            file.join(user, changes);
            if file == was {
                return Ok(());
            }
            write(&self.path(server), &file)
        })
    }

    /// Removes the files of servers the config does not have: their server was
    /// removed, and the app ended before its file was. `configured` is asked
    /// after the files were listed, so a server added meanwhile keeps its
    /// file; `None` removes nothing.
    pub fn sweep(
        &self,
        configured: impl FnOnce() -> Option<Vec<ServerId>>,
    ) -> Result<(), ConfigError> {
        let io = |path: &Path, source| ConfigError::Io {
            path: path.to_owned(),
            source,
        };
        let listed: Vec<PathBuf> = match std::fs::read_dir(&self.dir) {
            Ok(r) => r.flatten().map(|e| e.path()).collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(io(&self.dir, e)),
        };
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
        // A server's file, a damaged one kept aside, one a write left behind.
        let files: Vec<(PathBuf, String)> = listed
            .into_iter()
            .filter_map(|p| name(&p).map(|n| (p, n)))
            .filter(|(_, n)| n.contains(".json"))
            .collect();
        if files.is_empty() {
            return Ok(());
        }
        let Some(servers) = configured() else {
            return Ok(());
        };
        let known: Vec<String> = servers.iter().filter_map(|s| name(&self.path(s))).collect();
        for (path, n) in files {
            let n = n.strip_prefix('.').unwrap_or(&n);
            if known.iter().any(|k| n.starts_with(k.as_str())) {
                continue;
            }
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(&path, e)),
                _ => {}
            }
        }
        Ok(())
    }

    /// Removes the server's file: the server left the app.
    pub fn remove(&self, server: &ServerId) -> Result<(), ConfigError> {
        let path = self.path(server);
        if matches!(std::fs::symlink_metadata(&path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(());
        }
        self.locked(|| match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(ConfigError::Io {
                path: path.clone(),
                source: e,
            }),
            _ => Ok(()),
        })
    }
}

/// Replaces the file, never by one that would not be read back.
fn write(path: &Path, file: &File) -> Result<(), ConfigError> {
    let io = |source| ConfigError::Io {
        path: path.to_owned(),
        source,
    };
    let bytes = serde_json::to_vec(file).map_err(|e| io(e.into()))?;
    if bytes.len() > MAX_SAVED {
        return Err(io(std::io::ErrorKind::FileTooLarge.into()));
    }
    write_atomic(path, &bytes)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn answers(list: &[(&str, &[Why])]) -> Answered {
        list.iter()
            .map(|(rid, why)| {
                let mut a = Answers::default();
                for w in *why {
                    *a.of(*w) = true;
                }
                ((*rid).to_owned(), a)
            })
            .collect()
    }

    fn saved(rooms: &[&str], own: &[(&str, &[Why])]) -> Saved {
        Saved {
            rooms: rooms.iter().map(|r| (*r).to_owned()).collect(),
            answers: answers(own),
            ..Saved::default()
        }
    }

    /// The memory of account `user` as it starts from `store`.
    fn start(store: &Store, sid: &ServerId, user: &str) -> Memory {
        let mut m = Memory::default();
        m.restore(user, store.load(sid, user).unwrap());
        m
    }

    fn save(store: &Store, sid: &ServerId, m: &mut Memory) {
        let user = m.user().unwrap().to_owned();
        store.save(sid, &user, &m.take_changes()).unwrap();
        assert!(m.changes().is_empty());
    }

    fn sid() -> ServerId {
        ServerId("s".into())
    }

    /// Rooms are the server's, answers each account's own: a second account
    /// is asked for itself, and a room encrypted again asks both.
    #[test]
    fn the_file_keeps_the_rooms_and_each_accounts_answers() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let mut one = start(&store, &sid(), "u1");
        one.note("r1");
        one.note("r2");
        one.answer("r1", Why::RoomOff);
        one.answer("r1", Why::NoKey);
        save(&store, &sid(), &mut one);
        let mut two = start(&store, &sid(), "u2");
        assert!(two.holds("r1") && two.holds("r2"));
        assert!(Why::ALL.iter().all(|w| !two.answered("r1", *w)));
        two.answer("r2", Why::RoomOff);
        two.note("r3");
        save(&store, &sid(), &mut two);
        let l = store.load(&sid(), "u1").unwrap();
        assert_eq!(l.rooms.len(), 3);
        assert_eq!(l.answers, answers(&[("r1", &[Why::RoomOff, Why::NoKey])]));
        // Encrypted again, seen by the second account: no answer to the
        // switch-off holds, the first one's own key is its own matter.
        let mut two = start(&store, &sid(), "u2");
        two.take_back("r1", Why::RoomOff);
        two.take_back("r1", Why::NoKey);
        save(&store, &sid(), &mut two);
        let l = store.load(&sid(), "u1").unwrap();
        assert_eq!(l.answers, answers(&[("r1", &[Why::NoKey])]));
        // Only the server that left goes.
        let other = ServerId("other".into());
        store.save(&other, "u1", &one.changes).unwrap();
        let mut o = start(&store, &other, "u1");
        o.note("x");
        save(&store, &other, &mut o);
        store.remove(&sid()).unwrap();
        store.remove(&sid()).unwrap();
        assert_eq!(store.load(&sid(), "u1").unwrap(), Saved::default());
        assert_eq!(store.load(&other, "u1").unwrap().rooms.len(), 1);
    }

    /// Unknown members are skipped, and an answer alone does not say that its
    /// room was seen encrypted, or that another account has to be asked there.
    #[test]
    fn an_answer_alone_is_no_encrypted_room() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        std::fs::create_dir_all(&store.dir).unwrap();
        std::fs::write(
            store.path(&sid()),
            br#"{"later": 1, "users": {"u": {"r": {"no_key": true, "more": [1]}, "s": {}}}}"#,
        )
        .unwrap();
        let own: &[(&str, &[Why])] = &[("r", &[Why::NoKey])];
        assert_eq!(store.load(&sid(), "u").unwrap(), saved(&[], own));
        assert_eq!(store.load(&sid(), "v").unwrap(), saved(&[], &[]));
        let mut m = start(&store, &sid(), "v");
        m.note("t");
        save(&store, &sid(), &mut m);
        let l = store.load(&sid(), "u").unwrap();
        assert_eq!(l, saved(&["t"], own));
    }

    /// Whatever a workspace holds, the file is read back whole.
    #[test]
    fn what_is_written_can_be_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let mut m = start(&store, &sid(), "u");
        for i in 0..23_000 {
            m.note(&format!("{i:0>5}{}", "\u{1}".repeat(250)));
            m.note(&format!("{i}{}", "\"".repeat(100)));
        }
        assert!(m.rooms().is_empty(), "no id Rocket.Chat makes");
        assert!(m.asks(&"\u{1}".repeat(17)), "its room asks all the same");
        assert!(!m.asks("GENERAL"));
        for i in 0..=MAX_ROOMS {
            m.note(&format!("{i:0>MAX_RID$}"));
        }
        save(&store, &sid(), &mut m);
        let size = std::fs::metadata(store.path(&sid())).unwrap().len();
        assert!(size < MAX_SAVED as u64, "{size}");
        let l = store.load(&sid(), "u").unwrap();
        assert_eq!(l.rooms.len(), MAX_ROOMS);
        assert!(l.incomplete);
    }

    /// Nothing larger than what is read takes the place of a readable file.
    #[test]
    fn a_file_too_large_to_be_read_is_not_written() {
        const { assert!((MAX_SAVED as u64) < MAX_FILE) };
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let mut m = start(&store, &sid(), "u");
        m.note("r");
        save(&store, &sid(), &mut m);
        let huge = "u".repeat(MAX_SAVED);
        m.answer("r", Why::RoomOff);
        assert!(store.save(&sid(), &huge, m.changes()).is_err());
        assert_eq!(store.load(&sid(), "u").unwrap(), saved(&["r"], &[]));
    }

    /// Full: nothing is dropped, the file says so, a room that is not
    /// remembered asks, and the yes to it is kept.
    #[test]
    fn a_full_memory_asks_and_keeps_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let mut m = start(&store, &sid(), "u");
        for i in 0..MAX_ROOMS {
            m.note(&i.to_string());
        }
        assert!(!m.asks("plain"));
        m.note("more");
        assert_eq!(m.rooms().len(), MAX_ROOMS);
        assert!(m.holds("0") && !m.holds("more"));
        assert!(m.asks("more") && m.asks("plain"));
        m.answer("plain", Why::RoomOff);
        save(&store, &sid(), &mut m);
        let m = start(&store, &sid(), "u");
        assert!(m.asks("more") && m.asks("another"));
        assert!(m.answered("plain", Why::RoomOff));
    }

    /// Damaged: kept aside, and the new file says that rooms are missing.
    #[test]
    fn a_damaged_file_is_kept_aside_and_unknown_rooms_ask() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let mut m = start(&store, &sid(), "u");
        m.note("r");
        save(&store, &sid(), &mut m);
        let damaged = b"{\"users\": 7";
        std::fs::write(store.path(&sid()), damaged).unwrap();
        assert!(store.load(&sid(), "u").unwrap().incomplete);
        let aside: Vec<_> = std::fs::read_dir(&store.dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.to_string_lossy().contains(".broken-"))
            .collect();
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read(&aside[0]).unwrap(), damaged);
        for _ in 0..2 {
            let mut m = start(&store, &sid(), "u");
            assert!(m.asks("r") && m.asks("plain"));
            m.note("n");
            save(&store, &sid(), &mut m);
        }
        assert_eq!(store.load(&sid(), "u").unwrap().rooms.len(), 1);
    }

    /// A file that cannot be opened now is neither "none" nor damaged.
    #[test]
    fn a_file_that_cannot_be_read_now_is_not_saved_over() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let mut m = start(&store, &sid(), "u");
        m.note("r");
        save(&store, &sid(), &mut m);
        // Something that cannot be read stands in its place for a while.
        let (path, away) = (store.path(&sid()), dir.path().join("away"));
        std::fs::rename(&path, &away).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(store.load(&sid(), "u").is_err());
        let mut m = Memory::default();
        m.restore_unread("u");
        assert!(m.is_unread() && m.asks("r") && m.asks("plain"));
        m.note("n");
        m.answer("plain", Why::RoomOff);
        let changes = m.take_changes();
        assert!(store.save(&sid(), "u", &changes).is_err());
        assert!(path.is_dir());
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&away, &path).unwrap();
        store.save(&sid(), "u", &changes).unwrap();
        m.restore("u", store.load(&sid(), "u").unwrap());
        assert!(m.holds("r") && m.holds("n") && !m.asks("other"));
        assert!(m.answered("plain", Why::RoomOff));
    }

    /// Two processes started from the same file, each with its own rooms, one
    /// after the other and at the same moment.
    #[test]
    fn two_processes_lose_no_room() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let ids = |n: usize| (0..40).map(move |i| format!("p{n}r{i}"));
        std::thread::scope(|s| {
            for n in 0..4 {
                let store = store.clone();
                s.spawn(move || {
                    let mut m = start(&store, &sid(), "u");
                    for rid in ids(n) {
                        m.note(&rid);
                        let c = m.take_changes();
                        while store.save(&sid(), "u", &c).is_err() {}
                    }
                });
            }
        });
        let rooms = store.load(&sid(), "u").unwrap().rooms;
        assert!((0..4).flat_map(ids).all(|rid| rooms.contains(&rid)));
        assert_eq!(rooms.len(), 160);
    }

    #[test]
    fn an_answer_holds_until_the_encryption_is_back() {
        let mut m = Memory::default();
        m.restore("u", Saved::default());
        m.note("r");
        m.note("k");
        for why in Why::ALL {
            assert!(!m.answered("r", why));
            m.answer("r", why);
            assert!(m.answered("r", why) && !m.answered("k", why));
        }
        let _ = m.take_changes();
        m.note("r");
        m.answer("r", Why::NoKey);
        m.take_back("k", Why::RoomOff);
        assert!(m.changes().is_empty(), "nothing changed");
        m.take_back("r", Why::RoomOff);
        assert!(!m.answered("r", Why::RoomOff));
        assert!(m.answered("r", Why::ServerOff) && m.answered("r", Why::NoKey));
        m.server_on();
        assert!(!m.answered("r", Why::ServerOff) && m.answered("r", Why::NoKey));
        m.take_back("r", Why::NoKey);
        assert!(!m.answered("r", Why::NoKey) && m.holds("r"));
        assert_eq!(m.changes().len(), 1);
    }

    /// Changes that wait for the disk are joined: the last word on an answer
    /// counts, whatever was between.
    #[test]
    fn waiting_changes_are_joined_in_their_order() {
        let mut m = Memory::default();
        m.restore("u", Saved::default());
        m.note("r");
        let mut all = m.take_changes();
        for on in [false, true, false, true] {
            if on {
                m.take_back("r", Why::RoomOff);
            } else {
                m.answer("r", Why::RoomOff);
            }
            all.join(m.take_changes());
            let mut f = File::default();
            f.join("u", &all);
            assert!(f.rooms.contains("r"));
            assert_eq!(f.users.contains_key("u"), !on);
        }
    }

    /// A sign is kept apart from a room seen encrypted, over a restart and for
    /// every account, until the room is seen so.
    #[test]
    fn a_sign_is_kept_apart() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let mut m = start(&store, &sid(), "u");
        m.note_sign("r");
        m.note_sign("s");
        m.answer("r", Why::RoomOff);
        assert!(m.changes().leave_a_file());
        save(&store, &sid(), &mut m);
        let mut m = start(&store, &sid(), "v");
        assert!(m.rooms().is_empty() && m.asks("r") && m.asks("s"));
        m.note("s");
        m.note_sign("s");
        save(&store, &sid(), &mut m);
        let mut m = start(&store, &sid(), "u");
        assert!(m.rooms().iter().eq(["s"]) && m.answered("r", Why::RoomOff));
        assert!(m.signs.iter().eq(["r"]));
        // An older look at the file brings the sign back over nothing.
        m.note_sign("s");
        assert!(m.changes().is_empty());
        let mut f = File::default();
        f.join("u", &one_change("s", true));
        f.join("u", &one_change("s", false));
        assert!(f.rooms.contains("s") && f.signs.is_empty());
        // Both fill the one memory; a sign gives its place to its own room.
        let mut m = Memory::default();
        for i in 0..MAX_ROOMS {
            m.note_sign(&i.to_string());
        }
        m.note("0");
        assert!(!m.asks("plain") && m.rooms().len() == 1);
        m.note_sign("more");
        assert!(m.asks("plain") && !m.holds("more"));
    }

    fn one_change(rid: &str, seen: bool) -> Changes {
        let mut m = Memory::default();
        if seen {
            m.note(rid)
        } else {
            m.note_sign(rid)
        }
        m.take_changes()
    }

    /// Changes that only end answers make no file.
    #[test]
    fn only_what_is_kept_leaves_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let mut m = Memory::default();
        m.take_back("r", Why::RoomOff);
        let c = m.take_changes();
        assert!(!c.is_empty() && !c.leave_a_file());
        store.save(&sid(), "u", &c).unwrap();
        assert!(!store.path(&sid()).exists());
        m.answer("r", Why::RoomOff);
        assert!(m.changes().leave_a_file());
    }

    /// What one person agreed to is not saved as another's.
    #[test]
    fn an_answer_not_saved_yet_stays_with_its_person() {
        let mut m = Memory::default();
        m.restore("u1", Saved::default());
        m.note("r");
        m.answer("r", Why::RoomOff);
        m.restore("u2", Saved::default());
        let mut f = File::default();
        f.join("u2", &m.take_changes());
        assert!(f.rooms.contains("r") && f.users.is_empty());
    }

    /// The encryption is back before the file was read, or before it is known
    /// who signs in: the saved answer ends all the same.
    #[test]
    fn an_answer_that_is_not_read_yet_is_taken_back_too() {
        for unread in [true, false] {
            let mut m = Memory::default();
            if unread {
                m.restore_unread("u");
            }
            m.take_back("r", Why::RoomOff);
            m.restore("u", saved(&["r"], &[("r", &[Why::RoomOff])]));
            assert!(!m.answered("r", Why::RoomOff), "{unread}");
            let mut f = File::default();
            f.users
                .insert("u".into(), answers(&[("r", &[Why::RoomOff])]));
            f.join("u", &m.take_changes());
            assert!(f.users.is_empty(), "{unread}");
        }
    }

    /// That rooms are missing is written down again, also where the file that
    /// said so is gone by then.
    #[test]
    fn missing_rooms_are_said_again() {
        let mut m = Memory::default();
        let lost = Saved {
            incomplete: true,
            ..Saved::default()
        };
        m.restore("u", lost);
        assert!(m.changes().leave_a_file());
        let mut f = File::default();
        f.join("u", &m.take_changes());
        assert!(f.incomplete);
    }

    /// Ids no server makes are not taken from a file either.
    #[test]
    fn a_file_with_unusual_ids_is_read_without_them() {
        let bad = ["", "a b", "x\"y"];
        let mut f = File::default();
        for rid in bad.into_iter().chain(["r"]) {
            f.rooms.insert(rid.to_owned());
        }
        for rid in bad.into_iter().chain(["s"]) {
            f.signs.insert(rid.to_owned());
        }
        let f = f.tidy();
        assert!(f.rooms.iter().eq(["r"]) && f.signs.iter().eq(["s"]));
    }

    #[test]
    fn another_account_keeps_the_rooms_and_not_the_answers() {
        let mut m = Memory::default();
        m.note("seen");
        m.restore("u1", saved(&["kept"], &[("kept", &[Why::RoomOff])]));
        assert!(m.holds("seen") && m.answered("kept", Why::RoomOff));
        m.restore("u2", saved(&["other"], &[]));
        assert_eq!(m.user(), Some("u2"));
        assert!(m.holds("seen") && m.holds("kept") && m.holds("other"));
        assert!(!m.answered("kept", Why::RoomOff));
    }
}
