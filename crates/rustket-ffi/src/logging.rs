//! Forwards Rust `tracing` events to a host-implemented sink (os_log, logcat).

use std::borrow::Cow;
use std::cell::Cell;
use std::fmt::{self, Write as _};
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::thread::JoinHandle;

use rocketchat::bound::text::{ELLIPSIS, cut_copy, prose_cut};
use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_log::NormalizeEvent as _;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};

use crate::FfiError;

/// Severity of a log event, most severe first.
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

/// Lines that may wait for the sink; newer ones are dropped while it is full.
pub(crate) const QUEUE_CAPACITY: usize = 1024;

/// Name of the one thread that calls the sink.
pub(crate) const THREAD_NAME: &str = "rustket-log";

/// Target of the line that reports dropped lines.
const DROPPED_TARGET: &str = "rustket_ffi::logging";

/// Installs the process-global tracing subscriber that forwards every event at or
/// above `max_level` to `sink`. Only the first call in a process succeeds.
///
/// The sink is called on one Rust thread, `rustket-log`, one line at a time, in
/// the order the lines were logged; the code that logs only queues the line and
/// never waits for the host. At most 1024 lines wait in the queue: while it is
/// full newer lines are dropped, and a later `Warn` line of target
/// `rustket_ffi::logging` says how many. Lines still queued when the process
/// dies are lost. An event the sink itself causes on `rustket-log` is dropped.
///
/// Release builds should pass `Info`. The DDP driver's debug lines (whole
/// protocol frames) are never delivered, but decode errors of malformed
/// server payloads may still quote payload values (message text, personal
/// data): mostly at `Debug`, a skipped list element at `Warn`. The transport
/// crates (`rocketchat::LOG_FILTER_PINS`: HTTP, TLS, WebSocket) stay at
/// `Info` or less whatever `max_level` is, as on the desktop: they log
/// credentials at `Trace`. Records of the `log` crate (rustls, the platform
/// verifier, the `jni` crate, reqwest, tungstenite, keyring-core) go through
/// the same filter.
#[uniffi::export]
pub fn set_log_sink(sink: Arc<dyn LogSink>, max_level: LogLevel) -> Result<(), FfiError> {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return Err(FfiError::invalid_argument("the log sink is already set"));
    }
    let (layer, _thread) = match SinkLayer::start(sink, max_level) {
        Ok(started) => started,
        Err(_) => {
            INSTALLED.store(false, Ordering::SeqCst);
            return Err(FfiError::internal("cannot start the log thread"));
        }
    };
    // The thread runs for the life of the process: the global subscriber
    // keeps the layer, and with it the queue, until then.
    let subscriber = tracing_subscriber::registry().with(layer);
    tracing::subscriber::set_global_default(subscriber)
        .map_err(|_| FfiError::invalid_argument("a global tracing subscriber is already set"))?;
    let log_max = match max_level {
        LogLevel::Error => tracing_log::log::LevelFilter::Error,
        LogLevel::Warn => tracing_log::log::LevelFilter::Warn,
        LogLevel::Info => tracing_log::log::LevelFilter::Info,
        LogLevel::Debug => tracing_log::log::LevelFilter::Debug,
        LogLevel::Trace => tracing_log::log::LevelFilter::Trace,
    };
    if tracing_log::LogTracer::init_with_filter(log_max).is_err() {
        tracing::debug!("a `log` logger is already set; `log` records do not reach the sink");
    }
    Ok(())
}

thread_local! {
    /// Set on a sink thread: what the sink logs there is dropped.
    static ON_SINK_THREAD: Cell<bool> = const { Cell::new(false) };
}

/// `max` for every target, the transport pins of `rocketchat::LOG_FILTER_PINS`
/// and the DDP driver at `info`, each capped at `max` too.
fn targets(max: Level) -> Targets {
    let max = LevelFilter::from_level(max);
    // A constant of the rocketchat crate; the tests parse it.
    let pins: Targets = rocketchat::LOG_FILTER_PINS.parse().unwrap_or_default();
    Targets::new()
        .with_default(max)
        .with_targets(
            pins.into_iter()
                .map(|(target, level)| (target, level.min(max))),
        )
        // Its debug lines quote DDP frames, message bodies included.
        .with_target("meteor_ddp::driver", LevelFilter::INFO.min(max))
}

/// A formatted line on its way to the sink.
struct Line {
    level: LogLevel,
    target: String,
    message: String,
    /// The dropped-line count when this line was queued.
    dropped_before: u64,
}

