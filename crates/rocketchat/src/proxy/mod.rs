//! Which way a connection goes: direct, or through which proxy. This is the only place that
//! decides it, for HTTP and for the WebSocket. HTTP requests go out only through a [`Client`].
//!
//! [`current`] gives the rules of the process. Until [`set`] is called they are those of the
//! environment, read once. With [`Choice::System`] and no proxy in the environment they follow
//! the system's settings: a thread, `rustket-proxy`, reads them when somebody asks and the last
//! reading is older than five seconds. It ends after each reading, there is never more than one,
//! and one that fails or hangs leaves the rules as they are.
//!
//! A proxy's user name and password stand in no `Debug` output, error or log line; only
//! [`Pass::proxy`], [`Rules::route`] and [`Rules::address`] hand them out, for the connection
//! itself.

mod bypass;
mod client;
// Each system uses its own reader.
#[cfg_attr(not(test), allow(dead_code))]
mod formats;
mod gate;
mod rules;
mod system;

use std::collections::BTreeSet;
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant};

use tracing::{info, warn};
use url::Url;

pub use bypass::Bypass;
pub use client::{Client, RequestBuilder};
pub use gate::{Pass, Via};
pub use meteor_ddp::{Proxy, ProxyFailure, ProxyScheme, SignIn};
pub use rules::{Choice, Entry, Origin, Rules, Unsupported, parse_address};

use rules::{Environment, Found};
use system::Reader;

/// How old a reading of the system's settings may be.
const FRESH: Duration = Duration::from_secs(5);
/// How long [`set`] waits for a reading.
const READ_WITHIN: Duration = Duration::from_secs(1);
/// Most of a file or an output that is read.
#[cfg_attr(windows, allow(dead_code))]
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
const MAX_SETTINGS: usize = 256 * 1024;

/// The rules in force.
#[derive(Debug)]
pub struct Installed {
    /// Which way each address goes.
    pub rules: Rules,
    /// Another number for other rules.
    pub revision: u64,
}

static PROCESS: LazyLock<Arc<Process>> =
    LazyLock::new(|| Process::new(Environment::of_process(), system::reader()));

/// The rules in force. Never waits for the system.
pub fn current() -> Arc<Installed> {
    PROCESS.current()
}

/// Puts the person's choice in force. The proxies of the new rules are new ones: what was known
/// about their sign-ins is forgotten. With [`Choice::System`] it waits up to one second for the
/// system's settings when they are read anew; what comes later is taken up when it comes.
pub fn set(choice: Choice) {
    PROCESS.set(choice);
}

/// Whether the system's settings are followed and their last reading failed: that [`current`]
/// has no proxy then says nothing about them.
pub fn system_unread() -> bool {
    PROCESS.system_unread()
}

/// The servers that answered a request without a proxy in this run: host and port.
static REACHED: Mutex<BTreeSet<(String, u16)>> = Mutex::new(BTreeSet::new());

/// Most servers in [`REACHED`].
const MAX_REACHED: usize = 256;

fn server_of(url: &Url) -> Option<(String, u16)> {
    Some((url.host_str()?.to_owned(), url.port_or_known_default()?))
}

/// `url`'s server answered a direct request.
fn note_reached(url: &Url) {
    let mut reached = REACHED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(server) = server_of(url).filter(|_| reached.len() < MAX_REACHED) {
        reached.insert(server);
    }
}

/// Whether `url`'s server has answered a request without a proxy in this run.
pub fn reached_directly(url: &Url) -> bool {
    let reached = REACHED.lock().unwrap_or_else(PoisonError::into_inner);
    server_of(url).is_some_and(|server| reached.contains(&server))
}

/// Forgets that sign-ins were refused: the next connection tries again.
pub fn retry_sign_in() {
    for via in PROCESS.installed().rules.vias() {
        via.retry();
    }
}

/// What [`PROCESS`] is, apart so that tests can have one of their own.
struct Process {
    environment: Environment,
    installed: RwLock<Arc<Installed>>,
    /// Never locked while the system is read.
    following: Mutex<Following>,
    has_read: Condvar,
}

struct Following {
    /// The system's settings are in force.
    on: bool,
    /// `None` while a thread has it.
    reader: Option<Reader>,
    /// When the last reading ended.
    last: Option<Instant>,
    /// The last reading failed.
    failed: bool,
    /// The last good reading.
    found: Found,
}

