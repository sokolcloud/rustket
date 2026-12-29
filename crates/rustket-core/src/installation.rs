//! Which installation an entry of the settings is of. The settings may be
//! shared by several computers; what one of them has in its secret store is not.
//! So an entry about a saved token or a file of this computer names the
//! installation that wrote it ([`AccountMark`], [`owed_by`], [`ToDelete`]), and
//! another one neither follows nor drops it before it is old
//! ([`FOREIGN_KEPT`]).
//!
//! The whole file is written from the memory of one program, but the notes of
//! others in it as the file has them at that moment
//! (`AppConfig::take_foreign_notes`): what another one has dropped or noted
//! since this program started stays so. It holds for programs that see each
//! other's writes. A version before the notes writes them back as it read them;
//! of two saves at the same moment, or of two copies that a folder's
//! synchronisation brings together, one loses its notes.
//!
//! The id lies beside the secret file, not in the settings. A file that cannot
//! be read, or holds no id, is left as it is: then this installation has none,
//! and no entry counts as its own.

use std::collections::HashSet;
use std::hash::Hash;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::ServerId;

/// The id's file, in the directory of the secret file.
pub const FILE: &str = "installation";
/// How long an entry of another installation is kept, in seconds: twice as long
/// as the one that wrote it works with it.
pub const FOREIGN_KEPT: i64 = 60 * 24 * 3600;
/// Age at which an installation writes the time of its own [`ToDelete`] anew,
/// in seconds: whatever it still lists stays for the others half of
/// [`FOREIGN_KEPT`] at least after its last run.
pub(crate) const OWN_RENEWED: i64 = FOREIGN_KEPT / 2;
const ID_LEN: usize = 17;

/// The id in `dir`; `Ok(None)`: none was made yet. An error says why it cannot
/// be used.
pub fn read(dir: &Path) -> Result<Option<String>, String> {
    let bytes = match std::fs::read(dir.join(FILE)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let id = std::str::from_utf8(&bytes).unwrap_or_default().trim();
    if id.len() == ID_LEN && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Ok(Some(id.to_owned()))
    } else {
        Err("no id in the file".into())
    }
}

/// The id in `dir`, made when there is none.
pub fn read_or_make(dir: &Path) -> Result<String, String> {
    if let Some(id) = read(dir)? {
        return Ok(id);
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let id = rocketchat::ids::random_id_len(ID_LEN);
    // What another process has written meanwhile counts for both.
    crate::config::write_new(&dir.join(FILE), id.as_bytes()).map_err(|e| e.to_string())?;
    read(dir)?.ok_or_else(|| "the file is gone".into())
}

/// What one installation noted about the account `user_id` of a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AccountMark {
    pub installation: String,
    pub user_id: String,
    /// Seconds since 1970.
    pub at: i64,
}

/// What one installation has still to delete on its computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct ToDelete {
    pub installation: String,
    /// Its last change, in seconds since 1970, or a later time at which it
    /// still stood ([`OWN_RENEWED`]).
    pub at: i64,
    /// `AppConfig::pending_secret_deletions`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<String>,
    /// `AppConfig::removed_servers`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<ServerId>,
}

/// Notes `mark` in place of the one its installation had.
pub(crate) fn put(marks: &mut Vec<AccountMark>, mark: AccountMark) {
    marks.retain(|m| m.installation != mark.installation);
    marks.push(mark);
}

/// The mark of the installation `own` about `user_id`.
pub(crate) fn find<'a>(
    marks: &'a [AccountMark],
    own: Option<&str>,
    user_id: &str,
) -> Option<&'a AccountMark> {
    let is_own = |m: &AccountMark| own == Some(m.installation.as_str());
    marks.iter().find(|m| is_own(m) && m.user_id == user_id)
}

/// Whether the installation `own` noted `user_id`.
pub(crate) fn has(marks: &[AccountMark], own: Option<&str>, user_id: &str) -> bool {
    find(marks, own, user_id).is_some()
}

/// Drops the marks of `own`; whether there were any.
pub(crate) fn drop_own(marks: &mut Vec<AccountMark>, own: Option<&str>) -> bool {
    let before = marks.len();
    marks.retain(|m| own != Some(m.installation.as_str()));
    marks.len() != before
}

/// Drops the marks of others that are too old at `now`; whether there were any.
pub(crate) fn drop_old(marks: &mut Vec<AccountMark>, own: Option<&str>, now: i64) -> bool {
    let before = marks.len();
    marks.retain(|m| own == Some(m.installation.as_str()) || !is_old(m.at, now));
    marks.len() != before
}

/// Puts `on_disk`, what the file has now, in place of the notes of others in
/// `notes`; the `own` ones stay as they are here. A note that is `old` comes
/// only if it is here too.
pub(crate) fn take_foreign<T: Clone + Eq + Hash>(
    notes: &mut Vec<T>,
    mut on_disk: Vec<T>,
    own: impl Fn(&T) -> bool,
    old: impl Fn(&T) -> bool,
) {
    let here: HashSet<&T> = notes.iter().collect();
    on_disk.retain(|n| !own(n) && (!old(n) || here.contains(n)));
    let there: HashSet<&T> = on_disk.iter().collect();
    notes.retain(|n| own(n) || there.contains(n));
    let mut here: HashSet<T> = notes.iter().cloned().collect();
    on_disk.retain(|n| here.insert(n.clone()));
    notes.append(&mut on_disk);
}