/// Formats and filters events on the thread that logs and queues them for the
/// sink thread. A host callback never runs on the thread that logs: on Android
/// that thread may be inside a `jni` attachment (the platform verifier's), and
/// JNA, which carries the callback, may detach a native thread after a call
/// even when someone else attached it.
pub(crate) struct SinkLayer {
    queue: SyncSender<Line>,
    dropped: Arc<AtomicU64>,
    max_level: Level,
    targets: Targets,
}

impl SinkLayer {
    /// Starts the sink thread (`rustket-log`). It ends once the layer is
    /// dropped and the lines queued before are delivered.
    pub(crate) fn start(
        sink: Arc<dyn LogSink>,
        max_level: LogLevel,
    ) -> std::io::Result<(Self, JoinHandle<()>)> {
        let (queue, lines) = mpsc::sync_channel(QUEUE_CAPACITY);
        let dropped = Arc::new(AtomicU64::new(0));
        let counter = dropped.clone();
        let thread = std::thread::Builder::new()
            .name(THREAD_NAME.to_owned())
            .spawn(move || deliver(&*sink, &lines, &counter))?;
        let max_level = max_level.into();
        let layer = Self {
            queue,
            dropped,
            max_level,
            targets: targets(max_level),
        };
        Ok((layer, thread))
    }

    fn allows(&self, metadata: &Metadata<'_>) -> bool {
        self.targets
            .would_enable(metadata.target(), metadata.level())
    }
}

/// The sink thread: calls the sink for each line in queue order and reports
/// dropped lines before a later line (with several threads logging, not
/// always the first one queued after them), or once the queue is empty.
fn deliver(sink: &dyn LogSink, lines: &Receiver<Line>, dropped: &AtomicU64) {
    ON_SINK_THREAD.with(|f| f.set(true));
    let mut reported = 0u64;
    let report = |reported: &mut u64, upto: u64| {
        if upto > *reported {
            let n = upto - *reported;
            *reported = upto;
            call(
                sink,
                LogLevel::Warn,
                DROPPED_TARGET.to_owned(),
                format!("{n} log lines dropped: the log sink fell behind"),
            );
        }
    };
    loop {
        let line = match lines.try_recv() {
            Ok(line) => line,
            Err(TryRecvError::Empty) => {
                report(&mut reported, dropped.load(Ordering::SeqCst));
                match lines.recv() {
                    Ok(line) => line,
                    Err(_) => break,
                }
            }
            Err(TryRecvError::Disconnected) => break,
        };
        report(&mut reported, line.dropped_before);
        call(sink, line.level, line.target, line.message);
    }
    report(&mut reported, dropped.load(Ordering::SeqCst));
}

/// A failing or panicking sink has nowhere to report to: logging it would
/// come back here.
fn call(sink: &dyn LogSink, level: LogLevel, target: String, message: String) {
    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| sink.log(level, target, message)));
}

impl<S: Subscriber> Layer<S> for SinkLayer {
    fn enabled(&self, metadata: &Metadata<'_>, _ctx: Context<'_, S>) -> bool {
        self.allows(metadata)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::from_level(self.max_level))
    }

    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        // An event the sink causes (directly or through the FFI machinery) is
        // dropped instead of coming back to it. Under the global dispatcher
        // this flag is the only guard: tracing-core protects against re-entry
        // only for scoped dispatchers.
        if ON_SINK_THREAD.with(Cell::get) {
            return;
        }
        // A `log` record carries its real target in a `log.target` field.
        let normalized = event.normalized_metadata();
        let metadata = normalized.as_ref().unwrap_or_else(|| event.metadata());
        if !self.allows(metadata) {
            return;
        }
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        let message = visitor.finish();
        let message = cut_line(&message);
        let line = Line {
            level: (*metadata.level()).into(),
            target: metadata.target().to_owned(),
            message: escape_controls(&redact_urls(&message)).into_owned(),
            dropped_before: self.dropped.load(Ordering::SeqCst),
        };
        // Never waits: a full queue drops the line (counted), a sink thread
        // that is gone drops it silently.
        if let Err(TrySendError::Full(_)) = self.queue.try_send(line) {
            self.dropped.fetch_add(1, Ordering::SeqCst);
        }
    }
}

/// Bytes of a line that reach the sink.
const MAX_LINE: usize = 16 << 10;