impl Process {
    fn new(environment: Environment, reader: Option<Reader>) -> Arc<Self> {
        let rules = Rules::system(&environment, &Found::default(), None);
        Arc::new(Self {
            environment,
            installed: RwLock::new(Arc::new(Installed { rules, revision: 1 })),
            following: Mutex::new(Following {
                on: false,
                reader,
                last: None,
                failed: false,
                found: Found::default(),
            }),
            has_read: Condvar::new(),
        })
    }

    fn following(&self) -> MutexGuard<'_, Following> {
        let following = self.following.lock();
        following.unwrap_or_else(PoisonError::into_inner)
    }

    fn installed(&self) -> Arc<Installed> {
        let installed = self.installed.read();
        Arc::clone(&installed.unwrap_or_else(PoisonError::into_inner))
    }

    fn system_unread(&self) -> bool {
        let following = self.following();
        following.on && following.failed
    }

    fn install(&self, rules: Rules) {
        info!(?rules, "other rules for the way through a proxy");
        let installed = self.installed.write();
        let mut installed = installed.unwrap_or_else(PoisonError::into_inner);
        *installed = Arc::new(Installed {
            rules,
            revision: installed.revision + 1,
        });
    }

    fn current(self: &Arc<Self>) -> Arc<Installed> {
        self.refresh();
        self.installed()
    }

    fn set(self: &Arc<Self>, choice: Choice) {
        let mut following = self.following();
        following.on = false;
        let rules = match choice {
            Choice::System => {
                following.on = !self.environment.names_a_proxy();
                Rules::system(&self.environment, &following.found, None)
            }
            Choice::None => Rules::direct(),
            Choice::Manual {
                address,
                bypass,
                sign_in,
            } => Rules::manual(&address, &bypass, sign_in),
        };
        self.install(rules);
        drop(following);
        if self.refresh() {
            let _ = self
                .has_read
                .wait_timeout_while(self.following(), READ_WITHIN, |f| f.reader.is_none());
        }
    }

    /// Has the system read again when it is time; whether a thread was started.
    fn refresh(self: &Arc<Self>) -> bool {
        let mut following = self.following();
        if !following.on || following.last.is_some_and(|at| at.elapsed() < FRESH) {
            return false;
        }
        let Some(reader) = following.reader.take() else {
            return false;
        };
        drop(following);
        let mut turn = Turn {
            process: Arc::clone(self),
            reader: Some(reader),
            failed: true,
        };
        // When no thread can be started, dropping the closure ends the turn.
        std::thread::Builder::new()
            .name("rustket-proxy".into())
            .spawn(move || turn.read())
            .is_ok()
    }

    /// Takes a reading up; the proxies that stayed the same keep what is known about them.
    fn take_up(&self, found: Found) {
        let mut following = self.following();
        if following.found == found {
            return;
        }
        if following.on {
            let before = self.installed();
            self.install(Rules::system(
                &self.environment,
                &found,
                Some(&before.rules),
            ));
        }
        following.found = found;
    }
}

/// One reading. However it ends, the reader goes back to its place.
struct Turn {
    process: Arc<Process>,
    reader: Option<Reader>,
    failed: bool,
}

