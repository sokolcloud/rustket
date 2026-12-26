//! A start with a link takes it out of the process's arguments and hands it to
//! the running instance (`rustket::link_handover`). The running instance is the
//! test itself: the started program finds its socket, so it opens no window. It
//! also gets directories of its own and no display and no session bus.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use std::io::{PipeReader, Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rustket::link_handover::LINK_ON_STDIN;
use rustket::single_instance::{Endpoint, Guard, Instance, Listener, acquire, parse_payload};
use rustket_core::config::AppConfig;

const LINK: &str = "rocketchat://auth?host=chat.example.com&userId=u&token=the-token";
const PROGRAM: &str = env!("CARGO_BIN_EXE_rustket");
/// Logged when the hand-over failed.
const STAYS: &str = "the link stays in the arguments";
const WAIT: Duration = Duration::from_secs(120);

/// The running instance, with the started program's directories.
struct Running {
    home: tempfile::TempDir,
    listener: Listener,
    _guard: Guard,
}

/// A started program, stopped at the latest with the test. Its standard output
/// is a full pipe, so it stands still at its first log line, which comes after
/// the last restart, until [`Running::accept`] reads the output.
struct Started {
    child: Child,
    stdout: Option<PipeReader>,
    log: Option<JoinHandle<String>>,
}

impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Started {
    /// Waits until a file of the process under `/proc`, split at the NULs, is
    /// as `expected`. It may be unreadable during a restart. A failure names
    /// the variables of `environ` without their values: logs are public.
    fn wait_for(&self, file: &str, expected: impl Fn(&[String]) -> bool) -> Vec<String> {
        let deadline = Instant::now() + WAIT;
        loop {
            let bytes =
                std::fs::read(format!("/proc/{}/{file}", self.child.id())).unwrap_or_default();
            let parts: Vec<String> = String::from_utf8(bytes)
                .unwrap()
                .split_terminator('\0')
                .map(str::to_owned)
                .collect();
            if expected(&parts) {
                return parts;
            }
            let names = parts.iter().map(|p| p.split('=').next().unwrap_or(p));
            assert!(
                Instant::now() < deadline,
                "{file}: {:?}",
                names.collect::<Vec<_>>()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits for the end; the exit is a success and the log, which it returns,
    /// has no token.
    fn finish(mut self) -> String {
        let mut log = self.log.take().unwrap().join().unwrap();
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut log)
            .unwrap();
        assert!(self.child.wait().unwrap().success(), "{log}");
        assert!(!log.contains("the-token"), "{log}");
        log
    }
}

impl Running {
    fn new(hardware_acceleration: bool) -> Self {
        use std::os::unix::fs::PermissionsExt as _;
        let home = tempfile::tempdir().unwrap();
        let run = home.path().join("run");
        std::fs::create_dir(&run).unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut config = AppConfig::default();
        config.ui.hardware_acceleration = hardware_acceleration;
        config.save(&home.path().join("config/rustket")).unwrap();
        let endpoint = Endpoint {
            socket: Some(run.join("rustket.sock")),
            dir: run,
        };
        let Instance::Primary(listener, guard) = acquire(&endpoint, &[]).unwrap() else {
            panic!("the test is the running instance");
        };
        listener.set_nonblocking(true).unwrap();
        Self {
            home,
            listener,
            _guard: guard,
        }
    }

    fn start(&self, program: &Path, args: &[&str], stdin: Stdio) -> Started {
        let (stdout, full) = full_pipe();
        let dir = |name: &str| self.home.path().join(name);
        let child = Command::new(program)
            .args(args)
            .env("HOME", dir("home"))
            .env("XDG_RUNTIME_DIR", dir("run"))
            .env("XDG_CONFIG_HOME", dir("config"))
            .env("XDG_DATA_HOME", dir("data"))
            .env("XDG_CACHE_HOME", dir("cache"))
            .env("XDG_STATE_HOME", dir("state"))
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .env_remove("ICED_BACKEND")
            .env_remove("RUSTKET_SOFTWARE_REEXEC")
            .env_remove("RUST_LOG")
            .stdin(stdin)
            .stdout(full)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Started {
            child,
            stdout: Some(stdout),
            log: None,
        }
    }

    /// Lets the started program go on and takes its connection. What it sent
    /// can be read also after it has ended.
    fn accept(&self, started: &mut Started) -> UnixStream {
        let mut stdout = started.stdout.take().unwrap();
        started.log = Some(std::thread::spawn(move || {
            let mut log = String::new();
            stdout.read_to_string(&mut log).unwrap();
            log.trim_start().to_owned()
        }));
        let deadline = Instant::now() + WAIT;
        loop {
            // Asked first: it may connect and end between the two calls.
            let ended = started.child.try_wait().unwrap();
            match self.listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(WAIT)).unwrap();
                    return stream;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => panic!("{e}"),
            }
            assert_eq!(ended, None, "it ended");
            assert!(Instant::now() < deadline, "it never came");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// A pipe that takes nothing more until it is read.
fn full_pipe() -> (PipeReader, Stdio) {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    let (reader, mut writer) = std::io::pipe().unwrap();
    let flags = fcntl_getfl(&writer).unwrap();
    fcntl_setfl(&writer, flags | OFlags::NONBLOCK).unwrap();
    // Line ends of one memory page: whole or not at all.
    while writer.write(&[b'\n'; 4096]).is_ok() {}
    fcntl_setfl(&writer, flags).unwrap();
    (reader, writer.into())
}

fn links(mut stream: UnixStream) -> Vec<String> {
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).unwrap();
    parse_payload(&bytes)
}

#[test]
fn a_link_leaves_the_arguments() {
    for hardware_acceleration in [true, false] {
        let running = Running::new(hardware_acceleration);
        for args in [
            &[LINK][..],
            &["--", LINK],
            &["--unknown", LINK, "--version"],
        ] {
            let mut started = running.start(Path::new(PROGRAM), args, Stdio::null());
            // The restart for software drawing, the last one, hands the link on
            // as well.
            let software = |env: &[String]| env.iter().any(|v| v == "RUSTKET_SOFTWARE_REEXEC=1");
            if !hardware_acceleration {
                started.wait_for("environ", software);
            }
            started.wait_for("cmdline", |args| args == [PROGRAM, LINK_ON_STDIN]);
            let environ = started.wait_for("environ", |env| !env.is_empty());
            assert_eq!(software(&environ), !hardware_acceleration);
            assert!(!environ.iter().any(|v| v.contains("the-token")));
            let stream = running.accept(&mut started);
            assert_eq!(links(stream), [LINK], "{args:?}");
            started.finish();
        }
    }
}

/// A link longer than the pipe, and a program that is no longer at its path:
/// the start goes on with the link as it came.
#[test]
fn a_failed_hand_over_still_opens_the_link() {
    let running = Running::new(true);
    let long = format!("{LINK}&x={}", "x".repeat(70_000));
    let mut started = running.start(Path::new(PROGRAM), &[&long], Stdio::null());
    let stream = running.accept(&mut started);
    assert_eq!(links(stream), [long]);
    let log = started.finish();
    assert!(log.contains(STAYS), "{log}");

    // Next to the program: a hard link needs the same file system.
    let dir = tempfile::tempdir_in(PathBuf::from(PROGRAM).parent().unwrap()).unwrap();
    let path = dir.path().join("rustket");
    std::fs::hard_link(PROGRAM, &path).unwrap();
    let open = std::fs::File::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let gone = {
        use std::os::fd::AsRawFd as _;
        PathBuf::from(format!(
            "/proc/{}/fd/{}",
            std::process::id(),
            open.as_raw_fd()
        ))
    };
    let mut started = running.start(&gone, &[LINK], Stdio::null());
    let stream = running.accept(&mut started);
    assert_eq!(links(stream), [LINK]);
    let log = started.finish();
    assert!(log.contains(STAYS), "{log}");
}

/// The flag with an input that stays open and silent: the start does not wait.
#[test]
fn a_silent_input_does_not_hold_up_the_start() {
    let running = Running::new(true);
    let (silent, _open) = std::io::pipe().unwrap();
    let mut started = running.start(Path::new(PROGRAM), &[LINK_ON_STDIN], silent.into());
    let stream = running.accept(&mut started);
    assert!(links(stream).is_empty());
    started.finish();
}
