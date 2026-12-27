//! The check of the whole database file (`PRAGMA quick_check`). It reads every
//! page, so it does not belong to the open: the worker starts it at most once
//! in seven days ([`super::CacheDb::check_due`]), some seconds after a write of
//! live data, on a read-only connection and a thread of its own.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use rusqlite::{Connection, InterruptHandle, OpenFlags};

use super::db::is_corruption;
use super::{CacheError, Result};

/// From the write of live data to the check it brings.
const DELAY: Duration = Duration::from_secs(10);
/// Between two tries to interrupt a check: an interrupt that comes just before
/// its statement begins has no effect.
const AGAIN: Duration = Duration::from_millis(5);
/// How long a check waits for a lock; an interrupt does not end this wait.
const LOCK_WAIT: Duration = Duration::from_millis(100);

/// Between two replacements of a damaged file in one run.
const REPLACE_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// How the worker runs its checks, and how often it starts over.
pub(super) struct Checks {
    pub(super) delay: Duration,
    pub(super) replace_every: Duration,
    #[cfg(test)]
    pub(super) probe: Option<Arc<Probe>>,
}

impl Default for Checks {
    fn default() -> Self {
        Self {
            delay: DELAY,
            replace_every: REPLACE_EVERY,
            #[cfg(test)]
            probe: None,
        }
    }
}

/// What a check that was not stopped ended with.
pub(super) enum Found {
    Sound,
    Damaged(CacheError),
    /// It could not be done.
    Failed(CacheError),
}

/// A running check; dropping it stops it.
pub(super) struct Running {
    stop: Arc<AtomicBool>,
    interrupt: InterruptHandle,
    /// Disconnected at the thread's end.
    ended: mpsc::Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl Running {
    /// Starts a check of the database at `path`. `report` gets its result on
    /// the check's thread, after the connection was closed.
    pub(super) fn start(
        path: &Path,
        checks: &Checks,
        report: impl FnOnce(Found) + Send + 'static,
    ) -> Result<Self> {
        let conn = read_only(path, LOCK_WAIT)?;
        let interrupt = conn.get_interrupt_handle();
        let stop = Arc::new(AtomicBool::new(false));
        let (alive, ended) = mpsc::channel::<()>();
        let stopped = stop.clone();
        #[cfg(test)]
        let probe = checks.probe.clone();
        #[cfg(not(test))]
        let _ = checks;
        let thread = std::thread::Builder::new()
            .name("rustket-cache-check".into())
            .spawn(move || {
                let _alive = alive;
                #[cfg(test)]
                let mut conn = conn;
                #[cfg(test)]
                if let Some(p) = probe {
                    p.enter(&mut conn, &stopped);
                }
                let checked = if stopped.load(Ordering::Acquire) {
                    Ok(())
                } else {
                    quick_check(&conn)
                };
                drop(conn);
                if stopped.load(Ordering::Acquire) {
                    return;
                }
                report(match checked {
                    Ok(()) => Found::Sound,
                    Err(e) if is_corruption(&e) => Found::Damaged(e),
                    Err(e) => Found::Failed(e),
                });
            })?;
        Ok(Self {
            stop,
            interrupt,
            ended,
            thread: Some(thread),
        })
    }
}

impl Drop for Running {
    /// Interrupts the check and waits until its connection is closed.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        loop {
            self.interrupt.interrupt();
            if !matches!(
                self.ended.recv_timeout(AGAIN),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                break;
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A connection that only reads the database at `path` and waits `wait` for a
/// lock.
pub(super) fn read_only(path: &Path, wait: Duration) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(wait)?;
    Ok(conn)
}

/// Reads the whole file; damage is [`CacheError::Corrupt`].
fn quick_check(conn: &Connection) -> Result<()> {
    let found: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if found == "ok" {
        Ok(())
    } else {
        Err(CacheError::Corrupt(found))
    }
}

/// Watches the checks of one worker, and holds them where a test asks.
#[cfg(test)]
pub(super) struct Probe {
    /// Checks begun.
    pub(super) begun: std::sync::atomic::AtomicUsize,
    /// A check stays in a statement without end: only an interrupt ends it.
    pub(super) hold: AtomicBool,
    /// `hold` is inside `quick_check` itself instead, at its first step, until
    /// the check is stopped.
    pub(super) inside: bool,
    /// Steps of `quick_check` (`inside` only).
    pub(super) steps: Arc<std::sync::atomic::AtomicUsize>,
    /// One message for each check begun.
    pub(super) entered: mpsc::Sender<()>,
}

#[cfg(test)]
impl Probe {
    fn enter(&self, conn: &mut Connection, stopped: &Arc<AtomicBool>) {
        self.begun.fetch_add(1, Ordering::AcqRel);
        let hold = self.hold.load(Ordering::Acquire);
        if self.inside {
            let (steps, stopped) = (self.steps.clone(), stopped.clone());
            let entered = self.entered.clone();
            let follow = move || {
                if steps.fetch_add(1, Ordering::AcqRel) == 0 {
                    let _ = entered.send(());
                    while hold && !stopped.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                } else if stopped.load(Ordering::Acquire) {
                    // The interrupt follows the word to stop at once.
                    std::thread::sleep(Duration::from_millis(1));
                }
                false
            };
            conn.progress_handler(10, Some(follow)).expect("a handler");
            return;
        }
        if !hold {
            let _ = self.entered.send(());
            return;
        }
        // The first row is read before the test goes on: the statement holds
        // the file as a running check does.
        let mut st = conn
            .prepare(
                "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n)
                 SELECT n.x FROM n, (SELECT 1 FROM meta LIMIT 1) WHERE n.x = 1 OR n.x < 0",
            )
            .expect("the hold");
        let mut rows = st.query([]).expect("the hold");
        assert!(rows.next().expect("its first row").is_some());
        let _ = self.entered.send(());
        assert!(rows.next().is_err(), "ended by an interrupt only");
    }
}