impl Turn {
    fn read(&mut self) {
        if let Some(found) = self.reader.as_mut().and_then(|read| read()) {
            self.process.take_up(found);
            self.failed = false;
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut following = self.process.following();
        following.reader = self.reader.take();
        following.last = Some(Instant::now());
        // Once for failures in a row.
        if self.failed && !following.failed {
            warn!("the system's proxy settings could not be read");
        }
        following.failed = self.failed;
        self.process.has_read.notify_all();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    use url::Url;

    use super::*;

    fn found(proxy: &str) -> Found {
        Found {
            http: rules::slot(proxy),
            https: rules::slot(proxy),
            ..Found::default()
        }
    }

    fn shown(process: &Process) -> String {
        match process.installed().rules.http() {
            Entry::Via(via) => via.to_string(),
            other => format!("{other:?}"),
        }
    }

    /// The last reading is as old as it may get.
    fn age(process: &Process) {
        process.following().last = Instant::now().checked_sub(FRESH);
    }

    fn until(what: &str, holds: impl Fn() -> bool) {
        let began = Instant::now();
        while !holds() {
            assert!(began.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn at_rest(process: &Process) -> bool {
        process.following().reader.is_some()
    }

    /// A process whose system answers with what the test sends; a closed channel panics.
    fn told() -> (Arc<Process>, mpsc::Sender<Option<Found>>, Arc<AtomicUsize>) {
        let (sender, receiver) = mpsc::channel::<Option<Found>>();
        let reads = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&reads);
        let reader: Reader = Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            receiver.recv().unwrap()
        });
        let process = Process::new(Environment::default(), Some(reader));
        (process, sender, reads)
    }

    #[test]
    fn the_systems_settings_are_followed() {
        let (process, system, reads) = told();
        // Nobody chose the system yet.
        process.current();
        assert_eq!(reads.load(Ordering::SeqCst), 0);

        system.send(Some(found("a.test"))).unwrap();
        process.set(Choice::System);
        // The first call waited, and did not have to be followed by another.
        assert_eq!(shown(&process), "http://a.test:80");
        until("the thread ends", || at_rest(&process));
        assert!(!process.refresh(), "the reading is fresh");
        let first = process.current();

        // The same again is no new revision.
        system.send(Some(found("a.test"))).unwrap();
        age(&process);
        assert_eq!(process.current().revision, first.revision);
        until("a second reading", || {
            reads.load(Ordering::SeqCst) == 2 && at_rest(&process)
        });
        assert_eq!(process.installed().revision, first.revision);

        // A change that leaves the proxy keeps it with what is known about it.
        let mut changed = found("a.test");
        changed.bypass = Bypass::parse("b.test");
        system.send(Some(changed)).unwrap();
        age(&process);
        process.current();
        until("a change", || {
            process.installed().revision == first.revision + 1
        });
        assert_eq!(
            process.installed().rules.http().id(),
            first.rules.http().id()
        );
        until("the thread ends", || at_rest(&process));

        // Not while another choice is in force; the system's comes back at once.
        process.set(Choice::None);
        age(&process);
        assert!(matches!(process.current().rules.http(), Entry::Direct));
        assert_eq!(reads.load(Ordering::SeqCst), 3);
        // The call waits for what the system says now, and takes nothing older.
        let of_system = Arc::clone(&process);
        let answers = std::thread::spawn(move || {
            until("a reading for the choice", || {
                !at_rest(&of_system) && matches!(shown(&of_system).as_str(), "http://a.test:80")
            });
            system.send(Some(found("b.test"))).unwrap();
            system
        });
        process.set(Choice::System);
        assert_eq!(shown(&process), "http://b.test:80");
        assert_ne!(
            process.installed().rules.http().id(),
            first.rules.http().id()
        );
        drop(answers.join().unwrap());
    }

    #[test]
    fn a_reading_that_fails_changes_nothing() {
        let (process, system, reads) = told();
        system.send(Some(found("a.test"))).unwrap();
        process.set(Choice::System);
        until("the thread ends", || at_rest(&process));
        let before = process.installed().revision;
        assert!(!process.system_unread());

        system.send(None).unwrap();
        age(&process);
        process.current();
        until("it fails", || {
            reads.load(Ordering::SeqCst) == 2 && at_rest(&process)
        });
        assert!(process.system_unread());
        // Now each reading panics.
        drop(system);
        for n in 3..5 {
            age(&process);
            process.current();
            until("it panics", || {
                reads.load(Ordering::SeqCst) == n && at_rest(&process)
            });
        }
        assert_eq!(process.installed().revision, before);
        assert_eq!(shown(&process), "http://a.test:80");
        // It counts only where the system's are asked for.
        process.set(Choice::None);
        assert!(!process.system_unread());
    }

    #[test]
    fn a_reader_that_hangs_holds_nobody_up() {
        let (process, system, reads) = told();
        let began = Instant::now();
        process.set(Choice::System);
        let waited = began.elapsed();
        assert!(waited >= READ_WITHIN && waited < READ_WITHIN * 10);
        assert!(matches!(process.installed().rules.http(), Entry::Direct));
        // One thread at most, and neither call waits for it.
        for _ in 0..50 {
            age(&process);
            process.current();
        }
        process.set(Choice::System);
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        assert!(!at_rest(&process));
        // What comes late is taken up.
        system.send(Some(found("late.test"))).unwrap();
        until("it is taken up", || {
            shown(&process) == "http://late.test:80"
        });
    }

    #[test]
    fn a_late_reading_does_not_undo_a_choice() {
        let (process, system, _) = told();
        process.set(Choice::System);
        process.set(Choice::Manual {
            address: "mine.test".into(),
            bypass: String::new(),
            sign_in: SignIn::None,
        });
        system.send(Some(found("late.test"))).unwrap();
        until("the thread ends", || at_rest(&process));
        assert_eq!(shown(&process), "http://mine.test:80");
        assert_eq!(process.installed().rules.origin(), Origin::Manual);
        process.set(Choice::System);
        assert_eq!(shown(&process), "http://late.test:80");
    }

    #[test]
    fn a_proxy_in_the_environment_stands_before_the_system() {
        let reader: Reader = Box::new(|| None);
        let environment =
            Environment::read(|name| (name == "HTTPS_PROXY").then(|| "env.test:1".into()));
        let process = Process::new(environment, Some(reader));
        process.set(Choice::System);
        let rules = &process.current().rules;
        assert_eq!(rules.origin(), Origin::Environment);
        assert!(matches!(rules.http(), Entry::Direct));
        assert!(matches!(rules.https(), Entry::Via(via) if via.to_string() == "http://env.test:1"));
        assert!(!process.refresh() && process.following().last.is_none());
        process.set(Choice::None);
        assert!(matches!(process.current().rules.https(), Entry::Direct));
    }

    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<String>>>);

    impl tracing::field::Visit for Log {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.0.lock().unwrap().push(format!("{field}={value:?}"));
        }
    }

