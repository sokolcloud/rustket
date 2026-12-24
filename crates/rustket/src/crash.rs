//! What a crash (a panic in any thread) leaves behind: one line in
//! `crash.log` in the log folder, always, and the same line in the
//! diagnostic log when that is kept. It names the version, the system, the
//! thread and the place in the code. The panic's text is written only when it
//! is a literal of the source: one put together at run time can quote what
//! was being worked on, a message for example. Nothing is sent anywhere.
//!
//! The line does not go through `tracing`, and no lock of the logger is
//! taken: the panicking thread may hold it. Each file is opened for the one
//! line and gets it in a single appending write, so it holds together next to
//! the logger's own lines and whatever a rotation does meanwhile.

use std::cell::Cell;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write as _};
use std::panic::{Location, PanicHookInfo};
use std::path::{Path, PathBuf};

use crate::logging;

/// The file in the log folder ([`logging::default_dir`]).
pub const FILE_NAME: &str = "crash.log";
/// The previous file, replaced when the current one is full.
pub const OLD_FILE_NAME: &str = "crash.1.log";
/// A file of this size takes no further line.
const MAX_BYTES: u64 = 256 * 1024;

/// Texts of the second panic with which Rust ends the process when the first
/// one cannot unwind (from a system's callback, from a destructor).
const FOLLOW_UPS: [&str; 2] = [
    "panic in a function that cannot unwind",
    "panic in a destructor during cleanup",
];

thread_local! {
    /// This thread has noted a panic.
    static NOTED: Cell<bool> = const { Cell::new(false) };
}

/// Notes every panic from now on in `dir`, then does what the hook before
/// did (the text on standard error). `diagnostic_log`: the log file is kept
/// there too. The folder is created at the first crash.
pub fn install(dir: Option<PathBuf>, diagnostic_log: bool) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = &dir {
            note(dir, diagnostic_log, info);
        }
        previous(info);
    }));
}

fn note(dir: &Path, diagnostic_log: bool, info: &PanicHookInfo<'_>) {
    let text = info.payload().downcast_ref::<&'static str>().copied();
    let noted = NOTED.try_with(|n| n.replace(true)).unwrap_or(false);
    if noted && text.is_some_and(|t| FOLLOW_UPS.contains(&t)) {
        return;
    }
    let thread = std::thread::current();
    let line = entry(thread.name(), info.location(), text);
    let line = logging::escape_controls(line.as_bytes());
    // Nothing is left to do about an error here.
    let _ = logging::create_dir(dir).and_then(|()| append(dir, &line));
    if diagnostic_log {
        let _ = append_to(&dir.join(logging::FILE_NAME), &line);
    }
}

/// The line, in the format of the diagnostic log.
fn entry(thread: Option<&str>, at: Option<&Location<'_>>, text: Option<&str>) -> String {
    let mut line = format!(
        "{} ERROR {}: Rustket {} crashed {} thread={}",
        logging::timestamp(),
        module_path!(),
        env!("CARGO_PKG_VERSION"),
        logging::build(),
        thread.unwrap_or("unnamed"),
    );
    if let Some(at) = at {
        let _ = write!(
            line,
            " at={}:{}:{}",
            source_path(at.file()),
            at.line(),
            at.column()
        );
    }
    line.push_str(": ");
    line.push_str(text.unwrap_or("(text left out: it may quote data)"));
    line.push('\n');
    line
}

/// A dependency's file without the folder it was built in, which can name the
/// user who built it.
fn source_path(file: &str) -> &str {
    for marker in ["/registry/src/", "\\registry\\src\\"] {
        if let Some((_, rest)) = file.split_once(marker) {
            // Without the name of the registry's folder.
            return rest.split_once(['/', '\\']).map_or(rest, |(_, f)| f);
        }
    }
    file
}

/// Appends to `crash.log`; a full one becomes `crash.1.log` first.
fn append(dir: &Path, line: &[u8]) -> io::Result<()> {
    let path = dir.join(FILE_NAME);
    if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() >= MAX_BYTES) {
        let _ = fs::rename(&path, dir.join(OLD_FILE_NAME));
    }
    append_to(&path, line)
}

fn append_to(path: &Path, line: &[u8]) -> io::Result<()> {
    logging::open_append(path)?.write_all(line)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_line_names_the_place_and_no_builder() {
        let at = Location::caller();
        let line = entry(Some("main"), Some(at), Some("a literal"));
        assert!(line.contains(concat!(
            "Rustket ",
            env!("CARGO_PKG_VERSION"),
            " crashed os="
        )));
        assert!(line.contains(" thread=main at="), "{line}");
        assert!(line.contains(&format!("crash.rs:{}:", at.line())), "{line}");
        assert!(line.ends_with(": a literal\n"), "{line}");
        let line = entry(None, None, None);
        assert!(line.contains(" thread=unnamed: (text left out"), "{line}");

        for file in [
            "/home/me/.cargo/registry/src/index.crates.io-1949cf8c/iced-0.14.0/src/lib.rs",
            "C:\\Users\\me\\.cargo\\registry\\src\\index.crates.io-1949cf8c\\iced-0.14.0/src/lib.rs",
        ] {
            assert_eq!(source_path(file), "iced-0.14.0/src/lib.rs");
        }
        assert_eq!(
            source_path("crates/rustket/src/app.rs"),
            "crates/rustket/src/app.rs"
        );
    }

    /// The file has a limit and one predecessor.
    #[test]
    fn a_full_file_is_kept_once() {
        let dir = tempfile::tempdir().unwrap();
        let read = |name: &str| fs::read_to_string(dir.path().join(name)).unwrap();
        append(dir.path(), b"one\n").unwrap();
        append(dir.path(), b"two\n").unwrap();
        assert_eq!(read(FILE_NAME), "one\ntwo\n");
        let full = "x".repeat(usize::try_from(MAX_BYTES).unwrap());
        fs::write(dir.path().join(FILE_NAME), &full).unwrap();
        append(dir.path(), b"three\n").unwrap();
        assert_eq!(read(FILE_NAME), "three\n");
        assert_eq!(read(OLD_FILE_NAME), full);
    }
}
