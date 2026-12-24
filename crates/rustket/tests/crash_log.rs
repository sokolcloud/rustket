//! A crash leaves one line in the log folder (`rustket::crash`): a child
//! process of this test panics in the way its argument says.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;

use rustket::{crash, logging};
use tracing_subscriber::fmt::MakeWriter as _;

const DIR: &str = "RUSTKET_TEST_CRASH_DIR";
const CASE: &str = "RUSTKET_TEST_CRASH_CASE";
/// Stands for a message's text.
const PRIVATE: &str = "meet me at noon";

/// The child: does nothing when it is run as a test.
#[test]
fn child() {
    let (Ok(dir), Ok(case)) = (std::env::var(DIR), std::env::var(CASE)) else {
        return;
    };
    let dir = Path::new(&dir).join("logs");
    let kept = case != "log_off";
    let log = if kept {
        logging::create_dir(&dir).unwrap();
        // Small: many lines rotate it often.
        Some(logging::RotatingFile::with_limit(&dir, 2048).unwrap())
    } else {
        None
    };
    crash::install(Some(dir), kept);
    let private = std::env::var("RUSTKET_TEST_PRIVATE").unwrap();
    match case.as_str() {
        "literal" | "log_off" => panic!("a literal of the source"),
        "formatted" => panic!("cannot read {private}"),
        "slice" => {
            // What a wrong index into a text prints: the text.
            let end = private.len() + 1;
            let _ = std::hint::black_box(&private[..end]);
        }
        "thread" => {
            let t = std::thread::Builder::new().name("worker-7".into());
            let t = t.spawn(|| panic!("in another thread")).unwrap();
            assert!(t.join().is_err());
        }
        "lock_held" => {
            // As in the middle of a log line on this very thread.
            let log = log.unwrap();
            let _line = log.make_writer();
            panic!("under the lock");
        }
        "rotating" => {
            let log = log.unwrap();
            std::thread::scope(|s| {
                let (tx, rx) = std::sync::mpsc::channel::<()>();
                let log = &log;
                s.spawn(move || {
                    while rx.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty) {
                        log.write_line("a line of the log, again and again\n");
                    }
                });
                for _ in 0..200 {
                    let t = s.spawn(|| panic!("while it rotates"));
                    assert!(t.join().is_err());
                }
                drop(tx);
            });
        }
        "no_unwind" => {
            extern "C" fn callback() {
                panic!("from a callback");
            }
            callback();
        }
        other => unreachable!("{other}"),
    }
}

/// Runs the child and returns `crash.log` and `rustket.log`.
fn crash(case: &str) -> (String, Option<String>) {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child", "--nocapture", "--test-threads=1"])
        .env(DIR, dir.path())
        .env(CASE, case)
        .env("RUSTKET_TEST_PRIVATE", PRIVATE)
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(dir.path().join("stderr")).unwrap())
        .spawn()
        .unwrap();
    // A hook that waits for a lock would never end.
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > end {
            child.kill().unwrap();
            panic!("{case}: the crash hangs");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // What the hook before did is still done.
    let errors = std::fs::read(dir.path().join("stderr")).unwrap();
    assert!(
        String::from_utf8_lossy(&errors).contains("panicked at"),
        "{case}: nothing on standard error"
    );
    let logs = dir.path().join("logs");
    let read = |name: &str| std::fs::read_to_string(logs.join(name)).ok();
    (
        read(crash::FILE_NAME).unwrap_or_default(),
        read(logging::FILE_NAME),
    )
}

/// The one line of a crash in both files.
fn one_line(case: &str) -> String {
    let (crash, log) = crash(case);
    assert_eq!(crash.lines().count(), 1, "{case}: {crash:?}");
    assert_eq!(log.as_deref(), Some(crash.as_str()), "{case}");
    assert!(
        crash.contains(concat!("Rustket ", env!("CARGO_PKG_VERSION"), " crashed ")),
        "{crash}"
    );
    assert!(crash.contains("crash_log.rs:"), "{crash}");
    crash
}

#[test]
fn a_literal_is_written() {
    let line = one_line("literal");
    assert!(line.ends_with(": a literal of the source\n"), "{line}");
}

#[test]
fn a_formatted_text_is_not() {
    for case in ["formatted", "slice"] {
        let line = one_line(case);
        assert!(!line.contains("noon") && !line.contains("cannot"), "{line}");
        assert!(line.contains("text left out"), "{line}");
    }
}

/// The crash file does not depend on the log file's preference.
#[test]
fn without_a_log_there_is_still_the_crash_file() {
    let (crash, log) = crash("log_off");
    assert_eq!(crash.lines().count(), 1, "{crash:?}");
    assert_eq!(log, None);
}

#[test]
fn any_thread_is_named() {
    let line = one_line("thread");
    assert!(line.contains(" thread=worker-7 "), "{line}");
}

#[test]
fn the_logs_lock_is_not_waited_for() {
    let line = one_line("lock_held");
    assert!(line.ends_with(": under the lock\n"), "{line}");
}

/// Each crash has its whole line while another thread writes and rotates.
#[test]
fn a_rotation_loses_no_crash() {
    let (crash, _) = crash("rotating");
    assert_eq!(crash.lines().count(), 200);
    assert!(crash.lines().all(|l| l.ends_with(": while it rotates")));
}

/// Rust ends such a process with a second panic; the crash is still one.
#[test]
fn a_crash_in_a_callback_is_one_entry() {
    let line = one_line("no_unwind");
    assert!(line.ends_with(": from a callback\n"), "{line}");
}

/// The program itself keeps the note: without a display its start ends in a
/// crash. Its folders, bus and display are of this test only.
#[cfg(target_os = "linux")]
#[test]
fn the_program_notes_its_crash() {
    let home = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rustket"))
        .env_clear()
        .env("HOME", home.path())
        .env("XDG_RUNTIME_DIR", home.path())
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus")
        .current_dir(home.path())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > end {
            child.kill().unwrap();
            panic!("it runs without a display");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let mut found = Vec::new();
    let mut dirs = vec![home.path().to_owned()];
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                dirs.push(e.path());
            } else if e.file_name() == crash::FILE_NAME {
                found.push(std::fs::read_to_string(e.path()).unwrap());
            }
        }
    }
    assert_eq!(found.len(), 1);
    assert!(found[0].contains(" crashed "), "{found:?}");
}
