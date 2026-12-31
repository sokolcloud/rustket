//! Looks at an account's saved data (the offline cache) from outside the
//! facade, and waits for what a test needs of it. Every look opens the
//! database anew, read-only (but [`writes_ended`]), and closes it, so that nothing
//! here holds the file across a facade call (Windows would refuse its
//! deletion).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustket_core::ServerId;
use rustket_core::cache::{FILE_NAME, SCHEMA_VERSION, TimelineKey, server_dir};
use rustket_ffi::HostDirs;

use super::mock_rc::{UID, WAIT};

/// The account's offline cache directory.
pub fn saved_dir(dirs: &HostDirs, sid: &str) -> PathBuf {
    server_dir(
        &Path::new(&dirs.data_dir).join("offline"),
        &ServerId(sid.to_owned()),
    )
}

/// Waits (at most [`WAIT`]) until no write to the saved data of `sid` is under
/// way. A text can stand in the database's log before the write that brings it
/// has ended: a copy made then opens without it. Asks for the write lock, and
/// writes nothing.
pub fn writes_ended(dirs: &HostDirs, sid: &str) {
    use rusqlite::OpenFlags;

    let path = saved_dir(dirs, sid).join(FILE_NAME);
    if !path.exists() {
        return;
    }
    let conn = rusqlite::Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap();
    conn.busy_timeout(WAIT).unwrap();
    conn.execute_batch("BEGIN IMMEDIATE; ROLLBACK").unwrap();
}

/// Copies `from` into `to`, an empty directory of the test's own, as another
/// process would find it. The process that still runs may lock a part of its
/// database, which Windows then copies not at all, and may put the log into the
/// database and delete it: then what was copied before belongs to another
/// state, and all of it is copied again.
pub fn copy_dir(from: &Path, to: &Path) {
    let deadline = Instant::now() + WAIT;
    while let Err((path, err)) = try_copy(from, to) {
        let passing = err.kind() == std::io::ErrorKind::NotFound
            || cfg!(windows) && err.raw_os_error() == Some(33);
        assert!(
            passing && Instant::now() < deadline,
            "{}: {err}",
            path.display()
        );
        std::fs::remove_dir_all(to).unwrap();
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn try_copy(from: &Path, to: &Path) -> Result<(), (PathBuf, std::io::Error)> {
    let at = |path: &Path| {
        let path = path.to_owned();
        move |err| (path, err)
    };
    std::fs::create_dir_all(to).map_err(at(to))?;
    for e in std::fs::read_dir(from).map_err(at(from))? {
        let e = e.map_err(at(from))?;
        let (path, to) = (e.path(), to.join(e.file_name()));
        if e.file_type().map_err(at(&path))?.is_dir() {
            try_copy(&path, &to)?;
        } else {
            std::fs::copy(&path, &to).map_err(at(&path))?;
        }
    }
    Ok(())
}

/// A read-only connection to the saved data in `dir`, once it is a complete
/// cache of user `uid`: the schema at the core's version and the user's
/// marker, the last thing the core's open writes (`CacheDb::try_open`).
/// Never creates, migrates or writes. `Err` says what the look saw (never
/// the marker's value).
pub fn complete_cache(dir: &Path, uid: &str) -> Result<rusqlite::Connection, String> {
    use rusqlite::{OpenFlags, OptionalExtension};

    let path = dir.join(FILE_NAME);
    if !path.exists() {
        return Err("no file".to_owned());
    }
    let conn = rusqlite::Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("read-only open failed: {e}"))?;
    conn.busy_timeout(Duration::from_millis(100))
        .map_err(|e| format!("busy timeout not set: {e}"))?;
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| format!("schema version not read: {e}"))?;
    if version != SCHEMA_VERSION {
        return Err(format!("schema version {version}, not {SCHEMA_VERSION}"));
    }
    let marker: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = 'user_id'", [], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|e| format!("user marker not read: {e}"))?;
    match marker {
        None => Err("schema complete, no user marker".to_owned()),
        Some(m) if m != uid => Err("the user marker of another user".to_owned()),
        Some(_) => Ok(conn),
    }
}

/// Waits (at most [`WAIT`]) until a look at the saved data of `sid` (its
/// directory given to `look`) answers `Ok`; on a timeout says what the last
/// look saw.
pub fn wait_look(dirs: &HostDirs, sid: &str, look: impl Fn(&Path) -> Result<(), String>) {
    let dir = saved_dir(dirs, sid);
    let deadline = Instant::now() + WAIT;
    loop {
        let seen = match look(&dir) {
            Ok(()) => return,
            Err(seen) => seen,
        };
        assert!(
            Instant::now() < deadline,
            "timed out waiting for saved data; the last look: {seen}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether the saved rows of `key` in `dir`, a complete cache of [`UID`],
/// hold message `id`. Read on the read-only connection of
/// [`complete_cache`]: the core's `load_timeline` stamps the timeline's use
/// (a write), so this look reads the rows itself.
pub fn saved_row(dir: &Path, key: &TimelineKey, id: &str) -> Result<(), String> {
    let conn = complete_cache(dir, UID)?;
    // The core's `TimelineKey::db_key`.
    let tl = match &key.tmid {
        Some(tmid) => format!("{}/{tmid}", key.rid),
        None => key.rid.clone(),
    };
    let found: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM messages WHERE tl = ?1 AND id = ?2)",
            [tl.as_str(), id],
            |r| r.get(0),
        )
        .map_err(|e| format!("saved rows not read: {e}"))?;
    if found {
        Ok(())
    } else {
        Err("read, the row not saved".to_owned())
    }
}

/// Waits (at most [`WAIT`]) until the saved rows of `key` hold message `id`
/// ([`saved_row`]).
pub fn wait_saved_rows(dirs: &HostDirs, sid: &str, key: &TimelineKey, id: &str) {
    wait_look(dirs, sid, |dir| saved_row(dir, key, id));
}
