//! Replacing the process with another start of the program (`exec`).

use std::io;
use std::os::unix::process::CommandExt as _;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set once an attempt was refused.
static REFUSED: AtomicBool = AtomicBool::new(false);

/// Replaces this process by `command`; returns only on failure, and then the
/// process can go on: a write to a closed pipe or connection is an error again
/// and does not end it.
///
/// There is no second attempt after a refused one: it would set the signal
/// back again, and the handler can be installed only once.
pub fn exec(command: &mut Command) -> io::Error {
    if REFUSED.swap(true, Ordering::Relaxed) {
        return io::Error::other("an earlier restart was refused");
    }
    let error = command.exec();
    // The standard library sets SIGPIPE to its default action before the
    // attempt and leaves it so.
    if let Err(e) = catch_sigpipe() {
        return io::Error::new(error.kind(), format!("{error} (SIGPIPE: {e})"));
    }
    error
}

/// Gives SIGPIPE a handler, which only wakes a listener that nobody has. It
/// stays for the life of the process, also without the runtime; a program
/// started later begins with the default action.
fn catch_sigpipe() -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()?;
    let _context = runtime.enter();
    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::pipe()).map(drop)
}
