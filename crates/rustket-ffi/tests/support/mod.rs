//! Helpers shared by the facade's integration tests.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

pub mod account;
pub mod details;
pub mod find;
pub mod live;
pub mod mock_rc;
pub mod rooms;
pub mod saved;
pub mod search;
pub mod search_all;

use std::path::PathBuf;

use rustket_ffi::HostDirs;

/// Every directory of these tests starts with it (the unit tests' too).
const DIR_PREFIX: &str = "rustket-ffi-test-";
/// Leftovers of a killed run older than this are removed by a later run.
const DIR_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(3600);

/// The bases [`dirs`] made on this thread, removed when it ends: the default
/// test harness runs each test on its own thread and drops the test's locals,
/// its `Rustket`s included, before the thread-local destructors run.
struct Registered(Vec<PathBuf>);

impl Drop for Registered {
    fn drop(&mut self) {
        for path in self.0.drain(..) {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

thread_local! {
    static REGISTERED: std::cell::RefCell<Registered> =
        const { std::cell::RefCell::new(Registered(Vec::new())) };
}

/// Removes the entries of the temp dir with [`DIR_PREFIX`] not modified for
/// [`DIR_MAX_AGE`] (a killed run's), once per process.
fn sweep_old_dirs() {
    static SWEPT: std::sync::Once = std::sync::Once::new();
    SWEPT.call_once(|| {
        let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
            return;
        };
        let now = std::time::SystemTime::now();
        for entry in entries.flatten() {
            if !entry.file_name().to_string_lossy().starts_with(DIR_PREFIX) {
                continue;
            }
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| now.duration_since(t).ok())
                .is_some_and(|age| age > DIR_MAX_AGE);
            if old {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    });
}

/// Fresh directories under the system temp dir, unique per call, removed when
/// the calling thread (the test's) ends. Call it from the test's own thread.
pub fn dirs(name: &str) -> HostDirs {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    sweep_old_dirs();
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let base: PathBuf = std::env::temp_dir().join(format!(
        "{DIR_PREFIX}it-{name}-{}-{n}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    // `try_with`: on a thread whose locals are being destroyed the base is
    // left for the sweep.
    let _ = REGISTERED.try_with(|r| r.borrow_mut().0.push(base.clone()));
    let dir = |sub: &str| {
        let p = base.join(sub);
        std::fs::create_dir_all(&p).unwrap();
        p.to_string_lossy().into_owned()
    };
    HostDirs {
        config_dir: dir("config"),
        data_dir: dir("data"),
        cache_dir: dir("cache"),
    }
}

/// Polls `fut` the way a foreign executor would: from a plain thread with its
/// own current-thread runtime, outside the facade runtime.
pub fn block_on_foreign<F>(fut: F) -> F::Output
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(fut)
    })
    .join()
    .unwrap()
}

/// reqwest takes the proxy from the environment and does not bypass loopback
/// by itself: with a proxy that `NO_PROXY` does not exclude for 127.0.0.1 and
/// localhost, the mock server is unreachable and the test skips itself.
pub fn proxied() -> bool {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    let proxy = [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ]
    .into_iter()
    .find_map(var);
    let no_proxy = var("NO_PROXY")
        .or_else(|| var("no_proxy"))
        .unwrap_or_default();
    let bypassed = |host: &str| {
        no_proxy
            .split(',')
            .map(str::trim)
            .any(|e| e == "*" || e == host || e.starts_with(&format!("{host}/")))
    };
    if proxy.is_some() && !(bypassed("127.0.0.1") && bypassed("localhost")) {
        eprintln!(
            "skipped: a proxy is set in the environment and NO_PROXY lacks 127.0.0.1 or localhost"
        );
        return true;
    }
    false
}
