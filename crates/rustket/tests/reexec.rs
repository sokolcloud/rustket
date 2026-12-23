//! A refused restart leaves a process that can go on (`rustket::reexec`). In a
//! test binary of its own: the signal's action belongs to the whole process.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::io::{ErrorKind, Write as _};
use std::process::Command;

#[test]
fn a_refused_restart_keeps_closed_pipes_harmless() {
    let dir = tempfile::tempdir().unwrap();
    // Twice: a start can want two restarts.
    for refused in [ErrorKind::NotFound, ErrorKind::Other] {
        let error = rustket::reexec::exec(&mut Command::new(dir.path().join("missing")));
        assert_eq!(error.kind(), refused);
        for _ in 0..2 {
            let (reader, mut writer) = std::io::pipe().unwrap();
            drop(reader);
            assert_eq!(
                writer.write(b"x").unwrap_err().kind(),
                ErrorKind::BrokenPipe
            );
        }
    }
}
