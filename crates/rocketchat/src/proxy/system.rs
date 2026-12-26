//! Fetches the system's proxy settings. Android and iOS have nothing here: there the
//! environment alone counts.

use super::rules::Found;

/// Reads the settings; it may take long. `None` when they could not be read.
pub(super) type Reader = Box<dyn FnMut() -> Option<Found> + Send>;

#[cfg(any(target_os = "android", target_os = "ios"))]
pub(super) fn reader() -> Option<Reader> {
    None
}

#[cfg(windows)]
pub(super) fn reader() -> Option<Reader> {
    use super::formats::windows;
    use windows_registry::{CURRENT_USER, LOCAL_MACHINE};

    const SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    const POLICY: &str = r"Software\Policies\Microsoft\Windows\CurrentVersion\Internet Settings";

    Some(Box::new(|| {
        // An administrator can make the machine's settings those of all its users.
        let of_machine = LOCAL_MACHINE
            .open(POLICY)
            .and_then(|key| key.get_u32("ProxySettingsPerUser"))
            .is_ok_and(|per_user| per_user == 0);
        let root = if of_machine {
            LOCAL_MACHINE
        } else {
            CURRENT_USER
        };
        let key = root.open(SETTINGS).ok()?;
        let text = |name| key.get_string(name).unwrap_or_default();
        Some(windows(
            key.get_u32("ProxyEnable").is_ok_and(|n| n != 0),
            &text("ProxyServer"),
            &text("ProxyOverride"),
            &text("AutoConfigURL"),
        ))
    }))
}

