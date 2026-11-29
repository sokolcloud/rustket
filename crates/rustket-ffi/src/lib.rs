//! UniFFI facade over the shared core for the iOS and Android apps.

mod error;
mod logging;
mod runtime;

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

pub use error::FfiError;
pub use logging::{LogLevel, LogSink, set_log_sink};

uniffi::setup_scaffolding!();

const MAX_PING_DELAY_MS: u64 = 10_000;

#[uniffi::export]
pub fn hello(name: String) -> String {
    format!("Hello, {name}, from Rustket {}", env!("CARGO_PKG_VERSION"))
}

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

/// Placeholder until sessions arrive.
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

#[derive(uniffi::Object)]
pub struct Rustket {
    dirs: HostDirs,
    listener: ListenerSlot,
}

#[uniffi::export]
impl Rustket {
    /// Checks that the directories are absolute and starts the runtime. Creates
    /// nothing on disk.
    #[uniffi::constructor]
    pub fn new(dirs: HostDirs) -> Result<Arc<Self>, FfiError> {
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
        }))
    }

    pub fn dirs(&self) -> HostDirs {
        self.dirs.clone()
    }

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
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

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
            Rustket::new(d),
            Err(FfiError::InvalidArgument { .. })
        ));
        assert_eq!(Rustket::new(dirs()).unwrap().dirs(), dirs());
    }

    #[test]
    fn ping_reports_states_and_pongs() {
        let rk = Rustket::new(dirs()).unwrap();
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
        let rk = Rustket::new(dirs()).unwrap();
        let reply = block_on_foreign(async move { rk.ping(MAX_PING_DELAY_MS + 1).await });
        assert!(matches!(reply, Err(FfiError::InvalidArgument { .. })));
    }

    #[test]
    fn removed_listener_is_not_called() {
        let rk = Rustket::new(dirs()).unwrap();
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
        let rk = Rustket::new(dirs()).unwrap();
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
        let rk = Rustket::new(dirs()).unwrap();
        rk.set_connection_listener(Some(Arc::new(Failing)));
        let reply = block_on_foreign(async move { rk.ping(0).await });
        assert_eq!(reply.unwrap(), "pong");
    }
}
