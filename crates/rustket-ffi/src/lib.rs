//! UniFFI facade over the shared core for the iOS and Android apps.
//!
//! Swift and Kotlin see one object, [`Rustket`], created with the secret store
//! of the platform, plus free functions for logging and diagnostics. Every
//! async method runs on a process-wide tokio runtime. Calls that touch the
//! network first check [`platform_ready`]: on Android the host must call
//! `NativeBridge.initTls(context)` once before them.

#[cfg(target_os = "android")]
mod android;
mod error;
mod logging;
mod runtime;
mod secrets;
mod server;

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

pub use error::FfiError;
pub use logging::{LogLevel, LogSink, set_log_sink};
pub use secrets::{HostSecretStore, HostSecretStoreError, SecretsBackend, SecretsStatus};
pub use server::ServerInfo;

use secrets::{Secrets, Source};

uniffi::setup_scaffolding!();

const MAX_PING_DELAY_MS: u64 = 10_000;

/// A greeting naming the library version, to check that the bindings load.
#[uniffi::export]
pub fn hello(name: String) -> String {
    format!("Hello, {name}, from Rustket {}", env!("CARGO_PKG_VERSION"))
}

/// The library version.
#[uniffi::export]
pub fn ffi_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// Absolute directories owned by the host. Config and data may be shared with an
/// app extension; the cache is private to the app.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostDirs {
    pub config_dir: String,
    pub data_dir: String,
    pub cache_dir: String,
}

/// Connection state of a session (a placeholder until sessions arrive).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ConnectionState {
    Offline,
    Connecting,
    Online,
}

/// Receives connection state changes. Implemented by the host app.
#[uniffi::export(foreign)]
pub trait ConnectionListener: Send + Sync {
    /// Returns a `Result` so that a throwing foreign implementation becomes an
    /// error: with a unit return the generated code panics instead.
    fn on_connection_state(&self, state: ConnectionState) -> Result<(), FfiError>;
}

type ListenerSlot = Arc<Mutex<Option<Arc<dyn ConnectionListener>>>>;

fn notify(slot: &ListenerSlot, state: ConnectionState) {
    let listener = slot.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some(listener) = listener
        && let Err(e) = listener.on_connection_state(state)
    {
        tracing::debug!(error = %e, "connection listener failed");
    }
}

/// Fails on Android until `NativeBridge.initTls` has succeeded; always passes
/// elsewhere.
pub(crate) fn platform_ready() -> Result<(), FfiError> {
    #[cfg(target_os = "android")]
    if !android::tls_ready() {
        return Err(FfiError::NotInitialized {
            reason: "NativeBridge.initTls has not been called".to_owned(),
        });
    }
    Ok(())
}

/// The core for one app process: owns the secret store and, later, the
/// sessions.
#[derive(uniffi::Object)]
pub struct Rustket {
    dirs: HostDirs,
    listener: ListenerSlot,
    secrets: Arc<Secrets>,
}

impl Rustket {
    /// Checks that the directories are absolute and starts the runtime.
    /// Creates nothing on disk and opens nothing.
    fn build(dirs: HostDirs, source: Source) -> Result<Arc<Self>, FfiError> {
        for (name, dir) in [
            ("config_dir", &dirs.config_dir),
            ("data_dir", &dirs.data_dir),
            ("cache_dir", &dirs.cache_dir),
        ] {
            if !Path::new(dir).is_absolute() {
                return Err(FfiError::invalid_argument(format!(
                    "{name} is not an absolute path"
                )));
            }
        }
        runtime::runtime()?;
        Ok(Arc::new(Self {
            dirs,
            listener: Arc::default(),
            secrets: Secrets::new(source),
        }))
    }
}

#[uniffi::export]
impl Rustket {
    /// Secrets in the host's secure storage (Android: the Keystore). The store
    /// is first used by `secrets_status`, never here.
    #[uniffi::constructor]
    pub fn with_host_secrets(
        dirs: HostDirs,
        secrets: Arc<dyn HostSecretStore>,
    ) -> Result<Arc<Self>, FfiError> {
        Self::build(dirs, Source::host(secrets))
    }

