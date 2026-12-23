//! The mock Rocket.Chat of the facade tests as a program: tests in Swift or
//! Kotlin ask its control server for servers of their own (`control.rs`) with
//! a chosen content (`scenes.rs`). Loopback only.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod control;
#[path = "../../rustket-ffi/tests/support/mock_rc.rs"]
mod mock_rc;
mod scenes;

const HELP: &str = "\
rustket-mock-rc: a mock Rocket.Chat server on 127.0.0.1 for the mobile apps' tests.

It starts a control server on a free port, writes its address (one line) to the
standard output and runs until it is killed. It reads its answers from
crates/rocketchat/tests/fixtures of the checkout it was built in.

A started server stays until the program ends and holds about 4 open files: with
macOS's usual limit of 256 one run has room for about 60. Raise the limit
(ulimit -n) before it starts when the tests need more.

    POST /__mock/start?scene=<name>    a new server: {\"id\":1,\"url\":\"http://127.0.0.1:41234\"}
    GET  /__mock/requests?id=1         its REST requests: [{\"method\",\"path\",\"query\"}]
    GET  /__mock/sockets?id=1          its WebSockets: {\"opened\":1,\"live\":1}
    POST /__mock/kill?id=1             drop the live WebSockets
    POST /__mock/refuse?id=1&on=true   drop every new connection (on=false: accept again)
    POST /__mock/revoke?id=1           the signed-in user's token is no longer valid

Options:
    --url-file <path>  write the address to this file too (renamed into place).
                       Delete a file of an earlier run before you start the
                       program: it is replaced only once the new server is up
    -h, --help         this text
";

fn main() -> ExitCode {
    let mut url_file = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--url-file") => match args.next() {
                Some(path) => url_file = Some(PathBuf::from(path)),
                None => return usage("--url-file needs a path"),
            },
            Some("-h" | "--help") => {
                print!("{HELP}");
                return ExitCode::SUCCESS;
            }
            _ => return usage(&format!("unknown argument {}", arg.display())),
        }
    }
    let line = format!("{}\n", control::start().url());
    if let Some(path) = url_file
        && let Err(e) = write_whole(&path, &line)
    {
        eprintln!("rustket-mock-rc: {}: {e}", path.display());
        return ExitCode::FAILURE;
    }
    let mut out = std::io::stdout();
    if let Err(e) = out.write_all(line.as_bytes()).and_then(|()| out.flush()) {
        eprintln!("rustket-mock-rc: standard output: {e}");
        return ExitCode::FAILURE;
    }
    // The servers run on threads of their own.
    loop {
        std::thread::park();
    }
}

fn usage(problem: &str) -> ExitCode {
    eprintln!("rustket-mock-rc: {problem}\n\n{HELP}");
    ExitCode::from(2)
}

/// Writes `path` under another name in its directory and renames it into
/// place: a reader never sees it half written.
fn write_whole(path: &Path, content: &str) -> std::io::Result<()> {
    let mut name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("not a file name"))?
        .to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let part = path.with_file_name(name);
    std::fs::write(&part, content)?;
    std::fs::rename(&part, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&part);
    })
}
