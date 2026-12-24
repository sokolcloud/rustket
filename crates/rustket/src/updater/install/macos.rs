//! macOS: a helper script swaps the bundle of the downloaded image in after
//! the app quits and reopens it. Where the user owns the bundle and can
//! write its folder, the app copies the new one next to it and checks it.
//! Everywhere else root does both ([`ROOT_SCRIPT`]): nothing the user can write is moved into
//! place. The scripts are arguments of `/bin/sh -c`, never files. Script
//! texts and checks are platform-independent; the commands need macOS.

use std::ffi::OsString;
use std::path::Path;

use crate::updater::UpdateError;
use crate::updater::detect::plist_string;

/// The bundle in the disk image.
pub const IMAGE_BUNDLE: &str = "Rustket.app";
/// The prepared bundle next to the app (same volume, so the swap is a rename).
pub const SIBLING_BUNDLE: &str = ".Rustket-update.app";
/// `TEAM_ID` of `packaging/macos/build.sh`, which signs the releases.
pub const TEAM_ID: &str = "D6JXBXV9Q5";

/// The code requirement a release signed by the publisher satisfies: this
/// app, signed with the team's Developer ID certificate.
pub fn publisher_requirement() -> String {
    format!(
        "=identifier \"{}\" and anchor apple generic \
         and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
         and certificate leaf[field.1.2.840.113635.100.6.1.13] exists \
         and certificate leaf[subject.OU] = \"{TEAM_ID}\"",
        crate::BUNDLE_ID
    )
}

/// Runs detached as the user (`sh -c`), arguments `<pid> <app> <result
/// file> <new bundle>`, or with [`ROOT_SCRIPT`] and its arguments in place
/// of the bundle. Waits up to 60 s for `pid` to exit, swaps the bundle in
/// (or lets root do it, through osascript), writes `ok` or `failed:<step>`
/// to the result file and reopens the app as the user. All values are
/// positional arguments; nothing from them is evaluated. The root step gets
/// an empty environment.
pub const HELPER_SCRIPT: &str = r#"pid=$1 app=$2 result=$3
shift 3
i=0
while kill -0 "$pid" 2>/dev/null; do
  i=$((i + 1))
  if [ "$i" -gt 600 ]; then echo failed:wait >"$result"; exit 1; fi
  sleep 0.1
done
old=$app.rustket-old
run_swap() {
  if [ "$#" -gt 1 ]; then
    /usr/bin/env -i ${HOME:+"HOME=$HOME"} \
      ${__CF_USER_TEXT_ENCODING:+"__CF_USER_TEXT_ENCODING=$__CF_USER_TEXT_ENCODING"} \
      /usr/bin/osascript -e 'on run argv' \
      -e 'do shell script "/usr/bin/env -i /bin/sh -c " & quoted form of item 1 of argv & " _ " & quoted form of item 2 of argv & " " & quoted form of item 3 of argv & " " & quoted form of item 4 of argv & " " & quoted form of item 5 of argv & " " & quoted form of item 6 of argv with administrator privileges' \
      -e 'end run' "$@"
  else
    /bin/rm -rf "$old" && /bin/mv "$app" "$old" || return 1
    /bin/mv "$1" "$app" || { /bin/mv "$old" "$app"; return 1; }
    # The new bundle is in place, whatever becomes of the old one.
    /bin/rm -rf "$old" || :
  fi
}
if run_swap "$@"; then
  echo ok >"$result"
  exec /usr/bin/open -n "$app"
fi
echo failed:swap >"$result"
[ -e "$app" ] || /bin/mv "$old" "$app" 2>/dev/null
exec /usr/bin/open "$app"
"#;