/// The start of a line longer than [`MAX_LINE`]: cut before anything else
/// is done with it.
fn cut_line(text: &str) -> Cow<'_, str> {
    match prose_cut(text, MAX_LINE) {
        Some(at) => Cow::Owned(cut_copy(text, at, Some(ELLIPSIS))),
        None => Cow::Borrowed(text),
    }
}

/// `text` with every address (`scheme://…`, up to the next white space or
/// quote) replaced by `<url>`: no line reaches the sink with an address, at
/// any level. reqwest's errors quote the request's URL (`for url (…)`), and
/// the core and the protocol crate log such errors and server addresses; an
/// address may carry query parameters or, typed by a user, credentials.
pub(crate) fn redact_urls(text: &str) -> Cow<'_, str> {
    if !text.contains("://") {
        return Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut i = 0;
    while let Some(found) = text[i..].find("://") {
        let sep = i + found;
        // The scheme: letters, digits, `+`, `-`, `.`, starting with a letter.
        let mut start = sep;
        while start > copied
            && (bytes[start - 1].is_ascii_alphanumeric() || b"+-.".contains(&bytes[start - 1]))
        {
            start -= 1;
        }
        while start < sep && !bytes[start].is_ascii_alphabetic() {
            start += 1;
        }
        if start == sep {
            // No scheme in front: not an address. Its end is not looked for.
            i = sep + 3;
            continue;
        }
        let mut end = sep + 3;
        while end < bytes.len()
            && !bytes[end].is_ascii_whitespace()
            && !b"\"'<>`".contains(&bytes[end])
        {
            end += 1;
        }
        // A `)` that closes the text around the address (`for url (…)`).
        let opened = text[start..end].matches('(').count();
        let mut closed = text[start..end].matches(')').count();
        while closed > opened && text[..end].ends_with(')') {
            end -= 1;
            closed -= 1;
        }
        out.push_str(&text[copied..start]);
        out.push_str("<url>");
        copied = end;
        i = end;
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[copied..]);
    Cow::Owned(out)
}