pub(crate) fn is_old(at: i64, now: i64) -> bool {
    now.saturating_sub(at) >= FOREIGN_KEPT
}

/// The last part of the name of an owed sign-out
/// (`AppConfig::owed_revocations`), asked for at `at` by `installation`.
pub fn owed_name(at: i64, installation: &str) -> String {
    format!("{at}-{installation}-{}", rocketchat::ids::random_id())
}

/// When the sign-out of `key` was asked for, in seconds since 1970.
pub fn owed_since(key: &str) -> i64 {
    let first = last_part(key).split('-').next();
    first.and_then(|at| at.parse().ok()).unwrap_or(0)
}

/// The installation that owes the sign-out of `key`.
pub fn owed_by(key: &str) -> Option<&str> {
    let mut parts = last_part(key).split('-').skip(1);
    let installation = parts.next()?;
    parts.next().map(|_| installation)
}

fn last_part(key: &str) -> &str {
    key.rsplit(':').next().unwrap_or_default()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_id_is_made_once_and_a_file_without_one_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().join("data");
        assert_eq!(read(&dir), Ok(None));
        let id = read_or_make(&dir).unwrap();
        assert_eq!(read(&dir), Ok(Some(id.clone())));
        assert_eq!(read_or_make(&dir), Ok(id));
        for bad in ["", "too short", "seventeen-letters", "\u{fffd}"] {
            std::fs::write(dir.join(FILE), bad).unwrap();
            assert!(read(&dir).is_err() && read_or_make(&dir).is_err(), "{bad}");
            assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), bad);
        }
        std::fs::remove_file(dir.join(FILE)).unwrap();
        std::fs::create_dir(dir.join(FILE)).unwrap();
        assert!(read_or_make(&dir).is_err(), "cannot be read");
    }

    /// Processes that start at once end up with the same id.
    #[test]
    fn the_id_is_the_same_for_all_who_make_it_at_once() {
        for _ in 0..300 {
            let dir = tempfile::tempdir().unwrap();
            let gate = std::sync::Barrier::new(4);
            let made: Vec<_> = std::thread::scope(|s| {
                let make = || {
                    gate.wait();
                    read_or_make(dir.path()).unwrap()
                };
                let threads: Vec<_> = (0..4).map(|_| s.spawn(make)).collect();
                threads.into_iter().map(|t| t.join().unwrap()).collect()
            });
            let id = read(dir.path()).unwrap().unwrap();
            assert!(made.iter().all(|m| *m == id), "{made:?} {id}");
        }
    }

    /// A damaged file can hold any number of notes: the work grows with their
    /// number, not with its square.
    #[test]
    fn many_notes_are_not_compared_each_with_each() {
        use std::cell::Cell;
        thread_local!(static COMPARED: Cell<usize> = const { Cell::new(0) });

        #[derive(Debug, Clone, Eq)]
        struct Note(usize);
        impl PartialEq for Note {
            fn eq(&self, other: &Self) -> bool {
                COMPARED.set(COMPARED.get() + 1);
                self.0 == other.0
            }
        }
        impl Hash for Note {
            fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
                self.0.hash(state);
            }
        }

        const N: usize = 1000;
        // Half of them on both sides, each twice in the file; every tenth is
        // its own, the multiples of seven are old.
        let mut notes: Vec<_> = (0..N).map(Note).collect();
        let on_disk = (N / 2..N / 2 + N).flat_map(|i| [Note(i), Note(i)]);
        let own = |n: &Note| n.0.is_multiple_of(10);
        let old = |n: &Note| n.0.is_multiple_of(7);
        take_foreign(&mut notes, on_disk.collect(), own, old);
        assert!(COMPARED.get() < 10 * N, "{}", COMPARED.get());

        let kept = (0..N).filter(|i| i % 10 == 0 || *i >= N / 2);
        let new = (N..N / 2 + N).filter(|i| i % 10 != 0 && i % 7 != 0);
        let kept: Vec<_> = kept.chain(new).collect();
        assert_eq!(notes.iter().map(|n| n.0).collect::<Vec<_>>(), kept);
    }

    #[test]
    fn the_name_of_an_owed_sign_out() {
        let key = format!("rustket-revoke:[::1]:U1:{}", owed_name(42, "here"));
        assert_eq!((owed_since(&key), owed_by(&key)), (42, Some("here")));
        for foreign in ["rustket-revoke:h:U1:42-x", "", "x"] {
            assert_eq!(owed_by(foreign), None, "{foreign}");
        }
        assert_eq!(owed_since("rustket-revoke:h:U1:42-x"), 42);
    }
}