/// Runs as root (`sh -c`), arguments `<app> <image> <sha256 hex> <size>
/// <requirement>`. The user can change the image, also while the password
/// dialog is open, so root copies at most `size` bytes into a directory only
/// root can enter, checks the copy's digest, takes the bundle out of it,
/// checks its signature and moves that bundle in. An installed copy that
/// satisfies `requirement` is replaced only by one that does too. Root then
/// owns the bundle: no other user can change it. All values are positional
/// arguments; nothing from them is evaluated.
pub const ROOT_SCRIPT: &str = r#"PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH
umask 077
app=$1 image=$2 sha=$3 size=$4 publisher=$5
dir=$(mktemp -d /private/var/root/rustket-update.XXXXXXXXXX) || exit 98
own=$dir/image.dmg mnt=$dir/mnt new=$dir/Rustket.app old=$app.rustket-old
swapping=
# Between the two renames the old app is put back, however the script ends.
finish() {
  trap '' HUP INT TERM
  if [ -n "$swapping" ] && [ -e "$old" ]; then rm -rf "$app"; mv "$old" "$app"; fi
  hdiutil detach -force "$mnt" >/dev/null 2>&1
  rm -rf "$dir"
}
trap finish EXIT
trap 'exit 98' HUP INT TERM
head -c "$size" "$image" >"$own" || exit 98
sum=$(shasum -a 256 <"$own") || exit 98
[ "${sum%% *}" = "$sha" ] || exit 97
mkdir "$mnt" || exit 98
hdiutil attach -nobrowse -readonly -noautoopen -noverify -mountpoint "$mnt" "$own" >/dev/null || exit 98
ditto "$mnt/Rustket.app" "$new" || exit 98
codesign --verify --deep --strict "$new" || exit 97
if codesign --verify -R "$publisher" "$app"; then
  codesign --verify -R "$publisher" "$new" || exit 97
fi
xattr -dr com.apple.quarantine "$new" 2>/dev/null
chown -R root:wheel "$new" && chmod -R go-w,go+rX "$new" || exit 98
rm -rf "$old" || exit 96
swapping=1
mv "$app" "$old" && mv "$new" "$app" || exit 96
swapping=
rm -rf "$old" || :
"#;

/// What the helper swaps in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Swap<'a> {
    /// The checked bundle next to the app.
    Bundle(&'a Path),
    /// Root takes it from its own copy of the image.
    Root {
        image: &'a Path,
        sha: &'a [u8; 32],
        size: u64,
    },
}

/// Arguments of `/bin/sh` for the helper of the app `app`, run by `pid`.
pub fn helper_argv(pid: u32, app: &Path, result: &Path, swap: Swap<'_>) -> Vec<OsString> {
    let mut argv: Vec<OsString> = vec![
        "-c".into(),
        HELPER_SCRIPT.into(),
        "rustket-update".into(),
        pid.to_string().into(),
        app.into(),
        result.into(),
    ];
    match swap {
        Swap::Bundle(new) => argv.push(new.into()),
        Swap::Root { image, sha, size } => argv.extend([
            ROOT_SCRIPT.into(),
            app.into(),
            image.into(),
            hex::encode(sha).into(),
            size.to_string().into(),
            publisher_requirement().into(),
        ]),
    }
    argv
}

/// The copied bundle must be this app at the release's version.
pub fn check_plist(xml: &str, version: &semver::Version) -> Result<(), UpdateError> {
    let id = plist_string(xml, "CFBundleIdentifier");
    if id != Some(crate::BUNDLE_ID) {
        return Err(UpdateError::BadRelease(format!("bundle id {id:?}")));
    }
    let short = plist_string(xml, "CFBundleShortVersionString");
    if short != Some(version.to_string().as_str()) {
        return Err(UpdateError::BadRelease(format!("bundle version {short:?}")));
    }
    Ok(())
}

/// Whether root has to swap the bundle: `writable`, the app's folder is
/// writable for the user `me`; `owners`, of the installed bundle and of one
/// left over from an earlier swap. The user can rename another owner's bundle
/// but not delete it, and a copy that root owns stays root's.
pub fn needs_root(writable: bool, owners: &[u32], me: u32) -> bool {
    !writable || owners.iter().any(|&owner| owner != me)
}