#[cfg(target_os = "macos")]
pub(super) fn reader() -> Option<Reader> {
    use super::formats::macos;
    use system_configuration::core_foundation::base::TCFType;
    use system_configuration::core_foundation::propertylist::{
        create_data, kCFPropertyListXMLFormat_v1_0,
    };
    use system_configuration::dynamic_store::SCDynamicStoreBuilder;

    let mut silent = false;
    Some(Box::new(move || {
        let store = SCDynamicStoreBuilder::new("rustket").build()?;
        let Some(proxies) = store.get_proxies() else {
            return macos(None, &mut silent);
        };
        let data = create_data(proxies.as_CFTypeRef(), kCFPropertyListXMLFormat_v1_0).ok()?;
        if data.bytes().len() > super::MAX_SETTINGS {
            return None;
        }
        macos(std::str::from_utf8(data.bytes()).ok(), &mut silent)
    }))
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
pub(super) use desktop::reader;

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "android"))))]
mod desktop {
    use std::ffi::{OsStr, OsString};
    use std::fs::File;
    use std::io::{self, Read};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitStatus, Stdio};
    use std::time::{Duration, Instant, SystemTime};

    use super::super::MAX_SETTINGS;
    use super::super::formats::{gnome, kde};
    use super::{Found, Reader};

    /// How long `gsettings` may take, and the wait before the next try after a failure.
    const TOOL_WITHIN: Duration = Duration::from_secs(10);
    const TOOL_AGAIN: Duration = Duration::from_secs(60);

    /// Desktops that keep the proxy where GNOME does.
    const LIKE_GNOME: &str = "gnome unity x-cinnamon cinnamon mate pantheon budgie deepin dde ukui";

    pub(in super::super) fn reader() -> Option<Reader> {
        let folder = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let shared = std::env::var_os("XDG_CONFIG_DIRS")
            .filter(|dirs| !dirs.is_empty())
            .unwrap_or_else(|| "/etc/xdg".into());
        reader_of(&desktop, &shared, &folder, "gsettings".into(), TOOL_WITHIN)
    }

    /// `shared`: the folders of `XDG_CONFIG_DIRS`, the most important one first.
    fn reader_of(
        desktop: &str,
        shared: &OsStr,
        folder: &Path,
        tool: OsString,
        within: Duration,
    ) -> Option<Reader> {
        let is = |name: &str| desktop.split(':').any(|d| d.eq_ignore_ascii_case(name));
        if is("kde") {
            let shared: Vec<_> = std::env::split_paths(shared)
                .filter(|folder| folder.is_absolute())
                .collect();
            let own = folder.to_owned();
            return Some(Box::new(move || {
                let mut text = String::new();
                // Of two values of a key the later one counts.
                for folder in shared.iter().rev() {
                    // One that cannot be read leaves the others.
                    let file = File::open(folder.join("kioslaverc")).ok();
                    text.push_str(&file.and_then(bounded).unwrap_or_default());
                    // What comes next is in no section yet.
                    text.push_str("\n[]\n");
                }
                match File::open(own.join("kioslaverc")) {
                    Ok(file) => text.push_str(&bounded(file)?),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(_) => return None,
                }
                Some(kde(&text, |name| std::env::var(name).ok()))
            }));
        }
        if !LIKE_GNOME.split(' ').any(is) {
            return None;
        }
        let database = folder.join("dconf/user");
        let mut last: Option<(Stamp, Found)> = None;
        let mut failed: Option<Instant> = None;
        Some(Box::new(move || {
            // Before the settings are read: a change meanwhile is seen the next time.
            let stamp = Stamp::of(&database);
            if let Some((then, found)) = &last
                && *then == stamp
            {
                return Some(found.clone());
            }
            if failed.is_some_and(|at| at.elapsed() < TOOL_AGAIN) {
                return None;
            }
            let found = output(&tool, within).and_then(|text| gnome(&text));
            failed = found.is_none().then(Instant::now);
            last = Some((stamp, found.clone()?));
            found
        }))
    }

    /// Tells one state of a file from the next.
    #[derive(PartialEq, Eq)]
    struct Stamp(Option<(u64, Option<SystemTime>)>);

    impl Stamp {
        fn of(file: &Path) -> Self {
            Self(
                std::fs::metadata(file)
                    .ok()
                    .map(|m| (m.len(), m.modified().ok())),
            )
        }
    }

    /// The file as text, or `None` when it is longer than allowed.
    fn bounded(file: File) -> Option<String> {
        let mut bytes = Vec::new();
        file.take(MAX_SETTINGS as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        text(&bytes)
    }

    fn text(bytes: &[u8]) -> Option<String> {
        (bytes.len() <= MAX_SETTINGS).then(|| String::from_utf8_lossy(bytes).into_owned())
    }

    /// What `gsettings` says about the proxy; it is killed when that takes too long, or is too
    /// long. Its output is a socket, as a read of a pipe has no limit: a child that it leaves
    /// behind may keep the output open.
    fn output(tool: &OsStr, within: Duration) -> Option<String> {
        const PAUSE: Duration = Duration::from_millis(5);
        let until = Instant::now() + within;
        let (mut ours, theirs) = UnixStream::pair().ok()?;
        ours.set_read_timeout(Some(PAUSE)).ok()?;
        let mut child = Command::new(tool)
            .args(["list-recursively", "org.gnome.system.proxy"])
            .stdin(Stdio::null())
            .stdout(OwnedFd::from(theirs))
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let (mut bytes, mut part) = (Vec::new(), [0; 4096]);
        let mut ended: Option<ExitStatus> = None;
        while Instant::now() < until && bytes.len() <= MAX_SETTINGS {
            match ours.read(&mut part) {
                Ok(0) => std::thread::sleep(PAUSE),
                Ok(n) => {
                    bytes.extend_from_slice(&part[..n]);
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
            // Nothing more came after its end.
            if let Some(status) = ended {
                return if status.success() { text(&bytes) } else { None };
            }
            match child.try_wait() {
                Ok(status) => ended = status,
                Err(_) => break,
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        None
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used)]
    mod tests {
        use std::os::unix::fs::PermissionsExt;

        use super::*;

        /// A folder of its own, gone at the end.
        struct Folder(PathBuf);

        impl Folder {
            fn new() -> Self {
                let path =
                    std::env::temp_dir().join(format!("rustket-proxy-{}", uuid::Uuid::new_v4()));
                std::fs::create_dir_all(path.join("dconf")).unwrap();
                Self(path)
            }

            /// A program in the place of `gsettings`, which counts how often it ran.
            fn tool(&self, script: &str) -> OsString {
                let path = self.0.join("tool");
                let ran = self.0.join("ran");
                let text = format!("#!/bin/sh\necho x >>'{}'\n{script}\n", ran.display());
                // Written by another process: a file open for writing here cannot be started, and
                // tests beside this one start processes that inherit it for a moment.
                let status = Command::new("sh")
                    .args(["-c", "printf %s \"$1\" >\"$2\"", "sh", &text])
                    .arg(&path)
                    .status()
                    .unwrap();
                assert!(status.success());
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
                path.into()
            }

            fn reader(&self, desktop: &str, tool: OsString) -> Option<Reader> {
                let shared = format!("{0}/first:relative:{0}/second", self.0.display());
                let within = Duration::from_secs(1);
                reader_of(desktop, shared.as_ref(), &self.0, tool, within)
            }

            fn runs(&self) -> usize {
                std::fs::read_to_string(self.0.join("ran")).map_or(0, |t| t.lines().count())
            }
        }

        impl Drop for Folder {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        const MANUAL: &str = "cat <<'E'\norg.gnome.system.proxy mode 'manual'\n\
             org.gnome.system.proxy.http host 'proxy.test'\n\
             org.gnome.system.proxy.http port 3128\nE";

        #[test]
        fn gsettings_runs_again_only_after_a_change() {
            let folder = Folder::new();
            let mut read = folder.reader("ubuntu:GNOME", folder.tool(MANUAL)).unwrap();
            let found = read().unwrap();
            assert_ne!(found, Found::default());
            assert_eq!(read(), Some(found.clone()));
            assert_eq!(folder.runs(), 1);
            std::fs::write(folder.0.join("dconf/user"), "new").unwrap();
            assert_eq!(read(), Some(found));
            assert_eq!(folder.runs(), 2);
        }

        /// As at the start of a session.
        #[test]
        fn a_slow_gsettings_is_waited_for() {
            let folder = Folder::new();
            let tool = folder.tool(&format!("sleep 1.5\n{MANUAL}"));
            assert!(output(&tool, TOOL_WITHIN).is_some_and(|text| text.contains("proxy.test")));
        }

        /// It started a program that keeps its output open.
        #[test]
        fn a_child_of_gsettings_holds_nobody_up() {
            for (script, found) in [
                (format!("sleep 30 &\n{MANUAL}"), true),
                ("sleep 30 &\nexec sleep 30".into(), false),
            ] {
                let folder = Folder::new();
                let mut read = folder.reader("GNOME", folder.tool(&script)).unwrap();
                let began = Instant::now();
                assert_eq!(read().is_some(), found, "{script}");
                assert!(began.elapsed() < Duration::from_secs(20), "{script}");
            }
        }

        #[test]
        fn a_gsettings_that_fails_is_not_asked_again_at_once() {
            for script in [
                "exec sleep 60",
                "exit 1",
                "exec yes",
                // Its output is closed, and it does not end.
                "exec >&-; exec sleep 60",
                "echo nonsense",
                // The settings, from one that failed.
                &format!("{MANUAL}\nexit 1"),
                // They never end, and stay below the most that is read.
                "while :; do echo x; sleep 0.1; done",
            ] {
                let folder = Folder::new();
                let mut read = folder.reader("GNOME", folder.tool(script)).unwrap();
                let began = Instant::now();
                assert_eq!(read(), None, "{script}");
                assert!(began.elapsed() < Duration::from_secs(20), "{script}");
                assert_eq!(read(), None, "{script}");
                assert_eq!(folder.runs(), 1, "{script}");
            }
            let folder = Folder::new();
            let missing = folder.0.join("missing").into();
            let mut read = folder.reader("GNOME", missing).unwrap();
            assert_eq!(read(), None);
        }

        /// One that never ends is ended at its limit, one that writes too much at that of its
        /// output.
        #[test]
        fn a_gsettings_without_end_is_killed() {
            let long = Duration::from_secs(120);
            let much = format!("head -c {} /dev/zero; exec sleep 60", 128 * MAX_SETTINGS);
            for (script, within) in [
                ("exec sleep 120", Duration::from_millis(500)),
                (much.as_str(), long),
            ] {
                let folder = Folder::new();
                let pid = folder.0.join("pid");
                let script = format!("echo $$ >'{}'\n{script}", pid.display());
                let tool = folder.tool(&script);
                let began = Instant::now();
                assert_eq!(output(&tool, within), None, "{script}");
                assert!(began.elapsed() < Duration::from_secs(30), "{script}");
                let pid = std::fs::read_to_string(pid).unwrap();
                let there = Command::new("kill")
                    .args(["-0", pid.trim()])
                    .stderr(Stdio::null())
                    .status();
                assert!(!there.unwrap().success(), "{script}");
            }
        }

        #[test]
        fn kde_has_a_file() {
            let folder = Folder::new();
            let mut read = folder.reader("KDE", "no-tool".into()).unwrap();
            assert_eq!(read(), Some(Found::default()));
            let file = folder.0.join("kioslaverc");
            std::fs::write(&file, "[Proxy Settings]\nProxyType=2\n").unwrap();
            assert!(read().unwrap().automatic);

            // An administrator's files, the first folder's before the second's.
            let admin = |name: &str, text: &str| {
                std::fs::create_dir_all(folder.0.join(name)).unwrap();
                std::fs::write(folder.0.join(name).join("kioslaverc"), text).unwrap();
            };
            let http = |found: Option<Found>| found.unwrap().http.unwrap().unwrap().to_string();
            admin(
                "second",
                "[Proxy Settings]\nProxyType=1\nhttpProxy=second.test 1",
            );
            std::fs::write(&file, "httpProxy=in.no.section 1\n[Other]\nProxyType=2\n").unwrap();
            assert_eq!(http(read()), "http://second.test:1");
            admin("first", "[Proxy Settings]\nhttpProxy=first.test 1");
            assert_eq!(http(read()), "http://first.test:1");
            std::fs::write(&file, "[Proxy Settings]\nhttpProxy=own.test 1").unwrap();
            assert_eq!(http(read()), "http://own.test:1");
            std::fs::write(&file, "[Proxy Settings]\nProxyType=0").unwrap();
            assert_eq!(read().unwrap().http, None);

            // Of the shared ones those that can be read count.
            std::fs::remove_file(&file).unwrap();
            let first = folder.0.join("first");
            std::fs::write(first.join("kioslaverc"), vec![b'\n'; MAX_SETTINGS + 1]).unwrap();
            assert_eq!(http(read()), "http://second.test:1");
            std::fs::remove_file(first.join("kioslaverc")).unwrap();
            std::fs::create_dir(first.join("kioslaverc")).unwrap();
            assert_eq!(http(read()), "http://second.test:1");
            std::fs::remove_dir_all(&first).unwrap();
            std::fs::write(&first, "a file").unwrap();
            assert_eq!(http(read()), "http://second.test:1");

            // The own one must be read when it is there.
            std::fs::write(&file, vec![b'\n'; MAX_SETTINGS + 1]).unwrap();
            assert_eq!(read(), None);
            std::fs::remove_file(&file).unwrap();
            std::os::unix::fs::symlink(&file, &file).unwrap();
            assert_eq!(read(), None);
        }

        #[test]
        fn other_desktops_have_no_settings() {
            let folder = Folder::new();
            for desktop in ["", "sway", "XFCE", "GNOMEISH"] {
                assert!(folder.reader(desktop, "no-tool".into()).is_none());
            }
        }
    }
}
