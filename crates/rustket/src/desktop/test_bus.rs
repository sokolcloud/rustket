//! A session bus of a test's own (`dbus-daemon`), never the user's. The
//! address comes from the environment, so such a test runs in a child process
//! of the test program: [`in_child`] starts it, [`Bus::of_child`] tells it
//! that it is the child.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use futures::{Stream, StreamExt as _};

const DIR: &str = "RUSTKET_TEST_BUS_DIR";

/// Runs the test `name` (its path in the crate) in a child process whose
/// session bus is one of its own.
pub fn in_child(name: &str) {
    if Command::new("dbus-daemon")
        .arg("--version")
        .stdout(Stdio::null())
        .status()
        .is_err()
    {
        assert!(std::env::var_os("CI").is_none(), "no dbus-daemon");
        eprintln!("skipped: no dbus-daemon");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(DIR, dir.path())
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}", socket(dir.path()).display()),
        )
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let errors = String::from_utf8_lossy(&out.stderr);
    // A panic of a background task does not fail the child's test.
    assert!(
        out.status.success() && text.contains("1 passed") && !errors.contains("panicked"),
        "{text}\n{errors}"
    );
}

fn socket(dir: &Path) -> PathBuf {
    dir.join("bus")
}

/// The child's bus. It starts no service by itself.
pub struct Bus {
    dir: PathBuf,
    daemon: Option<Child>,
}

impl Bus {
    /// `None` in the test program itself. The bus does not run yet.
    pub fn of_child() -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os(DIR)?);
        let config = format!(
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path={}</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/>
<allow eavesdrop="true"/><allow own="*"/></policy></busconfig>"#,
            socket(&dir).display()
        );
        std::fs::write(dir.join("bus.conf"), config).unwrap();
        Some(Self { dir, daemon: None })
    }

    pub async fn start(&mut self) {
        let daemon = Command::new("dbus-daemon")
            .arg(format!("--config-file={}/bus.conf", self.dir.display()))
            .arg("--nofork")
            .spawn()
            .unwrap();
        self.daemon = Some(daemon);
        tokio::time::timeout(Duration::from_secs(20), async {
            while zbus::Connection::session().await.is_err() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the bus starts");
    }

    pub fn stop(&mut self) {
        if let Some(mut daemon) = self.daemon.take() {
            let _ = daemon.kill();
            let _ = daemon.wait();
            let _ = std::fs::remove_file(socket(&self.dir));
        }
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The next message of `stream`, waited for with a limit.
pub async fn next<T>(stream: &mut (impl Stream<Item = T> + Unpin), what: &str) -> T {
    tokio::time::timeout(Duration::from_secs(30), stream.next())
        .await
        .unwrap_or_else(|_| panic!("nothing came: {what}"))
        .unwrap_or_else(|| panic!("the stream ended: {what}"))
}
