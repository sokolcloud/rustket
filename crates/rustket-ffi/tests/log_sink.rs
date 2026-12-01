//! `set_log_sink` under the real global dispatcher. A test binary of its own, so
//! the process-global subscriber is free.

#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustket_ffi::{FfiError, LogLevel, LogSink, set_log_sink};

type Record = (LogLevel, String, String);

#[derive(Default)]
struct Reentrant {
    records: Mutex<Vec<Record>>,
    threads: Mutex<Vec<Option<String>>>,
}

impl LogSink for Reentrant {
    fn log(&self, level: LogLevel, target: String, message: String) -> Result<(), FfiError> {
        // A host sink that logs through Rust again, then fails.
        tracing::error!(target: "reentrant", "emitted inside the sink");
        tracing_log::log::error!(target: "reentrant", "a `log` record inside the sink");
        self.threads
            .lock()
            .unwrap()
            .push(std::thread::current().name().map(str::to_owned));
        self.records.lock().unwrap().push((level, target, message));
        Err(FfiError::InvalidArgument {
            reason: "sink failed".to_owned(),
        })
    }
}

impl Reentrant {
    /// Logs a marker and waits until it arrives: the sink is called in queue
    /// order, so every line logged before it is in too. Returns those lines.
    fn flush(&self) -> Vec<Record> {
        tracing::warn!(target: "flush", "marker");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            {
                let mut records = self.records.lock().unwrap();
                if let Some(at) = records.iter().position(|r| r.1 == "flush") {
                    let mut taken: Vec<Record> = records.drain(..=at).collect();
                    taken.pop();
                    return taken;
                }
            }
            assert!(Instant::now() < deadline, "the marker never arrived");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn global_sink_runs_on_its_own_thread() {
    let sink = Arc::new(Reentrant::default());
    set_log_sink(sink.clone(), LogLevel::Debug).unwrap();

    // Filtering on the thread that logs, as before.
    tracing::info!(target: "t", n = 1, "first");
    tracing::trace!(target: "t", "below the level");
    tracing::warn!(target: "t", "second");
    // `log` records: the real target, the pins and the maximum apply.
    tracing_log::log::warn!(target: "rustls::verify", "certificate was not trusted");
    tracing_log::log::trace!(target: "tungstenite::protocol", "frame with a token");
    tracing_log::log::debug!(target: "reqwest::connect", "pinned below debug");
    tracing_log::log::trace!(target: "t", "below the level");
    tracing::debug!(target: "meteor_ddp::driver", "a frame");
    assert_eq!(
        sink.flush(),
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

    // What the `jni` crate logs on a runtime worker inside an attachment
    // reaches the sink, but on `rustket-log`, not on the worker.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("rustket-rt")
        .build()
        .unwrap();
    let logged_on = runtime
        .block_on(runtime.spawn(async {
            tracing_log::log::debug!(
                target: "jni::vm::java_vm",
                "Attached thread rustket-rt (ThreadId(4)). 1 threads attached"
            );
            std::thread::current().name().map(str::to_owned)
        }))
        .unwrap();
    assert_eq!(logged_on.as_deref(), Some("rustket-rt"));
    std::thread::spawn(|| tracing::info!(target: "t", "from a std thread"))
        .join()
        .unwrap();
    assert_eq!(
        sink.flush(),
        [
            (
                LogLevel::Debug,
                "jni::vm::java_vm".to_owned(),
                "Attached thread rustket-rt (ThreadId(4)). 1 threads attached".to_owned()
            ),
            (
                LogLevel::Info,
                "t".to_owned(),
                "from a std thread".to_owned()
            ),
        ]
    );
    // Every call so far, markers included, ran on the sink thread, and the
    // sink's own events were dropped (no "reentrant" line above).
    let threads = sink.threads.lock().unwrap().clone();
    assert_eq!(threads.len(), 7, "{threads:?}");
    assert!(
        threads.iter().all(|t| t.as_deref() == Some("rustket-log")),
        "{threads:?}"
    );

    assert!(matches!(
        set_log_sink(Arc::new(Reentrant::default()), LogLevel::Trace),
        Err(FfiError::InvalidArgument { .. })
    ));
}