    impl tracing::Subscriber for Log {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            event.record(&mut self.clone());
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    #[test]
    fn a_failed_reading_and_other_rules_are_logged_once() {
        let log = Log::default();
        // With one alone, a line first met on another thread would count as switched off.
        let _second = tracing::Dispatch::new(log.clone());
        let _guard = tracing::subscriber::set_default(log.clone());
        let process = Process::new(Environment::default(), Some(Box::new(|| None)));
        process.following().on = true;
        let read = |found: Option<Found>| {
            drop(process.following().reader.take());
            let mut turn = Turn {
                process: Arc::clone(&process),
                reader: Some(Box::new(move || found.clone())),
                failed: true,
            };
            turn.read();
            drop(turn);
            let lines = std::mem::take(&mut *log.0.lock().unwrap());
            let has = |what| lines.iter().filter(|l| l.contains(what)).count();
            assert!(!lines.iter().any(|l| l.contains("secret")));
            (has("could not be read"), has("p.test:80"))
        };
        assert_eq!(read(None), (1, 0));
        assert_eq!(read(None), (0, 0));
        assert_eq!(read(Some(found("http://ann:secret@p.test"))), (0, 1));
        assert_eq!(read(Some(found("http://ann:secret@p.test"))), (0, 0));
        assert_eq!(read(None), (1, 0));
    }

    /// Without a reader, as on a phone.
    #[test]
    fn without_a_reader_the_environment_is_all() {
        let process = Process::new(Environment::default(), None);
        let began = Instant::now();
        process.set(Choice::System);
        assert!(began.elapsed() < READ_WITHIN);
        assert!(matches!(process.current().rules.http(), Entry::Direct));
    }

    /// The rules of the process itself, in a process of its own.
    #[test]
    fn the_process_has_its_rules() {
        const CHILD: &str = "RUSTKET_TEST_PROXY_OF_PROCESS";
        let url = |url| Url::parse(url).unwrap();
        if std::env::var_os(CHILD).is_some() {
            let first = current();
            assert_eq!(first.rules.origin(), Origin::Environment);
            let to = |rules: &Rules, at| match rules.entry(&url(at)) {
                Entry::Via(via) => via.to_string(),
                other => format!("{other:?}"),
            };
            assert_eq!(to(&first.rules, "ws://a.test"), "socks5://all.test:1080");
            assert_eq!(to(&first.rules, "wss://a.test"), "http://upper.test:1");
            assert_eq!(to(&first.rules, "https://no.test"), "Direct");
            set(Choice::Manual {
                address: "mine.test".into(),
                bypass: String::new(),
                sign_in: SignIn::None,
            });
            assert_ne!(current().revision, first.revision);
            assert_eq!(to(&current().rules, "ws://no.test"), "http://mine.test:80");
            retry_sign_in();
            return;
        }
        let name = concat!(module_path!(), "::the_process_has_its_rules");
        let name = name.split_once("::").unwrap().1;
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", name]).env(CHILD, "1");
        for var in ["ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY"] {
            child.env_remove(var).env_remove(var.to_ascii_lowercase());
        }
        let out = child
            .env("ALL_PROXY", "socks5://all.test")
            .env("HTTPS_PROXY", "upper.test:1")
            .env("NO_PROXY", "no.test")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{said}");
        assert!(said.contains("1 passed"), "{said}");
    }
}