#[cfg(target_os = "macos")]
pub fn install_dmg(
    bundle: &Path,
    file: &Path,
    sha: [u8; 32],
    release: &crate::updater::Release,
) -> Result<super::Outcome, UpdateError> {
    use std::process::{Command, Stdio};

    use super::{probe_writable, run_quiet, run_tool};

    if crate::url_handler::translocated(bundle) {
        return Err(UpdateError::Translocated);
    }
    let (Some(parent), Some(work)) = (bundle.parent(), file.parent()) else {
        return Err(UpdateError::Unsupported);
    };
    let writable = probe_writable(parent).is_ok();
    if !writable && bundle.starts_with("/Volumes") {
        // Running from the mounted dmg.
        return Err(UpdateError::Translocated);
    }
    let mut old = bundle.as_os_str().to_owned();
    old.push(".rustket-old");
    let owners: Vec<u32> = [bundle, Path::new(&old)]
        .iter()
        .filter_map(|p| std::fs::symlink_metadata(p).ok())
        .map(|m| std::os::unix::fs::MetadataExt::uid(&m))
        .collect();
    let me = crate::single_instance::unix::current_uid()
        .map_err(|e| UpdateError::io("read the user id", &e))?;
    let admin = needs_root(writable, &owners, me);
    // The cached image may have changed since the download was verified.
    let read = |e: std::io::Error| UpdateError::io("read the package", &e);
    let mut image = std::fs::File::open(file).map_err(read)?;
    let size = image.metadata().map_err(read)?.len();
    super::verify_digest(&mut image, &sha)?;
    drop(image);
    let mnt = work.join("mnt");
    std::fs::create_dir_all(&mnt).map_err(|e| UpdateError::io("create the mount point", &e))?;
    let hdiutil = Path::new("/usr/bin/hdiutil");
    let attach: Vec<OsString> = vec![
        "attach".into(),
        "-nobrowse".into(),
        "-readonly".into(),
        "-noautoopen".into(),
        "-noverify".into(),
        "-mountpoint".into(),
        mnt.clone().into(),
        file.into(),
    ];
    run_tool(hdiutil, &attach, &run_quiet)?;
    let mounted = mnt.join(IMAGE_BUNDLE);
    let sibling = parent.join(SIBLING_BUNDLE);
    let checked = if admin {
        // Root checks its own copy again; a release that cannot be installed
        // is reported here, before the app quits.
        verify_bundle(&mounted, bundle, &release.version)
    } else {
        remove_bundle(&sibling);
        run_tool(
            Path::new("/usr/bin/ditto"),
            &[mounted.into(), sibling.clone().into()],
            &run_quiet,
        )
        .and_then(|()| verify_bundle(&sibling, bundle, &release.version))
    };
    let detach = |extra: &[&str]| {
        let mut a = vec![OsString::from("detach")];
        a.extend(extra.iter().map(OsString::from));
        a.push(mnt.clone().into());
        run_tool(hdiutil, &a, &run_quiet)
    };
    if let Err(e) = detach(&[]).or_else(|_| detach(&["-force"])) {
        tracing::warn!("updater: cannot detach {}: {e}", mnt.display());
    }
    if let Err(e) = checked {
        if !admin {
            remove_bundle(&sibling);
        }
        return Err(e);
    }
    let swap = if admin {
        Swap::Root {
            image: file,
            sha: &sha,
            size,
        }
    } else {
        let quarantine: Vec<OsString> = vec![
            "-dr".into(),
            "com.apple.quarantine".into(),
            sibling.clone().into(),
        ];
        if let Err(e) = run_tool(Path::new("/usr/bin/xattr"), &quarantine, &run_quiet) {
            tracing::debug!("updater: xattr: {e}");
        }
        Swap::Bundle(&sibling)
    };
    let result = work.join(crate::updater::relaunch::RESULT_FILE);
    let _ = std::fs::remove_file(&result);
    let mut cmd = Command::new("/bin/sh");
    cmd.args(helper_argv(std::process::id(), bundle, &result, swap))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::updater::relaunch::detach(&mut cmd);
    cmd.spawn()
        .map_err(|e| UpdateError::io("start the update helper", &e))?;
    Ok(super::Outcome::Quit)
}

