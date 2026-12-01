//! Temporary directories of the unit tests, removed when the test's thread
//! ends (the default test harness runs each test on its own thread, and drops
//! the test's locals, its `Rustket`s included, before the thread-local
//! destructors run). Leftovers of a killed run are removed by a later run once
//! they are an hour old. `tests/support/mod.rs` does the same for the
//! integration tests. A `Rustket` kept beyond its test's thread (a call that
//! timed out in a failed test) may recreate its config directory after the
//! removal; the sweep takes it later.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

/// Every directory of these tests starts with it.
const PREFIX: &str = "rustket-ffi-test-";
/// Older leftovers are removed.
const MAX_AGE: Duration = Duration::from_secs(3600);

/// The paths registered on this thread, removed when it ends.
struct Registered(Vec<PathBuf>);

impl Drop for Registered {
    fn drop(&mut self) {
        for path in self.0.drain(..) {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

thread_local! {
    static REGISTERED: RefCell<Registered> = const { RefCell::new(Registered(Vec::new())) };
}

/// Removes this prefix's entries of the temp dir not modified for
/// [`MAX_AGE`], once per process.
fn sweep() {
    static SWEPT: Once = Once::new();
    SWEPT.call_once(|| {
        let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
            return;
        };
        let now = SystemTime::now();
        for entry in entries.flatten() {
            if !entry.file_name().to_string_lossy().starts_with(PREFIX) {
                continue;
            }
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| now.duration_since(t).ok())
                .is_some_and(|age| age > MAX_AGE);
            if old {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    });
}

/// A fresh path under the temp dir, not created, removed (with everything
/// under it) when the calling thread ends.
pub(crate) fn base(kind: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    sweep();
    let path = std::env::temp_dir().join(format!(
        "{PREFIX}{kind}-{}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
        rocketchat::ids::random_id_len(6)
    ));
    // `try_with`: on a thread whose locals are being destroyed the path is
    // left for the sweep.
    let _ = REGISTERED.try_with(|r| r.borrow_mut().0.push(path.clone()));
    path
}

#[test]
fn base_is_removed_when_its_thread_ends() {
    let path = std::thread::spawn(|| {
        let path = base("selftest");
        std::fs::create_dir_all(path.join("a/b")).unwrap_or_else(|e| panic!("{e}"));
        assert!(path.exists());
        path
    })
    .join()
    .unwrap_or_else(|_| panic!("the thread panicked"));
    assert!(!path.exists());
}