    /// Secrets in the iOS keychain (readable after the first unlock, never
    /// synchronised), in `access_group` when given, so that an app extension
    /// can share them. `Unsupported` on other platforms.
    #[uniffi::constructor]
    pub fn with_apple_keychain(
        dirs: HostDirs,
        access_group: Option<String>,
    ) -> Result<Arc<Self>, FfiError> {
        #[cfg(target_os = "ios")]
        return Self::build(dirs, Source::AppleKeychain(access_group));
        #[cfg(not(target_os = "ios"))]
        {
            let _ = (dirs, access_group);
            Err(FfiError::Unsupported {
                reason: "the Apple keychain is only available on iOS".to_owned(),
            })
        }
    }

    /// Secrets only in this process, lost when it ends: for tests and previews.
    #[uniffi::constructor]
    pub fn with_memory_secrets(dirs: HostDirs) -> Result<Arc<Self>, FfiError> {
        Self::build(dirs, Source::Memory)
    }

    /// The directories given to the constructor.
    pub fn dirs(&self) -> HostDirs {
        self.dirs.clone()
    }

    /// Replaces the connection listener; `None` removes it.
    pub fn set_connection_listener(&self, listener: Option<Arc<dyn ConnectionListener>>) {
        let old = {
            let mut slot = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *slot, listener)
        };
        // Dropped without the lock: freeing a foreign listener runs its
        // deinit/finalizer, which may call back into this method.
        drop(old);
    }

    /// Reports Connecting, sleeps `delay_ms` (at most 10000), reports Online and
    /// returns "pong".
    pub async fn ping(&self, delay_ms: u64) -> Result<String, FfiError> {
        let slot = self.listener.clone();
        runtime::run(async move {
            if delay_ms > MAX_PING_DELAY_MS {
                return Err(FfiError::invalid_argument(format!(
                    "delay_ms must be at most {MAX_PING_DELAY_MS}"
                )));
            }
            notify(&slot, ConnectionState::Connecting);
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            notify(&slot, ConnectionState::Online);
            Ok("pong".to_owned())
        })
        .await
    }

    /// Where secrets are kept. The first call opens the store (it probes the
    /// platform store with a temporary entry); while secrets are in memory
    /// because the platform store was unusable, each call tries it again. Call
    /// it at start, when the app returns to the foreground and when protected
    /// data becomes available.
    pub async fn secrets_status(&self) -> Result<SecretsStatus, FfiError> {
        let secrets = self.secrets.clone();
        runtime::run(async move { secrets.status().await }).await
    }

    /// Checks the server at `url` (user input such as `chat.example.com`) with
    /// `/api/info`: returns its normalised URL and version.
    pub async fn server_info(&self, url: String) -> Result<ServerInfo, FfiError> {
        runtime::run(async move {
            platform_ready()?;
            server::fetch(&url).await
        })
        .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn dirs() -> HostDirs {
        let base = std::env::temp_dir().join("rustket-ffi-test");
        let dir = |name: &str| base.join(name).to_string_lossy().into_owned();
        HostDirs {
            config_dir: dir("config"),
            data_dir: dir("data"),
            cache_dir: dir("cache"),
        }
    }

    #[derive(Default)]
    struct Recorder(Mutex<Vec<ConnectionState>>);

    impl ConnectionListener for Recorder {
        fn on_connection_state(&self, state: ConnectionState) -> Result<(), FfiError> {
            self.0.lock().unwrap().push(state);
            Ok(())
        }
    }

    /// Polls `fut` the way a foreign executor would: from a plain thread with
    /// its own current-thread runtime, outside the facade runtime.
    fn block_on_foreign<F>(fut: F) -> F::Output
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

    #[test]
    fn hello_and_version() {
        assert_eq!(
            hello("Ann".to_owned()),
            format!("Hello, Ann, from Rustket {}", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(ffi_version(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn new_rejects_relative_path() {
        let mut d = dirs();
        d.data_dir = "relative/data".to_owned();
        assert!(matches!(
            Rustket::with_memory_secrets(d),
            Err(FfiError::InvalidArgument { .. })
        ));
        assert_eq!(Rustket::with_memory_secrets(dirs()).unwrap().dirs(), dirs());
    }

    #[test]
    fn ping_reports_states_and_pongs() {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        let recorder = Arc::new(Recorder::default());
        rk.set_connection_listener(Some(recorder.clone()));
        let reply = block_on_foreign(async move { rk.ping(20).await });
        assert_eq!(reply.unwrap(), "pong");
        assert_eq!(
            *recorder.0.lock().unwrap(),
            [ConnectionState::Connecting, ConnectionState::Online]
        );
    }

    #[test]
    fn ping_rejects_long_delay() {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        let reply = block_on_foreign(async move { rk.ping(MAX_PING_DELAY_MS + 1).await });
        assert!(matches!(reply, Err(FfiError::InvalidArgument { .. })));
    }

    #[test]
    fn removed_listener_is_not_called() {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        let recorder = Arc::new(Recorder::default());
        rk.set_connection_listener(Some(recorder.clone()));
        rk.set_connection_listener(None);
        let reply = block_on_foreign(async move { rk.ping(0).await });
        assert_eq!(reply.unwrap(), "pong");
        assert!(recorder.0.lock().unwrap().is_empty());
    }

    /// Unregisters itself when dropped, as a Swift `deinit` may do.
    struct SelfRemoving(std::sync::Weak<Rustket>);

    impl ConnectionListener for SelfRemoving {
        fn on_connection_state(&self, _: ConnectionState) -> Result<(), FfiError> {
            Ok(())
        }
    }

    impl Drop for SelfRemoving {
        fn drop(&mut self) {
            if let Some(rk) = self.0.upgrade() {
                rk.set_connection_listener(None);
            }
        }
    }

    #[test]
    fn replaced_listener_may_reenter_when_dropped() {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        rk.set_connection_listener(Some(Arc::new(SelfRemoving(Arc::downgrade(&rk)))));
        let (tx, rx) = std::sync::mpsc::channel();
        let rk2 = rk.clone();
        std::thread::spawn(move || {
            rk2.set_connection_listener(Some(Arc::new(Recorder::default())));
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(5))
            .expect("replacing the listener deadlocked");
    }

    #[test]
    fn failing_listener_does_not_fail_ping() {
        struct Failing;
        impl ConnectionListener for Failing {
            fn on_connection_state(&self, _: ConnectionState) -> Result<(), FfiError> {
                Err(FfiError::internal("listener failed"))
            }
        }
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        rk.set_connection_listener(Some(Arc::new(Failing)));
        let reply = block_on_foreign(async move { rk.ping(0).await });
        assert_eq!(reply.unwrap(), "pong");
    }

    // --- secrets -------------------------------------------------------------

    fn status(rk: &Arc<Rustket>) -> SecretsBackend {
        let rk = rk.clone();
        block_on_foreign(async move { rk.secrets_status().await })
            .unwrap()
            .backend
    }

    #[test]
    fn host_store_is_platform_and_probe_leaves_nothing() {
        let store = Arc::new(secrets::tests::TestStore::default());
        let rk = Rustket::with_host_secrets(dirs(), store.clone()).unwrap();
        assert_eq!(store.sets.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(status(&rk), SecretsBackend::Platform);
        assert_eq!(store.sets.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(store.map.lock().unwrap().is_empty());
        // Opened once: a second call does not probe again.
        assert_eq!(status(&rk), SecretsBackend::Platform);
        assert_eq!(store.sets.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn unavailable_host_store_is_memory_until_it_works() {
        let store = Arc::new(secrets::tests::TestStore::default());
        store
            .unavailable
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let rk = Rustket::with_host_secrets(dirs(), store.clone()).unwrap();
        assert_eq!(status(&rk), SecretsBackend::Memory);
        assert_eq!(status(&rk), SecretsBackend::Memory);
        store
            .unavailable
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(status(&rk), SecretsBackend::Platform);
        assert!(store.map.lock().unwrap().is_empty());
    }

    #[test]
    fn memory_secrets_are_memory() {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        assert_eq!(status(&rk), SecretsBackend::Memory);
        assert_eq!(status(&rk), SecretsBackend::Memory);
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn apple_keychain_is_unsupported_here() {
        assert!(matches!(
            Rustket::with_apple_keychain(dirs(), Some("group.x".into())),
            Err(FfiError::Unsupported { .. })
        ));
    }

    // --- server_info ----------------------------------------------------------

    /// Serves `response` (or closes the connection at once when `None`) to every
    /// connection on 127.0.0.1 until the test process ends. Returns the port and
    /// the count of accepted connections.
    fn serve(response: Option<&'static str>) -> (u16, Arc<AtomicUsize>) {
        let accepted = Arc::new(AtomicUsize::new(0));
        let counter = accepted.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .build()
                .unwrap();
            rt.block_on(async move {
                use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(listener.local_addr().unwrap().port()).unwrap();
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        continue;
                    };
                    counter.fetch_add(1, Ordering::SeqCst);
                    let Some(response) = response else {
                        drop(socket);
                        continue;
                    };
                    tokio::spawn(async move {
                        let mut request = Vec::new();
                        let mut buf = [0u8; 1024];
                        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                            match socket.read(&mut buf).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => request.extend_from_slice(&buf[..n]),
                            }
                        }
                        let _ = socket.write_all(response.as_bytes()).await;
                        let _ = socket.shutdown().await;
                    });
                }
            });
        });
        (rx.recv().unwrap(), accepted)
    }

    fn http_response(status: &str, content_type: &str, body: &str) -> &'static str {
        Box::leak(
            format!(
                "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .into_boxed_str(),
        )
    }

    /// reqwest takes the proxy from the environment and does not bypass
    /// loopback by itself: with a proxy that `NO_PROXY` does not exclude for
    /// 127.0.0.1, the local test servers are unreachable.
    fn proxied() -> bool {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let proxy = ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
            .into_iter()
            .find_map(var);
        let no_proxy = var("NO_PROXY")
            .or_else(|| var("no_proxy"))
            .unwrap_or_default();
        let bypassed = no_proxy
            .split(',')
            .map(str::trim)
            .any(|e| e == "*" || e == "127.0.0.1" || e.starts_with("127.0.0.1/"));
        if proxy.is_some() && !bypassed {
            eprintln!("skipped: a proxy is set in the environment and NO_PROXY lacks 127.0.0.1");
            return true;
        }
        false
    }

    fn server_info(url: String) -> Result<ServerInfo, FfiError> {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        block_on_foreign(async move { rk.server_info(url).await })
    }

    #[test]
    fn server_info_reads_the_version() {
        if proxied() {
            return;
        }
        let body = include_str!("../../rocketchat/tests/fixtures/info.json");
        let (port, accepted) = serve(Some(http_response("200 OK", "application/json", body)));
        let info = server_info(format!("  http://127.0.0.1:{port}/chat/?x=1#y ")).unwrap();
        assert_eq!(
            info,
            ServerInfo {
                url: format!("http://127.0.0.1:{port}/chat"),
                version: "8.9".to_owned(),
            }
        );
        let info = server_info(format!("http://127.0.0.1:{port}")).unwrap();
        assert_eq!(info.url, format!("http://127.0.0.1:{port}"));
        assert_eq!(accepted.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn server_info_prefers_the_full_version() {
        if proxied() {
            return;
        }
        let body = r#"{"version":"8.9","info":{"version":"8.9.1"},"success":true}"#;
        let (port, _) = serve(Some(http_response("200 OK", "application/json", body)));
        let info = server_info(format!("http://127.0.0.1:{port}")).unwrap();
        assert_eq!(info.version, "8.9.1");
    }

    #[test]
    fn server_info_404_is_not_rocketchat() {
        if proxied() {
            return;
        }
        for response in [
            http_response("404 Not Found", "text/html", "<h1>nope</h1>"),
            http_response("200 OK", "application/json", "{}"),
            // A web site whose fallback page answers every path.
            http_response("200 OK", "text/html", "<html><body>Welcome</body></html>"),
            http_response("200 OK", "application/json", r#"{"version":7}"#),
        ] {
            let (port, accepted) = serve(Some(response));
            assert_eq!(
                server_info(format!("http://127.0.0.1:{port}")),
                Err(FfiError::NotRocketChat),
                "{response}"
            );
            assert_eq!(accepted.load(Ordering::SeqCst), 1);
        }
    }

    #[test]
    fn server_info_closed_connection_is_network() {
        if proxied() {
            return;
        }
        let (port, accepted) = serve(None);
        let r = server_info(format!("http://127.0.0.1:{port}"));
        assert!(matches!(r, Err(FfiError::Network { .. })), "{r:?}");
        assert!(
            accepted.load(Ordering::SeqCst) >= 1,
            "the request never reached the test server"
        );
    }

    #[test]
    fn server_info_rejects_bad_urls() {
        for url in [
            "",
            "ftp://example.com",
            "http://",
            "https://user:pw@example.com",
            "https://user:pw@exa mple.com",
            "https://user:pw@",
        ] {
            let r = server_info(url.to_owned());
            assert!(
                matches!(&r, Err(FfiError::InvalidUrl { reason }) if !reason.contains("pw")),
                "{url}: {r:?}"
            );
        }
    }
}
