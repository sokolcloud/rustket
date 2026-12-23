//! Takes the links of the command line out of the process's arguments (Linux).
//!
//! A sign-in link holds a token, and on Linux the arguments of a process can be
//! read by every user of the computer for as long as it runs. So a start with a
//! link replaces itself (`exec`: the same process with the same environment)
//! with the same program whose only argument is [`LINK_ON_STDIN`], and which
//! finds the links in a pipe on its standard input, as a relaunch after an
//! update finds its signal (`updater::relaunch`).
//!
//! Nothing here can hold up a start: the pipe is filled before the `exec` and
//! read without waiting, and when anything fails the start goes on with the
//! links it has.

use std::ffi::{OsStr, OsString};
use std::io::{self, IsTerminal as _, Read, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::Command;

use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

use crate::cli;
use crate::single_instance::MAX_PAYLOAD;

/// Internal flag: the links are on standard input, each ended by a NUL.
pub const LINK_ON_STDIN: &str = "--link-on-stdin";

/// The links this process was started with, and why they still stand in its
/// arguments if they do. With links in the arguments this returns only when
/// the restart failed.
pub fn take_links() -> (Vec<String>, Option<io::Error>) {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut links = cli::links(&args);
    // A relaunch after an update uses standard input for something else.
    if cli::has_flag(&args, cli::WAIT_PARENT_FLAG) {
        return (links, None);
    }
    if cli::has_flag(&args, LINK_ON_STDIN) {
        links.extend(links_on_stdin());
        return (links, None);
    }
    if links.is_empty() {
        return (links, None);
    }
    let error = restart(&links);
    (links, Some(error))
}

/// Replaces this process; returns only on failure.
fn restart(links: &[String]) -> io::Error {
    let command = own_program().and_then(|exe| {
        let mut command = Command::new(exe);
        if let Some(arg0) = std::env::args_os().next() {
            command.arg0(arg0);
        }
        give_links(&mut command, links)?;
        Ok(command)
    });
    match command {
        Ok(mut command) => crate::reexec::exec(&mut command),
        Err(e) => e,
    }
}

/// The path of the running program, if starting it starts this program again:
/// the file may have been replaced since, and a program run through the
/// dynamic loader names the loader.
fn own_program() -> io::Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    let running = std::fs::metadata("/proc/self/exe")?;
    let at_path = std::fs::metadata(&exe)?;
    if (running.dev(), running.ino()) != (at_path.dev(), at_path.ino()) || is_loader(&exe) {
        return Err(io::Error::other("the program cannot be started again"));
    }
    Ok(exe)
}

/// `ld-linux-x86-64.so.2`, `ld-musl-x86_64.so.1`, `ld.so`, …
fn is_loader(exe: &Path) -> bool {
    let name = exe
        .file_name()
        .unwrap_or(OsStr::new(""))
        .to_string_lossy()
        .into_owned();
    name.starts_with("ld-") || name.starts_with("ld.") || name.contains(".so.")
}

/// Makes `links` the ones `command` starts with, on its standard input. Fails
/// when they do not fit into the pipe, whose reader does not run yet.
pub fn give_links(command: &mut Command, links: &[String]) -> io::Result<()> {
    let mut bytes = Vec::new();
    for link in links {
        bytes.extend_from_slice(link.as_bytes());
        bytes.push(0);
    }
    if bytes.len() as u64 > MAX_PAYLOAD {
        return Err(io::Error::other("the link is too long"));
    }
    let (reader, mut writer) = io::pipe()?;
    fcntl_setfl(&writer, fcntl_getfl(&writer)? | OFlags::NONBLOCK)?;
    writer.write_all(&bytes)?;
    command.arg(LINK_ON_STDIN).stdin(reader);
    Ok(())
}

fn links_on_stdin() -> Vec<String> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Vec::new();
    }
    // The links were written before this program started: never wait.
    let Ok(()) = fcntl_getfl(&stdin).and_then(|f| fcntl_setfl(&stdin, f | OFlags::NONBLOCK)) else {
        return Vec::new();
    };
    read_links(stdin)
}

/// Bounded; an error ends the input.
fn read_links(input: impl Read) -> Vec<String> {
    let mut bytes = Vec::new();
    let _ = input.take(MAX_PAYLOAD).read_to_end(&mut bytes);
    cli::links(
        bytes
            .split(|b| *b == 0)
            .filter(|link| !link.is_empty())
            .map(|link| OsString::from(String::from_utf8_lossy(link).into_owned())),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn links_are_read_bounded_and_without_flags() {
        let text = b"rocketchat://room?host=a\0--version\0\0rocketchat:b\nc\0";
        assert_eq!(
            read_links(&text[..]),
            ["rocketchat://room?host=a", "rocketchat:b\nc"]
        );
        assert!(read_links(io::empty()).is_empty());
        let got = read_links(io::repeat(b'a'));
        assert_eq!(got[0].len() as u64, MAX_PAYLOAD);
    }

    /// The pipe is written with nobody reading, so what may not fit is refused.
    #[test]
    fn links_that_do_not_fit_are_refused() {
        let long = "x".repeat(MAX_PAYLOAD as usize);
        assert!(give_links(&mut Command::new("true"), &[long]).is_err());
        assert!(give_links(&mut Command::new("true"), &["x".to_owned()]).is_ok());
    }

    #[test]
    fn a_loader_is_not_the_program() {
        for loader in ["/lib64/ld-linux-x86-64.so.2", "/lib/ld-musl-x86_64.so.1"] {
            assert!(is_loader(Path::new(loader)), "{loader}");
        }
        for program in ["/usr/bin/rustket", "/opt/ld/rustket-0.6.0"] {
            assert!(!is_loader(Path::new(program)), "{program}");
        }
    }
}
