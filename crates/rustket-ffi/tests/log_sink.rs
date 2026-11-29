//! `set_log_sink` under the real global dispatcher. A test binary of its own, so
//! the process-global subscriber is free.

#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use rustket_ffi::{FfiError, LogLevel, LogSink, set_log_sink};

#[derive(Default)]
struct Reentrant {
    records: Mutex<Vec<(LogLevel, String, String)>>,
}

impl LogSink for Reentrant {
    fn log(&self, level: LogLevel, target: String, message: String) -> Result<(), FfiError> {
        // A host sink that logs through Rust again, then fails.
        tracing::error!(target: "reentrant", "emitted inside the sink");
        self.records.lock().unwrap().push((level, target, message));
        Err(FfiError::InvalidArgument {
            reason: "sink failed".to_owned(),
        })
    }
}

#[test]
fn global_sink_survives_reentrancy_and_installs_once() {
    let sink = Arc::new(Reentrant::default());
    set_log_sink(sink.clone(), LogLevel::Info).unwrap();
    tracing::info!(target: "t", n = 1, "first");
    tracing::debug!(target: "t", "below the level");
    tracing::warn!(target: "t", "second");
    // `log` records: the real target, the pins and the maximum apply.
    tracing_log::log::warn!(target: "rustls::verify", "certificate was not trusted");
    tracing_log::log::trace!(target: "tungstenite::protocol", "frame with a token");
    tracing_log::log::debug!(target: "t", "below the level");
    assert_eq!(
        *sink.records.lock().unwrap(),
        [
            (LogLevel::Info, "t".to_owned(), "first n=1".to_owned()),
            (LogLevel::Warn, "t".to_owned(), "second".to_owned()),
            (
                LogLevel::Warn,
                "rustls::verify".to_owned(),
                "certificate was not trusted".to_owned()
            ),
        ]
    );
    assert!(matches!(
        set_log_sink(Arc::new(Reentrant::default()), LogLevel::Trace),
        Err(FfiError::InvalidArgument { .. })
    ));
}
