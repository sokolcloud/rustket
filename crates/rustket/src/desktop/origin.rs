//! The system's own mark for files that came from the Internet, put on every
//! file saved or opened from a message: the `Zone.Identifier` stream on
//! Windows (SmartScreen, Office's protected view) and the
//! `com.apple.quarantine` attribute on macOS (Gatekeeper). Linux has none.

use std::path::Path;

/// Marks the file at `path`. Best effort: a file system without streams or
/// attributes keeps the file unmarked, and the download goes on. Blocking.
pub fn mark(path: &Path) {
    #[cfg(any(windows, target_os = "macos"))]
    if let Err(e) = write_mark(path) {
        tracing::debug!(kind = ?e.kind(), "a saved file could not be marked");
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = path;
}

/// Zone 3 is the Internet. The address is not written: it names the server.
#[cfg_attr(not(windows), allow(dead_code))]
const ZONE: &str = "[ZoneTransfer]\r\nZoneId=3\r\n";

#[cfg(windows)]
fn stream_of(path: &Path) -> std::path::PathBuf {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    stream.into()
}

#[cfg(windows)]
fn write_mark(path: &Path) -> std::io::Result<()> {
    std::fs::write(stream_of(path), ZONE)
}

#[cfg(target_os = "macos")]
const QUARANTINE: &str = "com.apple.quarantine";

/// The attribute's value: flags (downloaded, not yet approved by the
/// user), the time in hexadecimal seconds, the app, and no event id.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn quarantine_value(unix_secs: u64) -> String {
    format!("0081;{unix_secs:08x};Rustket;")
}

#[cfg(target_os = "macos")]
fn write_mark(path: &Path) -> std::io::Result<()> {
    use rustix::fs::XattrFlags;
    // In the App Sandbox the system marks what the app writes: its mark stays.
    let flags = if cfg!(feature = "mas") {
        XattrFlags::CREATE
    } else {
        XattrFlags::empty()
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    match rustix::fs::setxattr(path, QUARANTINE, quarantine_value(now).as_bytes(), flags) {
        Err(rustix::io::Errno::EXIST) => Ok(()),
        r => Ok(r?),
    }
}

/// Whether the file at `path` carries the mark.
#[cfg(all(test, windows))]
pub fn is_marked(path: &Path) -> bool {
    std::fs::read_to_string(stream_of(path)).is_ok_and(|s| s == ZONE)
}

/// Whether the file at `path` carries the mark.
#[cfg(all(test, target_os = "macos"))]
pub fn is_marked(path: &Path) -> bool {
    let mut buf = [0u8; 256];
    rustix::fs::getxattr(path, QUARANTINE, &mut buf[..]).is_ok_and(|n| n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marks_are_in_the_systems_formats() {
        assert_eq!(ZONE, "[ZoneTransfer]\r\nZoneId=3\r\n");
        assert_eq!(quarantine_value(0x5f0c_1234), "0081;5f0c1234;Rustket;");
    }

    /// The failure is seen, and [`mark`] leaves nothing behind.
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_file_that_is_not_there_is_not_marked() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("missing").join("a.pdf");
        assert!(write_mark(&file).is_err());
        mark(&file);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