/// The signature of `new` is valid, by the publisher when the installed
/// copy `app` is, and it is this app at `version`.
#[cfg(target_os = "macos")]
fn verify_bundle(new: &Path, app: &Path, version: &semver::Version) -> Result<(), UpdateError> {
    let codesign = |args: &[OsString]| {
        super::run_tool(Path::new("/usr/bin/codesign"), args, &super::run_quiet)
    };
    let by_publisher = |bundle: &Path| {
        codesign(&[
            "--verify".into(),
            "-R".into(),
            publisher_requirement().into(),
            bundle.into(),
        ])
    };
    codesign(&[
        "--verify".into(),
        "--deep".into(),
        "--strict".into(),
        new.into(),
    ])?;
    if by_publisher(app).is_ok() {
        by_publisher(new)?;
    }
    let plist = std::fs::read_to_string(new.join("Contents/Info.plist"))
        .map_err(|e| UpdateError::io("read Info.plist", &e))?;
    check_plist(&plist, version)
}

#[cfg(target_os = "macos")]
fn remove_bundle(path: &Path) {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            tracing::debug!("updater: cannot remove {}: {e}", path.display());
        }
        _ => {}
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn script_shapes() {
        for s in [HELPER_SCRIPT, ROOT_SCRIPT] {
            assert!(!s.contains('`') && !s.contains("eval"));
        }
        // The helper runs with the user's `PATH`: tools by absolute path only.
        for line in HELPER_SCRIPT.lines() {
            for tool in ["mv", "rm", "sh", "open", "osascript"] {
                for prefix in [" ", "'", "{ ", "|| "] {
                    assert!(!line.contains(&format!("{prefix}{tool} ")), "{line}");
                }
            }
        }
        assert!(ROOT_SCRIPT.starts_with("PATH=/usr/bin:/bin:/usr/sbin:/sbin\nexport PATH\n"));
        // The user's image is read once; everything else uses root's copy.
        assert_eq!(ROOT_SCRIPT.matches("$image").count(), 1);
    }

    #[test]
    fn who_swaps() {
        // The user's own copy in a folder the user can write.
        assert!(!needs_root(true, &[501], 501));
        assert!(!needs_root(true, &[501, 501], 501));
        // Root's or another person's copy, or such a leftover.
        assert!(needs_root(true, &[0], 501));
        assert!(needs_root(true, &[502], 501));
        assert!(needs_root(true, &[501, 0], 501));
        assert!(needs_root(false, &[501], 501));
    }

    #[test]
    fn publisher() {
        let r = publisher_requirement();
        assert!(r.starts_with("=identifier \"io.github.sokolcloud.rustket\" and anchor apple"));
        assert!(r.ends_with("certificate leaf[subject.OU] = \"D6JXBXV9Q5\""));
        assert!(!r.contains("  "), "{r}");
    }

    #[cfg(unix)]
    mod run {
        use std::os::unix::fs::PermissionsExt;
        use std::path::PathBuf;
        use std::process::{Command, Stdio};

        use sha2::{Digest, Sha256};

        use super::super::*;

        /// Stand-ins for the macOS tools. An image is a tar archive; a bundle
        /// is signed by whom its `Contents/signer` names, `broken` for an
        /// invalid signature.
        const TOOLS: [(&str, &str); 6] = [
            (
                "hdiutil",
                "[ \"$1\" = attach ] || exit 0\nfor a; do image=$mnt; mnt=$last; last=$a; done\n\
                 image=$last\ncase \"$image\" in \"$ROOT_DIR\"/*) ;; *) exit 9 ;; esac\n\
                 exec tar -xf \"$image\" -C \"$mnt\"\n",
            ),
            ("ditto", "exec cp -R \"$1\" \"$2\"\n"),
            (
                "codesign",
                "want=\nfor a; do if [ \"$prev\" = -R ]; then want=$a; [ -n \"$a\" ] || exit 1; fi; prev=$a; done\n\
                 read -r signer <\"$prev/Contents/signer\" || exit 1\n\
                 [ \"$signer\" != broken ] || exit 1\n[ -z \"$want\" ] || [ \"$signer\" = publisher ]\n",
            ),
            ("xattr", "exit 0\n"),
            ("chown", "[ ! -e \"$ROOT_DIR/no-chown\" ]\n"),
            // Another process changes the user's image after root has read it.
            (
                "shasum",
                "[ -z \"${USERS_VARIABLE-}\" ] || exit 9\n\
                 if [ -e \"$ROOT_DIR/late\" ]; then cp \"$ROOT_DIR/late\" \"$USER_IMAGE\"; fi\n\
                 if command -v sha256sum >/dev/null; then exec sha256sum; fi\n\
                 exec /usr/bin/shasum -a 256\n",
            ),
        ];

        struct Mac {
            tmp: tempfile::TempDir,
            app: PathBuf,
            image: PathBuf,
            root: PathBuf,
        }

        impl Mac {
            fn new() -> Self {
                let tmp = tempfile::tempdir().unwrap();
                let base = tmp.path();
                let tools = base.join("tools");
                let root = base.join("root home");
                std::fs::create_dir_all(&tools).unwrap();
                std::fs::create_dir_all(&root).unwrap();
                for (name, body) in TOOLS {
                    let path = tools.join(name);
                    std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
                    executable(&path);
                }
                let me = Self {
                    app: base.join("Applications with space/Rustket.app"),
                    image: base.join("updates/Rustket.dmg"),
                    root,
                    tmp,
                };
                std::fs::create_dir_all(me.image.parent().unwrap()).unwrap();
                bundle(&me.app, "old", "publisher");
                me
            }

            /// Writes an image with the bundle `text` signed by `signer` to
            /// `to`; its digest.
            fn write_image(&self, to: &Path, text: &str, signer: &str) -> [u8; 32] {
                let src = tempfile::tempdir_in(self.tmp.path()).unwrap();
                bundle(&src.path().join(IMAGE_BUNDLE), text, signer);
                let ok = Command::new("tar")
                    .arg("-cf")
                    .arg(to)
                    .arg("-C")
                    .arg(src.path())
                    .arg(IMAGE_BUNDLE)
                    .status()
                    .unwrap()
                    .success();
                assert!(ok);
                Sha256::digest(std::fs::read(to).unwrap()).into()
            }

            /// The root step with the stand-ins, which find the test's paths
            /// in variables set by the script itself.
            fn root_script(&self) -> String {
                let path = format!(
                    "ROOT_DIR='{}' USER_IMAGE='{}'\nexport ROOT_DIR USER_IMAGE\nPATH='{}':",
                    self.root.display(),
                    self.image.display(),
                    self.tmp.path().join("tools").display()
                );
                ROOT_SCRIPT
                    .replacen("PATH=", &path, 1)
                    .replace("/private/var/root/", "\"$ROOT_DIR\"/")
            }

            /// The root step for the image with the digest `sha`; its exit
            /// status.
            fn install(&self, sha: &[u8; 32]) -> Option<i32> {
                let argv = helper_argv(
                    1,
                    &self.app,
                    Path::new("/r"),
                    Swap::Root {
                        image: &self.image,
                        sha,
                        size: std::fs::metadata(&self.image).unwrap().len(),
                    },
                );
                let code = Command::new("/bin/sh")
                    .arg("-c")
                    .arg(self.root_script())
                    .arg("_")
                    .args(&argv[7..])
                    .stderr(Stdio::null())
                    .status()
                    .unwrap()
                    .code();
                let left = |dir: &Path, prefix: &str| {
                    std::fs::read_dir(dir)
                        .unwrap()
                        .flatten()
                        .any(|e| e.file_name().to_string_lossy().starts_with(prefix))
                };
                assert!(!left(&self.root, "rustket-update"), "root cleans up");
                assert!(!left(self.app.parent().unwrap(), "Rustket.app.rustket-old"));
                code
            }

            fn installed(&self) -> String {
                std::fs::read_to_string(self.app.join("Contents/v")).unwrap()
            }
        }

        fn executable(path: &Path) {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn bundle(dir: &Path, text: &str, signer: &str) {
            std::fs::create_dir_all(dir.join("Contents")).unwrap();
            std::fs::write(dir.join("Contents/v"), text).unwrap();
            std::fs::write(dir.join("Contents/signer"), format!("{signer}\n")).unwrap();
            let all = std::fs::Permissions::from_mode(0o777);
            std::fs::set_permissions(dir.join("Contents"), all).unwrap();
        }

        #[test]
        fn the_root_step_uses_its_own_copy() {
            let mac = Mac::new();
            let sha = mac.write_image(&mac.image, "new", "publisher");
            mac.write_image(&mac.root.join("late"), "other", "publisher");
            assert_eq!(mac.install(&sha), Some(0));
            assert_eq!(mac.installed(), "new");
            let mode = std::fs::metadata(mac.app.join("Contents")).unwrap();
            assert_eq!(mode.permissions().mode() & 0o777, 0o755);

            // The image the user has now is another one: nothing changes.
            assert_eq!(mac.install(&sha), Some(97));
            assert_eq!(mac.installed(), "new");
        }

        #[test]
        fn the_root_step_checks_the_signature() {
            let mac = Mac::new();
            for signer in ["broken", "somebody"] {
                let sha = mac.write_image(&mac.image, "new", signer);
                assert_eq!(mac.install(&sha), Some(97), "{signer}");
                assert_eq!(mac.installed(), "old", "{signer}");
            }
            // A build without the publisher's signature updates to another.
            bundle(&mac.app, "old", "somebody");
            let sha = mac.write_image(&mac.image, "new", "somebody");
            assert_eq!(mac.install(&sha), Some(0));
            assert_eq!(mac.installed(), "new");
        }

        #[test]
        fn a_failed_root_step_leaves_the_old_app() {
            let mac = Mac::new();
            let sha = mac.write_image(&mac.image, "new", "publisher");
            std::fs::write(mac.root.join("no-chown"), "").unwrap();
            assert_eq!(mac.install(&sha), Some(98));
            assert_eq!(mac.installed(), "old");

            // Ended, or failing, after the old app was moved away.
            std::fs::remove_file(mac.root.join("no-chown")).unwrap();
            let mv = mac.tmp.path().join("tools/mv");
            for (what, code) in [("kill -TERM $PPID", 98), (":", 96)] {
                let body = format!(
                    "#!/bin/sh\ncase \"$1\" in */rustket-update.*) exit 1 ;; esac\n\
                     /bin/mv \"$@\" || exit 1\n\
                     case \"$2\" in *.rustket-old) {what} ;; esac\nexit 0\n"
                );
                std::fs::write(&mv, body).unwrap();
                executable(&mv);
                assert_eq!(mac.install(&sha), Some(code), "{what}");
                assert_eq!(mac.installed(), "old", "{what}");
            }
        }

        /// What the helper's `osascript` does: takes the one `do shell
        /// script` line, puts the quoted arguments in it and runs it, only
        /// when it asks for the rights. It takes no variable of the user, and
        /// the command it starts must not either.
        const OSASCRIPT: &str = r#"#!/bin/sh
[ -z "${USERS_VARIABLE-}" ] || exit 9
[ "$1 $3 $5" = "-e -e -e" ] && [ "$2" = "on run argv" ] && [ "$6" = "end run" ] || exit 9
line=$4
shift 6
case $line in "do shell script "*" with administrator privileges") ;; *) exit 9 ;; esac
line=${line#do shell script }
line="${line% with administrator privileges} & "
quote="s/'/'\\\\''/g"
cmd=
while [ -n "$line" ]; do
  case $line in
    \"*) part=${line#?}; part=${part%%\"*}; cmd=$cmd$part; line=${line#\"$part\"} ;;
    "quoted form of item "*" of argv"*)
      n=${line#quoted form of item }; n=${n%% *}
      [ "$n" -le "$#" ] || exit 9
      eval "value=\${$n}"
      value=$(printf '%s' "$value" | sed "$quote")
      cmd="$cmd'$value'"
      line=${line#quoted form of item $n of argv} ;;
    *) exit 9 ;;
  esac
  case $line in " & "*) line=${line# & } ;; *) exit 9 ;; esac
done
USERS_VARIABLE=1
export USERS_VARIABLE
exec /bin/sh -c "$cmd"
"#;

        /// Runs the helper for a process that is gone, with `open` replaced
        /// by `true` and `osascript` by [`OSASCRIPT`]; the result file's
        /// text.
        fn run_helper(mac: &Mac, swap: Swap<'_>) -> String {
            let mut gone = Command::new("true").spawn().unwrap();
            let pid = gone.id();
            gone.wait().unwrap();
            let result = mac.tmp.path().join("result");
            let osascript = mac.tmp.path().join("osascript");
            std::fs::write(&osascript, OSASCRIPT).unwrap();
            executable(&osascript);
            let argv: Vec<OsString> = helper_argv(pid, &mac.app, &result, swap)
                .into_iter()
                .map(|a| match a.to_str() {
                    Some(HELPER_SCRIPT) => HELPER_SCRIPT
                        .replace("/usr/bin/open", "true")
                        .replace("/usr/bin/osascript", &format!("'{}'", osascript.display()))
                        .into(),
                    Some(ROOT_SCRIPT) => mac.root_script().into(),
                    _ => a,
                })
                .collect();
            let status = Command::new("/bin/sh")
                .args(argv)
                .env("USERS_VARIABLE", "1")
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
            std::fs::read_to_string(result).unwrap()
        }

        #[test]
        fn helper_swaps_the_bundle() {
            let mac = Mac::new();
            let new = mac.app.with_file_name(SIBLING_BUNDLE);
            bundle(&new, "new", "publisher");
            assert_eq!(run_helper(&mac, Swap::Bundle(&new)), "ok\n");
            assert_eq!(mac.installed(), "new");
            assert!(!new.exists());
            assert!(!mac.app.with_file_name("Rustket.app.rustket-old").exists());

            // The new bundle is missing: the old app is put back.
            assert_eq!(run_helper(&mac, Swap::Bundle(&new)), "failed:swap\n");
            assert_eq!(mac.installed(), "new");
            assert!(!mac.app.with_file_name("Rustket.app.rustket-old").exists());
        }

        /// The new version counts as installed also when the old bundle
        /// cannot be deleted.
        #[test]
        fn a_leftover_is_no_failure() {
            let mac = Mac::new();
            let locked = mac.app.join("Contents");
            let mode = |dir: &Path, mode| {
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
            };
            mode(&locked, 0o555);
            if std::fs::write(locked.join("probe"), "").is_ok() {
                return; // Root ignores the mode.
            }
            let new = mac.app.with_file_name(SIBLING_BUNDLE);
            bundle(&new, "new", "publisher");
            let said = run_helper(&mac, Swap::Bundle(&new));
            let old = mac.app.with_file_name("Rustket.app.rustket-old/Contents");
            assert!(old.exists());
            mode(&old, 0o755);
            assert_eq!(said, "ok\n");
            assert_eq!(mac.installed(), "new");
        }

        /// The root step gets every argument, the rights and nothing of the
        /// user's environment (the stand-in `shasum` refuses to run with it).
        #[test]
        fn helper_lets_root_install() {
            let mac = Mac::new();
            mac.write_image(&mac.image, "new", "publisher");
            let size = std::fs::metadata(&mac.image).unwrap().len();
            let swap = |sha| Swap::Root {
                image: &mac.image,
                sha,
                size,
            };
            assert_eq!(run_helper(&mac, swap(&[0; 32])), "failed:swap\n");
            assert_eq!(mac.installed(), "old");
            // The last argument arrives too: another signer is refused.
            let other = mac.write_image(&mac.image, "new", "somebody");
            assert_eq!(run_helper(&mac, swap(&other)), "failed:swap\n");
            let sha = mac.write_image(&mac.image, "new", "publisher");
            assert_eq!(run_helper(&mac, swap(&sha)), "ok\n");
            assert_eq!(mac.installed(), "new");
        }
    }

    #[test]
    fn plist_checks() {
        let plist = |id: &str, v: &str| {
            format!(
                "<plist><dict><key>CFBundleIdentifier</key><string>{id}</string>\
                 <key>CFBundleShortVersionString</key><string>{v}</string></dict></plist>"
            )
        };
        let v = semver::Version::parse("0.3.0-rc1").unwrap();
        assert_eq!(
            check_plist(&plist(crate::BUNDLE_ID, "0.3.0-rc1"), &v),
            Ok(())
        );
        assert!(check_plist(&plist(crate::BUNDLE_ID, "0.3.0"), &v).is_err());
        assert!(check_plist(&plist("org.fork.rustket", "0.3.0-rc1"), &v).is_err());
        assert!(check_plist("", &v).is_err());
    }
}