/// `text` with what could break the line, colour a terminal or reorder the
/// text around it written out (`\n`, `\u{1b}`, `\u{202e}`): control characters
/// except tab, line and paragraph separators, bidi controls. Ids, names and
/// server errors are other people's texts, and a plain or `%` field keeps
/// them as they are; done here once, for every line and also for the crates
/// that log through `log`. The desktop's log file has its own
/// (`escape_controls` of `crates/rustket/src/logging.rs`).
fn escape_controls(text: &str) -> Cow<'_, str> {
    let escaped = |c: char| {
        (c.is_control() && c != '\t')
            || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}')
    };
    if !text.contains(escaped) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        if escaped(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// The metadata fields (`log.target`, `log.file`, ...) of a `log` record.
fn is_log_field(field: &Field) -> bool {
    field.name().starts_with("log.")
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
        if is_log_field(field) {
            return;
        }
        if field.name() == "message" {
            self.message.push_str(value);
        } else {
            self.push_field(field.name(), format_args!("{value}"));
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if is_log_field(field) {
            return;
        }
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
    use std::time::{Duration, Instant};

    const WAIT: Duration = Duration::from_secs(10);

    type Record = (LogLevel, String, String);

    #[derive(Default)]
    struct Recorder {
        records: Mutex<Vec<Record>>,
        threads: Mutex<Vec<Option<String>>>,
        reenter: bool,
        fail: bool,
        panic_on: Option<&'static str>,
        /// While set, a call waits until it is cleared (`entered` counts calls that started).
        gate: Mutex<bool>,
        gate_changed: std::sync::Condvar,
        entered: AtomicU64,
    }

    impl LogSink for Recorder {
        fn log(&self, level: LogLevel, target: String, message: String) -> Result<(), FfiError> {
            self.entered.fetch_add(1, Ordering::SeqCst);
            let mut gate = self.gate.lock().unwrap();
            while *gate {
                gate = self.gate_changed.wait(gate).unwrap();
            }
            drop(gate);
            if self.reenter {
                tracing::error!(target: "reentrant", "emitted inside the sink");
            }
            self.threads
                .lock()
                .unwrap()
                .push(std::thread::current().name().map(str::to_owned));
            let panics = self.panic_on.is_some_and(|m| m == message);
            self.records.lock().unwrap().push((level, target, message));
            assert!(!panics, "the sink panics");
            if self.fail {
                return Err(FfiError::internal("sink failed"));
            }
            Ok(())
        }
    }

    impl Recorder {
        fn set_gate(&self, closed: bool) {
            *self.gate.lock().unwrap() = closed;
            self.gate_changed.notify_all();
        }

        fn messages(&self) -> Vec<String> {
            self.records
                .lock()
                .unwrap()
                .iter()
                .map(|r| r.2.clone())
                .collect()
        }
    }

    fn wait_until(what: &str, cond: impl Fn() -> bool) {
        let deadline = Instant::now() + WAIT;
        while !cond() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Runs `f` under a scoped subscriber with the sink layer, then waits until
    /// the sink thread has delivered everything and ended.
    fn with_layer(recorder: &Arc<Recorder>, max_level: LogLevel, f: impl FnOnce()) {
        let sink: Arc<dyn LogSink> = recorder.clone();
        let (layer, thread) = SinkLayer::start(sink, max_level).unwrap();
        let subscriber = tracing_subscriber::registry().with(layer);
        tracing::subscriber::with_default(subscriber, f);
        wait_until("the sink thread to end", || thread.is_finished());
        thread.join().unwrap();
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

    /// The sink runs on `rustket-log` only, never on a thread that logs: the
    /// test thread, another std thread or a tokio worker.
    #[test]
    fn sink_runs_only_on_the_log_thread() {
        let recorder = Arc::new(Recorder::default());
        with_layer(&recorder, LogLevel::Debug, || {
            let dispatch = tracing::dispatcher::get_default(Clone::clone);
            tracing::debug!(target: "t", "from the test thread");
            let d = dispatch.clone();
            std::thread::spawn(move || {
                tracing::dispatcher::with_default(&d, || {
                    tracing::debug!(target: "t", "from a std thread");
                });
            })
            .join()
            .unwrap();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("worker")
                .build()
                .unwrap();
            runtime
                .block_on(runtime.spawn(async move {
                    tracing::dispatcher::with_default(&dispatch, || {
                        assert_eq!(std::thread::current().name(), Some("worker"));
                        tracing::debug!(target: "jni::vm::java_vm", "Attached thread worker");
                    });
                }))
                .unwrap();
        });
        assert_eq!(
            recorder.messages(),
            [
                "from the test thread",
                "from a std thread",
                "Attached thread worker"
            ]
        );
        let threads = recorder.threads.lock().unwrap();
        assert!(
            threads.iter().all(|t| t.as_deref() == Some(THREAD_NAME)),
            "{threads:?}"
        );
    }

    /// Lines of each thread arrive in the order they were logged, and none is
    /// lost while the queue has room.
    #[test]
    fn keeps_order_and_loses_nothing() {
        const THREADS: usize = 4;
        const LINES: usize = QUEUE_CAPACITY / THREADS / 2;
        let recorder = Arc::new(Recorder::default());
        with_layer(&recorder, LogLevel::Info, || {
            let dispatch = tracing::dispatcher::get_default(Clone::clone);
            let handles: Vec<_> = (0..THREADS)
                .map(|t| {
                    let d = dispatch.clone();
                    std::thread::spawn(move || {
                        tracing::dispatcher::with_default(&d, || {
                            for i in 0..LINES {
                                tracing::info!(target: "order", thread = t, i);
                            }
                        });
                    })
                })
                .collect();
            for h in handles {
                h.join().unwrap();
            }
        });
        let messages = recorder.messages();
        assert_eq!(messages.len(), THREADS * LINES);
        for t in 0..THREADS {
            let seen: Vec<usize> = messages
                .iter()
                .filter_map(|m| m.strip_prefix(&format!("thread={t} i=")))
                .map(|i| i.parse().unwrap())
                .collect();
            assert_eq!(seen, (0..LINES).collect::<Vec<_>>(), "thread {t}");
        }
    }

    /// While the sink is stuck in a call, logging more lines than the queue
    /// holds returns at once; the queued lines follow, then one warning with
    /// the exact number dropped.
    #[test]
    fn a_stuck_sink_never_blocks_the_logger() {
        const EXTRA: usize = 37;
        let recorder = Arc::new(Recorder::default());
        recorder.set_gate(true);
        let rec = recorder.clone();
        with_layer(&recorder, LogLevel::Info, || {
            tracing::info!(target: "t", "first");
            wait_until("the sink to take the first line", || {
                rec.entered.load(Ordering::SeqCst) == 1
            });
            let dispatch = tracing::dispatcher::get_default(Clone::clone);
            let logger = std::thread::spawn(move || {
                tracing::dispatcher::with_default(&dispatch, || {
                    for i in 0..QUEUE_CAPACITY + EXTRA {
                        tracing::info!(target: "t", i);
                    }
                });
            });
            // Done with the sink still stuck: the logger never waited.
            wait_until("the logger to finish", || logger.is_finished());
            logger.join().unwrap();
            assert_eq!(rec.entered.load(Ordering::SeqCst), 1);
            assert!(rec.records.lock().unwrap().is_empty());
            rec.set_gate(false);
        });
        let records = recorder.records.lock().unwrap();
        assert_eq!(
            records.len(),
            1 + QUEUE_CAPACITY + 1,
            "{:?}",
            records.last()
        );
        assert_eq!(records[0].2, "first");
        for (i, record) in records[1..=QUEUE_CAPACITY].iter().enumerate() {
            assert_eq!(record.2, format!("i={i}"));
        }
        assert_eq!(
            records[QUEUE_CAPACITY + 1],
            (
                LogLevel::Warn,
                DROPPED_TARGET.to_owned(),
                format!("{EXTRA} log lines dropped: the log sink fell behind")
            )
        );
    }

    /// The drop report comes before the first line queued after the drop.
    #[test]
    fn the_drop_report_comes_before_later_lines() {
        let recorder = Arc::new(Recorder::default());
        recorder.set_gate(true);
        let rec = recorder.clone();
        with_layer(&recorder, LogLevel::Info, || {
            tracing::info!(target: "t", "first");
            wait_until("the sink to take the first line", || {
                rec.entered.load(Ordering::SeqCst) == 1
            });
            for i in 0..=QUEUE_CAPACITY {
                tracing::info!(target: "t", i);
            }
            rec.set_gate(false);
            // Room again once the sink has taken a queued line.
            wait_until("the sink to catch up", || {
                rec.entered.load(Ordering::SeqCst) > 2
            });
            tracing::info!(target: "t", "later");
        });
        let messages = recorder.messages();
        let n = messages.len();
        assert_eq!(
            messages[n - 2..],
            [
                "1 log lines dropped: the log sink fell behind".to_owned(),
                "later".to_owned()
            ]
        );
    }

    /// An event the sink causes is dropped, a failing sink and a panicking
    /// one keep getting lines.
    #[test]
    fn survives_reentrancy_failure_and_panic() {
        let recorder = Arc::new(Recorder {
            reenter: true,
            fail: true,
            panic_on: Some("second"),
            ..Recorder::default()
        });
        with_layer(&recorder, LogLevel::Trace, || {
            tracing::info!("first");
            tracing::info!("second");
            tracing::info!("third");
        });
        assert_eq!(recorder.messages(), ["first", "second", "third"]);
    }

    /// The flag drops what the sink thread itself logs, under any dispatcher.
    #[test]
    fn events_on_the_sink_thread_are_dropped() {
        let recorder = Arc::new(Recorder::default());
        let sink: Arc<dyn LogSink> = recorder.clone();
        let (layer, thread) = SinkLayer::start(sink, LogLevel::Trace).unwrap();
        let dispatch = tracing::Dispatch::new(tracing_subscriber::registry().with(layer));
        tracing::dispatcher::with_default(&dispatch, || tracing::info!("kept"));
        let d = dispatch.clone();
        std::thread::spawn(move || {
            ON_SINK_THREAD.with(|f| f.set(true));
            tracing::dispatcher::with_default(&d, || tracing::info!("dropped"));
        })
        .join()
        .unwrap();
        drop(dispatch);
        wait_until("the sink thread to end", || thread.is_finished());
        assert_eq!(recorder.messages(), ["kept"]);
    }

    #[test]
    fn transport_targets_are_capped_at_info() {
        let pins: Targets = rocketchat::LOG_FILTER_PINS.parse().unwrap();
        assert!(pins.iter().count() >= 7, "{pins:?}");
        let recorder = Arc::new(Recorder::default());
        with_layer(&recorder, LogLevel::Trace, || {
            tracing::trace!(target: "tungstenite::protocol", "frame with a token");
            tracing::debug!(target: "reqwest::connect", "dropped");
            tracing::trace!(target: "rustls", "dropped");
            tracing::debug!(target: "hyper_util::client", "dropped");
            tracing::debug!(target: "meteor_ddp::driver", "dropped frame");
            tracing::info!(target: "reqwest", "kept info");
            tracing::trace!(target: "rocketchat::rest", "kept trace");
        });
        assert_eq!(recorder.messages(), ["kept info", "kept trace"]);

        // A lower maximum also applies to the pinned targets.
        let recorder = Arc::new(Recorder::default());
        with_layer(&recorder, LogLevel::Warn, || {
            tracing::info!(target: "reqwest", "dropped");
            tracing::warn!(target: "reqwest", "kept");
        });
        assert_eq!(recorder.messages(), ["kept"]);
    }

    /// Addresses never reach the sink, whatever logs them; other text stays.
    /// Seen to catch: a line passed as it is (the history page warning
    /// quoted the REST address through reqwest's error, B-12).
    #[test]
    fn addresses_are_redacted() {
        let cases = [
            (
                "history page failed error=HTTP request failed: error sending request for url (http://10.0.2.2:3000/api/v1/channels.history?roomId=r1&count=50)",
                "history page failed error=HTTP request failed: error sending request for url (<url>)",
            ),
            (
                "session start failed; retrying server=https://u:p@chat.example.com/sub attempt=2",
                "session start failed; retrying server=<url> attempt=2",
            ),
            (
                "ws url \"wss://x.example/websocket\" closed",
                "ws url \"<url>\" closed",
            ),
            ("a (https://x.example/a_(b)) b", "a (<url>) b"),
            ("no address here: a://", "no address here: <url>"),
            ("ratio 3://4 and ://x", "ratio 3://4 and ://x"),
            ("plain line", "plain line"),
        ];
        for (input, want) in cases {
            assert_eq!(redact_urls(input), want, "{input}");
        }
        let recorder = Arc::new(Recorder::default());
        with_layer(&recorder, LogLevel::Trace, || {
            tracing::warn!(target: "t", error = "for url (https://chat.example.com/api/v1/x)", "failed");
        });
        let records = recorder.records.lock().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].2, "failed error=for url (<url>)");
    }

    /// A long text is redacted in time that grows with its length, and a
    /// line is cut before that.
    #[test]
    fn redaction_is_linear() {
        let start = std::time::Instant::now();
        let texts = ["://", "1://", "a.1://)", ")://", "a:// ", "a://("];
        for part in texts {
            let _ = redact_urls(&part.repeat(100_000));
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(20));

        let recorder = Arc::new(Recorder::default());
        with_layer(&recorder, LogLevel::Trace, || {
            let text = format!("{} https://chat.example.com/x", "é".repeat(MAX_LINE));
            tracing::warn!(target: "t", "{text}");
            tracing::warn!(target: "t", "{} https://u:p@chat.example.com/x",
                "e".repeat(MAX_LINE - 20));
        });
        let messages = recorder.messages();
        assert!(messages[0].len() <= MAX_LINE && messages[0].ends_with('…'));
        assert!(messages[1].ends_with(" <url>"), "a cut address");
    }

    /// Control characters in a text someone else chose (a message id, a
    /// server's error) reach the sink written out, however the line carries
    /// them; ordinary text, tabs included, stays as it is. Seen to catch: a
    /// line passed as it is (`row reported` with a member's id).
    #[test]
    fn control_characters_are_escaped() {
        let recorder = Arc::new(Recorder::default());
        with_layer(&recorder, LogLevel::Trace, || {
            let id = "m1\nError forged\r\u{1b}[31m\u{9b}2J\u{202e}x\u{2028}";
            tracing::trace!(target: "t", id, at = 5, "row reported");
            tracing::debug!(target: "t", rid = %id, "display");
            tracing::debug!(target: "t", id = ?id, "debug");
            tracing::warn!(target: "t", "in the text: {id}");
            tracing::warn!(target: "t", error = "at http://x.example/a\nb", "url");
            tracing::info!(target: "t", name = "Zoë \\ \"Привет\"\t👩\u{200d}💻 ไทย", "plain");
        });
        let id = r"m1\nError forged\r\u{1b}[31m\u{9b}2J\u{202e}x\u{2028}";
        assert_eq!(
            recorder.messages(),
            [
                format!("row reported id={id} at=5"),
                format!("display rid={id}"),
                format!("debug id=\"{id}\""),
                format!("in the text: {id}"),
                r"url error=at <url>\nb".to_owned(),
                "plain name=Zoë \\ \"Привет\"\t👩\u{200d}💻 ไทย".to_owned(),
            ]
        );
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
