//! Helpers shared by the facade's integration tests.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

pub mod account;
pub mod mock_rc;
pub mod rooms;

use std::path::PathBuf;

use rustket_ffi::HostDirs;

/// Fresh directories under the system temp dir, unique per call.
pub fn dirs(name: &str) -> HostDirs {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let base: PathBuf = std::env::temp_dir().join(format!(
        "rustket-ffi-it-{name}-{}-{n}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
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
