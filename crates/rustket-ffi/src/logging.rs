//! Forwards Rust `tracing` events to a host-implemented sink (os_log, logcat).

use std::cell::Cell;
use std::fmt::{self, Write as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};

use crate::FfiError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl From<LogLevel> for Level {
    fn from(level: LogLevel) -> Self {
        match level {
            LogLevel::Error => Level::ERROR,
            LogLevel::Warn => Level::WARN,
            LogLevel::Info => Level::INFO,
            LogLevel::Debug => Level::DEBUG,
            LogLevel::Trace => Level::TRACE,
        }
    }
}

impl From<Level> for LogLevel {
    fn from(level: Level) -> Self {
        match level {
            Level::ERROR => LogLevel::Error,
            Level::WARN => LogLevel::Warn,
            Level::INFO => LogLevel::Info,
            Level::DEBUG => LogLevel::Debug,
            _ => LogLevel::Trace,
        }
    }
}

/// Receives Rust log events. Implemented by the host app.
#[uniffi::export(foreign)]
pub trait LogSink: Send + Sync {
    /// `message` carries the event's other fields appended as `key=value`.
    fn log(&self, level: LogLevel, target: String, message: String) -> Result<(), FfiError>;
}

static INSTALLED: AtomicBool = AtomicBool::new(false);

/// Installs the process-global tracing subscriber that forwards every event at or
/// above `max_level` to `sink`. Only the first call in a process succeeds.
///
/// Release builds should pass `Info`: `Debug` and `Trace` include protocol
/// frames with message bodies and personal data. An event the sink itself
/// causes on the same thread is dropped.
#[uniffi::export]
pub fn set_log_sink(sink: Arc<dyn LogSink>, max_level: LogLevel) -> Result<(), FfiError> {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return Err(FfiError::invalid_argument("the log sink is already set"));
    }
    let subscriber = tracing_subscriber::registry().with(SinkLayer::new(sink, max_level));
    tracing::subscriber::set_global_default(subscriber)
        .map_err(|_| FfiError::invalid_argument("a global tracing subscriber is already set"))
}

thread_local! {
    static IN_SINK: Cell<bool> = const { Cell::new(false) };
}

/// Clears the re-entrancy flag even if the sink unwinds.
struct InSinkGuard;

impl Drop for InSinkGuard {
    fn drop(&mut self) {
        IN_SINK.with(|f| f.set(false));
    }
}

pub(crate) struct SinkLayer {
    sink: Arc<dyn LogSink>,
    max_level: Level,
}

impl SinkLayer {
    pub(crate) fn new(sink: Arc<dyn LogSink>, max_level: LogLevel) -> Self {
        Self {
            sink,
            max_level: max_level.into(),
        }
    }
}

impl<S: Subscriber> Layer<S> for SinkLayer {
    fn enabled(&self, metadata: &Metadata<'_>, _ctx: Context<'_, S>) -> bool {
        *metadata.level() <= self.max_level
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::from_level(self.max_level))
    }

    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let metadata = event.metadata();
        if *metadata.level() > self.max_level {
            return;
        }
        // An event emitted from inside the sink (directly or through the FFI
        // machinery) is dropped instead of recursing. Under the global
        // dispatcher installed by `set_log_sink` this flag is the only guard:
        // tracing-core protects against re-entry only for scoped dispatchers.
        if IN_SINK.with(|f| f.replace(true)) {
            return;
        }
        let _guard = InSinkGuard;
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        // A failing sink has nowhere to report to: logging it would recurse.
        let _ = self.sink.log(
            (*metadata.level()).into(),
            metadata.target().to_owned(),
            visitor.finish(),
        );
    }
}

#[derive(Default)]
struct MessageVisitor {
    message: String,
    fields: String,
}

impl MessageVisitor {
    fn push_field(&mut self, name: &str, value: fmt::Arguments<'_>) {
        if !self.fields.is_empty() {
            self.fields.push(' ');
        }
        let _ = write!(self.fields, "{name}={value}");
    }

    fn finish(self) -> String {
        match (self.message.is_empty(), self.fields.is_empty()) {
            (_, true) => self.message,
            (true, false) => self.fields,
            (false, false) => format!("{} {}", self.message, self.fields),
        }
    }
}

impl Visit for MessageVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
        } else {
            self.push_field(field.name(), format_args!("{value}"));
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            self.push_field(field.name(), format_args!("{value:?}"));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorder {
        records: Mutex<Vec<(LogLevel, String, String)>>,
        reenter: bool,
        fail: bool,
    }

    impl LogSink for Recorder {
        fn log(&self, level: LogLevel, target: String, message: String) -> Result<(), FfiError> {
            if self.reenter {
                tracing::error!(target: "reentrant", "emitted inside the sink");
            }
            self.records.lock().unwrap().push((level, target, message));
            if self.fail {
                return Err(FfiError::internal("sink failed"));
            }
            Ok(())
        }
    }

    fn with_layer(recorder: &Arc<Recorder>, max_level: LogLevel, f: impl FnOnce()) {
        let sink: Arc<dyn LogSink> = recorder.clone();
        let subscriber = tracing_subscriber::registry().with(SinkLayer::new(sink, max_level));
        tracing::subscriber::with_default(subscriber, f);
    }

    #[test]
    fn forwards_message_and_fields_at_level() {
        let recorder = Arc::new(Recorder::default());
        with_layer(&recorder, LogLevel::Info, || {
            tracing::warn!(target: "rustket::sync", room = "general", count = 3, "sync done");
            tracing::info!(target: "t", flag = true);
        });
        let records = recorder.records.lock().unwrap();
        assert_eq!(
            *records,
            vec![
                (
                    LogLevel::Warn,
                    "rustket::sync".to_owned(),
                    "sync done room=general count=3".to_owned()
                ),
                (LogLevel::Info, "t".to_owned(), "flag=true".to_owned()),
            ]
        );
    }

    #[test]
    fn filters_below_max_level() {
        let recorder = Arc::new(Recorder::default());
        with_layer(&recorder, LogLevel::Warn, || {
            tracing::info!("dropped");
            tracing::debug!("dropped");
            tracing::error!("kept");
        });
        let records = recorder.records.lock().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].0, LogLevel::Error);
        assert_eq!(records[0].2, "kept");
    }

    /// The scoped dispatcher of `with_layer` drops the nested event by itself;
    /// tests/log_sink.rs covers re-entry under the global dispatcher.
    #[test]
    fn survives_reentrancy_and_failing_sink() {
        let recorder = Arc::new(Recorder {
            reenter: true,
            fail: true,
            ..Recorder::default()
        });
        with_layer(&recorder, LogLevel::Trace, || {
            tracing::info!("first");
            tracing::info!("second");
        });
        let records = recorder.records.lock().unwrap();
        let messages: Vec<&str> = records.iter().map(|r| r.2.as_str()).collect();
        assert_eq!(messages, ["first", "second"]);
    }

    #[test]
    fn level_round_trip() {
        for level in [
            LogLevel::Error,
            LogLevel::Warn,
            LogLevel::Info,
            LogLevel::Debug,
            LogLevel::Trace,
        ] {
            assert_eq!(LogLevel::from(Level::from(level)), level);
        }
    }
}
