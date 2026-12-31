//! Packaging metadata stays consistent with the app (`packaging/`). The full
//! `.deb`/AppDir build is the ignored `package_script` test:
//! `cargo test -p rustket --test packaging -- --ignored` (runs a `dist` build).

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Reads a repo file with `\n` line endings (Windows checkouts get CRLF).
fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel))
        .unwrap_or_else(|e| panic!("{rel}: {e}"))
        .replace("\r\n", "\n")
}

#[test]
fn desktop_file_matches_the_app() {
    let desktop = read("packaging/linux/rustket.desktop");
    let lines: Vec<&str> = desktop.lines().collect();
    let id = rustket::APP_ID;
    for want in [
        "[Desktop Entry]".to_owned(),
        format!("Exec={} %u", rustket::cli::BIN),
        format!("Icon={id}"),
        // Taskbar grouping and the icon follow the window's application id.
        format!("StartupWMClass={id}"),
        "Categories=Network;InstantMessaging;Chat;".to_owned(),
        format!("MimeType={};", rustket::url_handler::MIME),
    ] {
        assert!(lines.contains(&want.as_str()), "missing {want}");
    }
    // iced 0.14 never completes startup notification.
    assert!(!lines.contains(&"StartupNotify=true"));
    // The packaged file name is what url_handler prefers.
    assert_eq!(
        rustket::url_handler::PACKAGED_DESKTOP_FILE,
        format!("{id}.desktop")
    );
    assert_eq!(
        read("crates/rustket/src/main.rs")
            .matches("application_id: rustket::APP_ID")
            .count(),
        1,
        "main.rs sets the window's application id from APP_ID"
    );
    let metainfo = read("packaging/linux/rustket.metainfo.xml");
    assert!(metainfo.contains(&format!("<id>{id}</id>")));
    assert!(metainfo.contains(&format!(
        "<launchable type=\"desktop-id\">{id}.desktop</launchable>"
    )));
    assert!(metainfo.contains(&format!("<binary>{}</binary>", rustket::cli::BIN)));
    assert!(metainfo.contains(&format!(
        "<release version=\"{}\"",
        env!("CARGO_PKG_VERSION")
    )));
}

fn icon_sizes() -> Vec<String> {
    read("packaging/common.sh")
        .lines()
        .find_map(|l| l.strip_prefix("ICON_SIZES=\""))
        .and_then(|l| l.strip_suffix('"'))
        .expect("ICON_SIZES in common.sh")
        .split(' ')
        .map(str::to_owned)
        .collect()
}

#[test]
fn icons_for_every_packaged_size() {
    let sizes = icon_sizes();
    assert!(sizes.iter().any(|s| s == "512"));
    for size in sizes {
        let path = root().join(format!("crates/rustket/assets/icons/rustket-{size}.png"));
        let file = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        let info = png::Decoder::new(std::io::BufReader::new(file))
            .read_info()
            .unwrap_or_else(|e| panic!("{path:?}: {e}"));
        let size: u32 = size.parse().unwrap_or_default();
        assert_eq!((info.info().width, info.info().height), (size, size));
    }
}

/// `[package.metadata.deb]` (cargo-deb, not exercised) follows packaging/deb.
#[test]
fn cargo_deb_metadata_in_sync() {
    let manifest: toml::Table = toml::from_str(&read("crates/rustket/Cargo.toml")).unwrap();
    let deb = &manifest["package"]["metadata"]["deb"];
    let field = |k: &str| deb[k].as_str().unwrap().to_owned();
    let file = |k: &str| read(&format!("packaging/deb/{k}")).trim().to_owned();
    assert_eq!(field("depends"), format!("$auto, {}", file("depends")));
    assert_eq!(field("recommends"), file("recommends"));
    assert_eq!(field("suggests"), file("suggests"));
    // The skip drops our header paragraph (cargo-deb writes its own).
    let header = read("packaging/deb/copyright")
        .lines()
        .take_while(|l| !l.is_empty())
        .count();
    assert_eq!(
        deb["license-file"][1].as_str(),
        Some(header.to_string().as_str())
    );
    let assets: Vec<String> = deb["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| format!("{} -> {}", a[0].as_str().unwrap(), a[1].as_str().unwrap()))
        .collect();
    for size in icon_sizes() {
        let want = format!(
            "assets/icons/rustket-{size}.png -> usr/share/icons/hicolor/{size}x{size}/apps/rustket.png"
        );
        assert!(assets.contains(&want), "missing {want}");
    }
    for (src, dest) in [
        ("rustket.1", "usr/share/man/man1/rustket.1"),
        (
            "THIRD-PARTY-NOTICES",
            "usr/share/doc/rustket/THIRD-PARTY-NOTICES",
        ),
        ("lintian-overrides", "usr/share/lintian/overrides/rustket"),
        (
            "policy/policy.schema.json",
            "usr/share/doc/rustket/policy/policy.schema.json",
        ),
        (
            "policy/50-example.json",
            "usr/share/doc/rustket/policy/50-example.json",
        ),
    ] {
        assert!(
            assets.iter().any(|a| a.contains(src) && a.ends_with(dest)),
            "missing {src}"
        );
    }
}

fn bytes(rel: &str) -> Vec<u8> {
    std::fs::read(root().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// rustket.ico (exe resource, installer) and rustket.icns (app bundle), both
/// written by examples/gen_icons.rs.
#[test]
fn windows_and_macos_icons() {
    let ico = bytes("crates/rustket/assets/icons/rustket.ico");
    assert_eq!(ico[..4], [0, 0, 1, 0]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let sizes: Vec<u32> = (0..count)
        .map(|i| match ico[6 + 16 * i] {
            0 => 256,
            n => u32::from(n),
        })
        .collect();
    assert_eq!(sizes, [16, 24, 32, 48, 64, 128, 256]);

    let icns = bytes("crates/rustket/assets/icons/rustket.icns");
    assert_eq!(&icns[..4], b"icns");
    let len = |at: usize| u32::from_be_bytes(icns[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!(len(4), icns.len());
    let mut kinds = Vec::new();
    let mut at = 8;
    while at < icns.len() {
        kinds.push(String::from_utf8_lossy(&icns[at..at + 4]).into_owned());
        assert_eq!(&icns[at + 8..at + 12], b"\x89PNG", "PNG element");
        at += len(at + 4);
    }
    assert_eq!(at, icns.len());
    for kind in [
        "ic07", "ic08", "ic09", "ic10", "ic11", "ic12", "ic13", "ic14",
    ] {
        assert!(kinds.iter().any(|k| k == kind), "missing {kind}");
    }

    assert!(read("crates/rustket/build.rs").contains("\"assets/icons/rustket.ico\""));
    assert!(read("packaging/windows/rustket.iss").contains("assets\\icons\\rustket.ico"));
    assert!(read("packaging/macos/build.sh").contains("$ICONS/rustket.icns"));
}

/// Identifiers shared by the app and the Windows/macOS packages.
#[test]
fn windows_and_macos_identifiers() {
    let id = "io.github.sokolcloud.rustket";
    let scheme = rustket::url_handler::MIME
        .strip_prefix("x-scheme-handler/")
        .unwrap();
    let iss = read("packaging/windows/rustket.iss");
    assert!(iss.contains(&format!("#define AppUserModelID \"{id}\"")));
    assert!(iss.contains(&format!("#define Scheme \"{scheme}\"")));
    for value in [
        r#"ValueName: ""; ValueData: "URL:Rocket.Chat Protocol""#,
        r#"ValueName: "URL Protocol"; ValueData: """#,
        r#"ValueData: """{app}\rustket.exe"",0""#,
        r#"ValueData: """{app}\rustket.exe"" -- ""%1""""#,
    ] {
        assert!(iss.contains(value), "missing {value}");
    }
    let mac = read("packaging/macos/build.sh");
    assert!(mac.contains(&format!("<string>{id}</string>")));
    assert!(mac.contains(&format!("<string>{scheme}</string>")));
    assert!(mac.contains("export MACOSX_DEPLOYMENT_TARGET=11.0"));
}

/// The installer registers the command the app writes for itself, and the
/// uninstaller removes it and the one of earlier versions.
#[test]
fn both_registrations_are_removed() {
    let iss = read("packaging/windows/rustket.iss");
    let command = rustket::url_handler::windows::command_value(Path::new(r"{app}\rustket.exe"));
    let value = format!("ValueData: \"{}\"", command.replace('"', "\"\""));
    assert!(iss.contains(&value), "missing {value}");
    let start = index_of(&iss, "procedure RemoveScheme", "rustket.iss");
    let end = index_of(&iss, "procedure CurUninstallStepChanged", "rustket.iss");
    let body = &iss[start..end];
    let now = command.replace(r"{app}\rustket.exe", "' + ExePath() + '");
    let earlier = now.replace("-- ", "");
    assert_ne!(now, earlier);
    for command in [now, earlier] {
        let compare = format!("CompareText(Command, '{command}') = 0");
        assert!(body.contains(&compare), "missing {compare}");
    }
}

/// The rpm requires the same dlopen'ed libraries as the deb (by soname).
#[test]
fn rpm_spec_mirrors_deb_depends() {
    let spec = read("packaging/rpm/rustket.spec");
    let requires: Vec<&str> = spec
        .lines()
        .filter_map(|l| l.strip_prefix("Requires:"))
        .map(str::trim)
        .collect();
    let deb = read("packaging/deb/depends");
    assert_eq!(requires.len(), deb.trim().split(", ").count());
    for lib in [
        "libxkbcommon.so.0",
        "libxkbcommon-x11.so.0",
        "libX11.so.6",
        "libX11-xcb.so.1",
        "libXcursor.so.1",
        "libXi.so.6",
    ] {
        assert!(
            requires.contains(&format!("{lib}()(64bit)").as_str()),
            "missing {lib}"
        );
    }
    assert!(spec.contains("Recommends:     libdbus-1.so.3()(64bit)"));
    assert!(spec.contains("%global debug_package %{nil}"));
}

#[test]
#[ignore = "builds the dist profile and the .deb (minutes); run with --ignored"]
fn package_script() {
    let status = std::process::Command::new("bash")
        .arg(root().join("packaging/test.sh"))
        .status()
        .unwrap_or_else(|e| panic!("packaging/test.sh: {e}"));
    assert!(status.success(), "packaging/test.sh failed");
}

fn index_of(text: &str, needle: &str, what: &str) -> usize {
    text.find(needle)
        .unwrap_or_else(|| panic!("{what}: missing {needle}"))
}

/// Every package writes the `install-kind` marker the self-updater reads.
#[test]
fn install_kind_markers() {
    let marker = "usr/lib/rustket/install-kind";
    let common = read("packaging/common.sh");
    assert!(common.contains("install_marker()"));
    for (script, kind) in [
        ("packaging/deb/build.sh", "deb"),
        ("packaging/rpm/build.sh", "rpm"),
        ("packaging/appimage/build.sh", "appimage"),
    ] {
        let text = read(script);
        assert!(
            text.contains(&format!("{marker}\" {kind}\n")),
            "{script} writes the {kind} marker"
        );
    }
    let spec = read("packaging/rpm/rustket.spec");
    let files = index_of(&spec, "%files", "rustket.spec");
    assert!(spec[files..].contains("%dir /usr/lib/rustket\n"));
    assert!(spec[files..].contains(&format!("/{marker}\n")));

    let ps1 = read("packaging/windows/build.ps1");
    let write = index_of(
        &ps1,
        "Set-Content -LiteralPath (Join-Path $AppDir 'install-kind') -Value 'zip'",
        "build.ps1",
    );
    assert!(write < index_of(&ps1, "Compress-Archive", "build.ps1"));
    // The installer's file list is explicit and must not ship the zip marker.
    assert!(!read("packaging/windows/rustket.iss").contains("install-kind"));

    let mac = read("packaging/macos/build.sh");
    let write = index_of(
        &mac,
        "install_marker \"$APP/Contents/Resources/install-kind\" dmg",
        "macos/build.sh",
    );
    assert!(write < index_of(&mac, "codesign", "macos/build.sh"));

    let test = read("packaging/test.sh");
    assert!(test.contains(&format!("./{marker}\n")));
    assert!(test.contains(&format!("    {marker}; do")));
    assert!(test.contains("= deb ]"));
    assert!(test.contains("= appimage ]"));
    assert!(read(".github/workflows/release.yml").contains(&format!("/{marker}; do")));
}

/// The Linux policy files of `packaging/policy/` (docs/policy.md section 14).
const POLICY_DOCS: [&str; 2] = ["policy.schema.json", "50-example.json"];

/// The deb and rpm own the empty policy directory (root:root, 0755) and
/// install the Linux policy schema and example with the documentation.
#[test]
fn linux_packages_own_the_policy_directory() {
    let dir = rustket_core::policy::MANAGED_DIR;
    assert_eq!(dir, "/etc/rustket/policies/managed");
    let common = read("packaging/common.sh");
    assert!(common.contains("install_policy_docs() {"));
    for f in POLICY_DOCS {
        assert!(
            common.contains(&format!(
                "install -Dm644 \"$ROOT/packaging/policy/{f}\" \"$1/{f}\"\n"
            )),
            "common.sh installs {f}"
        );
        assert!(root().join("packaging/policy").join(f).is_file(), "{f}");
    }
    let make_dir = format!("install -d -m755 \"$STAGE{dir}\"\n");
    let deb = read("packaging/deb/build.sh");
    assert!(deb.contains(&make_dir), "deb/build.sh");
    assert!(deb.contains("install_policy_docs \"$DOC/policy\"\n"));
    let rpm = read("packaging/rpm/build.sh");
    assert!(rpm.contains(&make_dir), "rpm/build.sh");
    assert!(rpm.contains("install_policy_docs \"$STAGE/usr/share/doc/rustket/policy\"\n"));

    let spec = read("packaging/rpm/rustket.spec");
    let files = &spec[index_of(&spec, "%files", "rustket.spec")..];
    for d in ["/etc/rustket", "/etc/rustket/policies", dir] {
        assert!(
            files.contains(&format!("%dir %attr(0755,root,root) {d}\n")),
            "rustket.spec owns {d}"
        );
    }
    assert!(files.contains("%dir /usr/share/doc/rustket/policy\n"));
    for f in POLICY_DOCS {
        assert!(files.contains(&format!("%doc /usr/share/doc/rustket/policy/{f}\n")));
    }

    // The package test: the docs and the directory are there, and nothing
    // else lies outside /usr.
    let test = read("packaging/test.sh");
    assert!(test.contains(&format!("    .{dir}/\n")));
    for f in POLICY_DOCS {
        assert!(test.contains(&format!("    ./usr/share/doc/rustket/policy/{f}\n")));
    }
    assert!(test.contains("check \"nothing outside /usr except the policy directory\""));
    assert!(test.contains("check \"policy directory: empty\""));
    assert!(test.contains("check \"policy directory: root:root 0755\""));
    assert!(!test.contains("check \"nothing outside /usr\" "));

    let release = read(".github/workflows/release.yml");
    let linux = job(&release, "linux", Some("windows"));
    assert!(linux.contains(&format!(" {dir} ")), "the rpm check");
    for f in POLICY_DOCS {
        assert!(linux.contains(&format!(" /usr/share/doc/rustket/policy/{f} ")));
    }
}

/// The templates ship as one release asset built from the checked-in files,
/// published, checksummed and required like the packages. The updater never
/// takes it for a package (`updater::assets` tests).
#[test]
fn policy_templates_release_asset() {
    let script = read("packaging/policy-templates.sh");
    assert!(
        script.contains("ZIP=\"$(cd \"$DEST\" && pwd)/Rustket-$VERSION-policy-templates.zip\"\n")
    );
    assert!(script.contains("cp -R \"$ROOT/packaging/policy/.\" \"$TMP/\"\n"));
    assert!(script.contains("cp \"$ROOT/docs/policies.md\" \"$TMP/policies.md\"\n"));
    // The inventory and compliance scripts are static files.
    let copy = POLICY_SCRIPTS
        .iter()
        .map(|f| format!(" \"$ROOT/packaging/policy-scripts/{f}\""))
        .collect::<String>();
    assert!(script.contains(&format!(
        "mkdir \"$TMP/scripts\"\ncp{copy} \"$TMP/scripts/\"\n"
    )));
    assert!(script.contains("chmod 755 \"$TMP/scripts/rustket-policy-check.sh\"\n"));
    let mut found: Vec<String> = std::fs::read_dir(root().join("packaging/policy-scripts"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    assert_eq!(found, POLICY_SCRIPTS, "packaging/policy-scripts/");
    assert!(
        script
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .all(|l| !l.contains("cargo") && !l.contains("build_binary")),
        "no build"
    );
    assert!(root().join("docs/policies.md").is_file());

    let release = read(".github/workflows/release.yml");
    let linux = job(&release, "linux", Some("windows"));
    assert!(linux.contains("--no-install-recommends rpm desktop-file-utils zip\n"));
    let collect = index_of(&linux, "- name: Collect\n", "linux job");
    let built = index_of(&linux, "packaging/policy-templates.sh dist\n", "linux job");
    let upload = index_of(&linux, "- name: Upload the policy templates\n", "linux job");
    assert!(collect < built && built < upload);
    assert!(linux[upload..].contains(
        "path: dist/*-policy-templates.zip\n          archive: false\n          if-no-files-found: error\n"
    ));

    let publish = job(&release, "publish", None);
    let required = index_of(&publish, "for want in ", "publish job");
    let check = index_of(&publish, "compgen -G", "publish job");
    assert!(publish[required..check].contains("'*-policy-templates.zip'"));
    let sums = index_of(&publish, "sha256sum -- * >SHA256SUMS\n", "publish job");
    assert!(check < sums);
    assert!(publish.contains("--generate-notes \"${prerelease[@]}\" release/*\n"));

    assert!(!read(".github/workflows/app-store.yml").contains("policy-templates"));
    assert!(!read("packaging/macos/build.sh").contains("packaging/policy"));
}

/// The inventory and compliance scripts of the templates archive
/// (packaging/policy-scripts/, `scripts/` in the archive).
const POLICY_SCRIPTS: [&str; 2] = ["rustket-policy-check.ps1", "rustket-policy-check.sh"];

/// Whether `tool` runs (`tool arg`).
#[cfg(unix)]
fn have(tool: &str, arg: &str) -> bool {
    std::process::Command::new(tool)
        .arg(arg)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// The archive packaging/policy-templates.sh builds: every template, the
/// reference and the scripts, the shell script executable.
#[cfg(unix)]
#[test]
fn policy_templates_archive_contents() {
    if !have("zip", "-v") || !have("unzip", "-v") {
        eprintln!("zip or unzip not found; skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = std::process::Command::new("bash")
        .arg(root().join("packaging/policy-templates.sh"))
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let zip = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    assert!(zip.ends_with("-policy-templates.zip"), "{zip}");
    let list = |args: &[&str]| {
        let out = std::process::Command::new("unzip")
            .args(args)
            .arg(&zip)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let names: Vec<String> = list(&["-Z1"]).lines().map(str::to_owned).collect();
    let mut want: Vec<String> = [
        "50-example.json",
        "en-US/rustket.adml",
        "policies.md",
        "policy.schema.json",
        "ru-RU/rustket.adml",
        "rustket-intune-macos.plist",
        "rustket-jamf-schema.json",
        "rustket.admx",
        "rustket.mobileconfig",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .chain(POLICY_SCRIPTS.iter().map(|f| format!("scripts/{f}")))
    .collect();
    want.sort();
    assert_eq!(names, want);
    let long = list(&["-Z"]);
    assert!(
        long.lines()
            .any(|l| l.starts_with("-rwxr-xr-x") && l.ends_with(" scripts/rustket-policy-check.sh")),
        "{long}"
    );
}

/// packaging/policy-scripts/rustket-policy-check.sh against a fake
/// executable that serves a real `--dump-policy` report. The PowerShell
/// twin cannot run here (no PowerShell on the Linux runners).
#[cfg(unix)]
#[test]
fn policy_check_shell_script() {
    use rustket_core::policy::{Context, Os, RawValue, Snapshot, SourceId, Trust};
    use std::os::unix::fs::PermissionsExt as _;

    let script = root().join("packaging/policy-scripts/rustket-policy-check.sh");
    for shell in ["sh", "bash"] {
        let ok = std::process::Command::new(shell)
            .arg("-n")
            .arg(&script)
            .status()
            .unwrap()
            .success();
        assert!(ok, "{shell} -n");
    }
    // macOS reads the report with osascript, Linux with python3.
    if !cfg!(target_os = "macos") && !have("python3", "-V") {
        eprintln!("python3 not found; skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let snaps = [Snapshot::new(SourceId::Test("a".into()), Trust::Full)
        .with("RequireHttps", RawValue::Bool(true))
        .with("OrganizationName", RawValue::String("x\ny".into()))];
    let ctx = Context {
        client_version: "0.4.0".into(),
        os: Os::Linux,
        mas: false,
        self_update: false,
    };
    let dump = dir.path().join("dump.json");
    std::fs::write(
        &dump,
        rustket_core::policy::dump_json(&rustket_core::policy::resolve(&snaps, &ctx)).unwrap(),
    )
    .unwrap();
    // Asked for the report, the fake leaves a mark.
    let fake = dir.path().join("rustket");
    std::fs::write(
        &fake,
        "#!/bin/sh\ncase \"$1\" in\n--version) echo \"rustket $FAKE_VERSION\" ;;\n\
         --dump-policy) : >\"$FAKE_MARK\"; cat \"$FAKE_DUMP\" ;;\n*) exit 3 ;;\nesac\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mark = dir.path().join("asked");
    let run = |version: &str, args: &[&str]| {
        let _ = std::fs::remove_file(&mark);
        let out = std::process::Command::new("sh")
            .arg(&script)
            .args(args)
            .env("RUSTKET_BIN", &fake)
            .env("FAKE_VERSION", version)
            .env("FAKE_DUMP", &dump)
            .env("FAKE_MARK", &mark)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            mark.exists(),
        )
    };
    let (code, text, asked) = run("0.4.0", &["RequireHttps"]);
    assert_eq!((code, asked), (Some(0), true), "{text}");
    assert!(
        text.contains("Rustket 0.4.0: RequireHttps applied: true from test:a"),
        "{text}"
    );
    // The display form escapes the line break; printed as one line.
    let (code, text, _) = run("0.4.1", &["OrganizationName"]);
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(
        text,
        "Rustket 0.4.1: OrganizationName invalid: \"x\\ny\" from test:a\n"
    );
    let (_, text, _) = run("0.4.1", &["--jamf", "OrganizationName"]);
    assert_eq!(
        text,
        "<result>Rustket 0.4.1: OrganizationName invalid: \"x\\ny\" from test:a</result>\n"
    );
    let (code, text, _) = run("1.0.0", &["SupportUrl"]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("SupportUrl not set"), "{text}");
    let (code, text, asked) = run("0.4.0", &[]);
    assert_eq!((code, asked), (Some(0), false), "{text}");
    // Older copies are never asked: they would open their window.
    let (code, text, asked) = run("0.3.2", &["RequireHttps"]);
    assert_eq!((code, asked), (Some(1), false), "{text}");
    assert!(text.contains("older than 0.4.0"), "{text}");
    let (code, text, _) = run("garbage", &["RequireHttps"]);
    assert_eq!(code, Some(1), "{text}");
    // A Jamf extension attribute always succeeds and wraps the summary.
    let (code, text, _) = run("0.4.0", &["--jamf", "SupportUrl"]);
    assert_eq!(code, Some(0));
    assert_eq!(text, "<result>Rustket 0.4.0: SupportUrl not set</result>\n");
    // Without arguments the defaults at the top of the script apply, as for
    // tools that pass none.
    let source = std::fs::read_to_string(&script).unwrap();
    assert!(source.contains("\nDEFAULT_KEY=\"\"\nJAMF=0\n"));
    let edited = dir.path().join("edited.sh");
    std::fs::write(
        &edited,
        source.replace(
            "\nDEFAULT_KEY=\"\"\nJAMF=0\n",
            "\nDEFAULT_KEY=\"RequireHttps\"\nJAMF=1\n",
        ),
    )
    .unwrap();
    let out = std::process::Command::new("sh")
        .arg(&edited)
        .env("RUSTKET_BIN", &fake)
        .env("FAKE_VERSION", "0.4.0")
        .env("FAKE_DUMP", &dump)
        .env("FAKE_MARK", &mark)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "<result>Rustket 0.4.0: RequireHttps applied: true from test:a</result>\n"
    );
    // Arguments replace both defaults.
    let out = std::process::Command::new("sh")
        .arg(&edited)
        .arg("SupportUrl")
        .env("RUSTKET_BIN", &fake)
        .env("FAKE_VERSION", "0.4.0")
        .env("FAKE_DUMP", &dump)
        .env("FAKE_MARK", &mark)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Rustket 0.4.0: SupportUrl not set\n"
    );
    let out = std::process::Command::new("sh")
        .arg(&script)
        .env("RUSTKET_BIN", dir.path().join("missing"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("not installed"));
}

/// Run as root, the check starts only a program that root alone can change,
/// without a link on the way to it: neither the copy it finds by itself nor
/// `RUSTKET_BIN` is an exception. `id` and `find` stand in for a run as
/// root: `find` takes the test's own files for root's, except below `user`.
#[cfg(unix)]
#[test]
fn the_check_refuses_links_and_user_apps() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::path::Path;

    let script = root().join("packaging/policy-scripts/rustket-policy-check.sh");
    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let mark = base.join("started");
    let program = |path: &Path, text: &str| {
        let dir = path.parent().unwrap();
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(path, format!("#!/bin/sh\n{text}")).unwrap();
        for p in [dir, path] {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    };
    let app = ": >\"$MARK\"\necho 'rustket 0.5.0'\n";
    let tools = base.join("tools");
    program(&tools.join("id"), "echo 0\n");
    // A link that root made looks as on macOS, where it has the mode 755.
    program(
        &tools.join("find"),
        "path=$1\nshift\ncase \"$path\" in /*) p=$path ;; *) p=$(pwd -P)/$path ;; esac\n\
         case \"$p\" in\n\"$BASE\"/user*) exit 0 ;;\n\"$BASE\"/*) ;;\n*) echo \"$path\"; exit ;;\nesac\n\
         if [ -L \"$path\" ]; then echo \"$path\"; exit; fi\n\
         real=/usr/bin/find\n\
         [ \"$2 $3\" = \"-user 0\" ] || exit 9\nshift 3\nexec \"$real\" \"$path\" -prune \"$@\"\n",
    );
    let run = |bin: Option<&Path>, path: &Path| {
        let _ = std::fs::remove_file(&mark);
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.arg(&script)
            .env(
                "PATH",
                format!("{}:{}:/usr/bin:/bin", tools.display(), path.display()),
            )
            .current_dir(&base)
            .env("BASE", &base)
            .env("MARK", &mark)
            .env_remove("RUSTKET_BIN");
        if let Some(bin) = bin {
            cmd.env("RUSTKET_BIN", bin);
        }
        let out = cmd.output().unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            mark.exists(),
        )
    };
    let refused = |bin: Option<&Path>, path: &Path| {
        let (code, text, started) = run(bin, path);
        assert_eq!((code, started), (Some(1), false), "{bin:?}: {text}");
        assert!(text.contains("not started as root"), "{bin:?}: {text}");
    };

    let own = base.join("opt/rustket");
    program(&own, app);
    let (code, text, started) = run(Some(&own), &base);
    assert_eq!((code, started), (Some(0), true), "{text}");
    assert_eq!(text, format!("Rustket 0.5.0 at {}\n", own.display()));

    // A user's copy, named or found (macOS looks in /Applications only).
    let users = base.join("user/rustket");
    program(&users, app);
    refused(Some(&users), &base);
    if !cfg!(target_os = "macos") {
        refused(None, &base.join("user"));
    }
    // Links: to the program, and among its directories.
    let link = base.join("opt/link");
    symlink(&users, &link).unwrap();
    refused(Some(&link), &base);
    symlink(base.join("user"), base.join("linked")).unwrap();
    refused(Some(&base.join("linked/rustket")), &base);
    symlink(base.join("opt"), base.join("linked-own")).unwrap();
    refused(Some(&base.join("linked-own/rustket")), &base);
    refused(Some(Path::new("opt/rustket")), &base);
    // Found through a linked directory (/usr/sbin on some systems), the
    // copy's real place counts.
    if !cfg!(target_os = "macos") {
        let (code, text, started) = run(None, &base.join("linked-own"));
        assert_eq!((code, started), (Some(0), true), "{text}");
        assert_eq!(text, format!("Rustket 0.5.0 at {}\n", own.display()));
        refused(None, &base.join("linked"));
    }
    // Writable for a group or for everyone.
    for mode in [0o775, 0o757] {
        let dir = base.join("opt");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
        refused(Some(&own), &base);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// The PowerShell twin looks for a user's own installation only when it runs
/// without administrator rights.
#[test]
fn the_windows_check_skips_user_installations_when_elevated() {
    let ps1 = read("packaging/policy-scripts/rustket-policy-check.ps1");
    assert!(ps1.contains("$hives = if ($elevated) { @('LocalMachine') } else"));
    assert!(ps1.contains("foreach ($hive in $hives) {"));
}

/// Elevated, the copy found by the script is started only below the program
/// folders; the check stands before the only start.
#[test]
fn the_windows_check_starts_program_folders_only_when_elevated() {
    let ps1 = read("packaging/policy-scripts/rustket-policy-check.ps1");
    let check = index_of(&ps1, "if (-not (Test-Below $Exe $programs)) {", "the check");
    assert!(index_of(&ps1, "if ($found -and $elevated) {", "the condition") < check);
    assert!(check < index_of(&ps1, "Start-Process -FilePath $Exe", "the start"));
    assert_eq!(ps1.matches("Start-Process -FilePath").count(), 1);
}

/// The updater trusts the team that signs the releases.
#[cfg(feature = "self-update")]
#[test]
fn updater_knows_the_signing_team() {
    let team = rustket::updater::install::macos::TEAM_ID;
    let build = read("packaging/macos/build.sh");
    assert!(build.contains(&format!("\nTEAM_ID=\"${{APPLE_TEAM_ID:-{team}}}\"\n")));
}

/// The templates name what the readers read: the ADMX writes the Windows
/// reader's key (a list policy its subkey) and the profile forces values of
/// the app's own preference domain.
#[test]
fn policy_templates_match_the_readers() {
    use rustket_core::policy::{ValueType, specs};
    let key = rustket::policy::registry::POLICY_KEY;
    let admx = read("packaging/policy/rustket.admx");
    for s in specs() {
        let start = index_of(
            &admx,
            &format!("<policy name=\"{}\" ", s.name),
            "rustket.admx",
        );
        let policy = &admx[start..start + index_of(&admx[start..], "</policy>", s.name)];
        let tag = &policy[..index_of(policy, ">", s.name)];
        assert!(
            tag.contains(&format!(" key=\"{key}\"")),
            "{}: {tag}",
            s.name
        );
        if s.value_type == ValueType::StringList {
            assert!(
                policy.contains(&format!("<list id=\"{0}\" key=\"{key}\\{0}\" ", s.name)),
                "{}",
                s.name
            );
        }
    }
    let keys: Vec<&str> = admx
        .match_indices(" key=\"")
        .map(|(i, m)| {
            let rest = &admx[i + m.len()..];
            &rest[..rest.find('"').unwrap()]
        })
        .collect();
    assert!(
        keys.iter()
            .all(|k| *k == key || k.starts_with(&format!("{key}\\")))
    );

    let profile = read("packaging/policy/rustket.mobileconfig");
    let forced = index_of(&profile, "<key>Forced</key>", "rustket.mobileconfig");
    let domain = profile[..forced]
        .rfind("<key>")
        .map(|i| &profile[i + 5..])
        .and_then(|d| d.split_once("</key>"))
        .map(|(d, _)| d)
        .unwrap();
    assert_eq!(domain, rustket::BUNDLE_ID);
}

/// The files under `dir` (relative to the root), without build folders.
fn files_under(dir: &str, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(root().join(dir)).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        let path = format!("{dir}/{name}");
        let kind = entry.file_type().unwrap();
        if kind.is_file() {
            out.push(path);
        } else if kind.is_dir() && !matches!(&*name, "out" | "build" | "target" | "node_modules") {
            files_under(&path, out);
        }
    }
}

/// The word after `command` in each of the lines of `text` that have it
/// (PowerShell's `throw` lines name it in their message).
fn arguments<'a>(text: &'a str, command: &str) -> Vec<&'a str> {
    text.lines()
        .filter(|l| !l.contains("throw '"))
        .filter_map(|l| l.split_once(command)?.1.split_whitespace().next())
        .collect()
}

/// The jobs of a workflow as (name, text); an action counts as one job.
/// `code` has no comments.
fn jobs(code: &str) -> Vec<(&str, String)> {
    let Some((_, all)) = code.split_once("\njobs:\n") else {
        return vec![("action", code.to_owned())];
    };
    let mut out: Vec<(&str, String)> = Vec::new();
    for line in all.lines() {
        let name = line
            .strip_prefix("  ")
            .filter(|l| !l.starts_with(' '))
            .and_then(|l| l.trim_end().strip_suffix(':'));
        if let Some(name) = name {
            out.push((name, String::new()));
        } else if let Some((_, text)) = out.last_mut() {
            text.push_str(line);
            text.push('\n');
        }
    }
    out
}

/// A step that installs the pinned Rust, itself or through the script or
/// the action that does.
fn installs_rust(step: &str) -> bool {
    [
        "rustup toolchain install ",
        "packaging/windows/ci-toolchain.ps1",
        "uses: ./.github/actions/android-toolchain",
    ]
    .iter()
    .any(|s| step.contains(s))
}

/// A step that runs cargo, itself or through a script of the repository.
/// Not `mobile/ios/walks.sh`: in CI it gets the mock server's program built.
fn runs_cargo(step: &str) -> bool {
    // A cache key names the scripts, it does not run them.
    let step: String = step
        .lines()
        .filter(|l| !l.contains("hashFiles("))
        .collect::<Vec<_>>()
        .join("\n");
    [
        "cargo ",
        "build-rust.sh",
        "dev/ios-kit.sh",
        "gradlew",
        "packaging/notices.py",
        "packaging/test.sh",
        "packaging/windows/build.ps1",
    ]
    .iter()
    .any(|s| step.contains(s))
        || step.contains("packaging/macos/build.sh")
            && !step.contains("PREBUILT_APP: 1")
            && !step.contains("bash -n packaging/macos/build.sh")
}

/// What is wrong with a workflow's or an action's jobs: a step that runs
/// cargo without the pinned Rust installed before it, which would build with
/// the runner image's own stable. An install step with an `if` serves only
/// the steps with the same one.
fn unpinned_steps(code: &str) -> Vec<String> {
    let condition = |step: &str| {
        step.lines()
            .find_map(|l| l.trim_start_matches([' ', '-']).strip_prefix("if: "))
            .map(str::to_owned)
    };
    let mut wrong = Vec::new();
    for (name, text) in jobs(code) {
        let Some((head, _)) = text.split_once("steps:\n") else {
            continue;
        };
        let steps = &text[head.len() + "steps:\n".len()..];
        let indent = steps.len() - steps.trim_start_matches(' ').len();
        let start = format!("\n{}- ", " ".repeat(indent));
        let mut installed: Vec<Option<String>> = Vec::new();
        for step in format!("\n{steps}").split(&start).skip(1) {
            let when = condition(step);
            if installs_rust(step) {
                installed.push(when);
            } else if runs_cargo(step) && !installed.iter().any(|i| i.is_none() || *i == when) {
                wrong.push(format!("{name}: {}", step.lines().next().unwrap()));
            }
        }
    }
    wrong
}

/// CI and the release build with the one exact Rust version in
/// `.github/rust-version`: no workflow, action or script installs or uses a
/// channel, which could change between a green CI and the release.
#[test]
fn ci_pins_the_rust_version() {
    let pinned = read(".github/rust-version");
    let numbers = |v: &str| -> Vec<u32> { v.split('.').map(|n| n.parse().unwrap()).collect() };
    let version = numbers(pinned.strip_suffix('\n').unwrap());
    assert_eq!(version.len(), 3, "an exact version: {pinned}");
    let manifest = read("Cargo.toml");
    let least = manifest
        .lines()
        .find_map(|l| l.strip_prefix("rust-version = \"")?.strip_suffix('"'))
        .unwrap();
    assert!(version >= numbers(least), "{pinned} is below {least}");

    let mut files = Vec::new();
    for dir in [
        ".github",
        "packaging",
        "dev",
        "mobile/ios",
        "mobile/android",
    ] {
        files_under(dir, &mut files);
    }
    let mut installing = Vec::new();
    for file in files {
        let script = [".yml", ".yaml", ".sh", ".ps1", ".py"]
            .iter()
            .any(|e| file.ends_with(e));
        if !script {
            continue;
        }
        let code = without_comments(&read(&file));
        for line in code.lines() {
            let words: Vec<&str> = line
                .split(|c: char| !c.is_ascii_alphanumeric())
                .map(|w| w.trim_matches('_'))
                .collect();
            let rust = line.to_lowercase().contains("rustup")
                || line.contains("toolchain")
                || line.contains("cargo +")
                || line.contains("rustc +");
            assert!(
                !rust
                    || !words
                        .iter()
                        .any(|w| matches!(*w, "stable" | "beta" | "nightly")),
                "{file}: {line}"
            );
            for banned in [
                "rust-toolchain@",
                "RUSTUP_TOOLCHAIN",
                "rustup update",
                "rustup install",
                "rustup toolchain add",
                "sh.rustup.rs",
            ] {
                assert!(!line.contains(banned), "{file}: {line}");
            }
        }
        if file.starts_with(".github/") && file.ends_with(".yml") {
            assert_eq!(unpinned_steps(&code), [""; 0], "{file}");
            // The check sees the builds: without the installs it fails.
            let builds = jobs(&code).iter().any(|(_, j)| installs_rust(j));
            let without = code
                .replace("rustup toolchain install ", "true ")
                .replace("ci-toolchain.ps1", "none.ps1")
                .replace("actions/android-toolchain", "actions/none");
            assert_eq!(!unpinned_steps(&without).is_empty(), builds, "{file}");
        }
        let installs = arguments(&code, "rustup toolchain install ");
        let defaults = arguments(&code, "rustup default ");
        assert_eq!(installs, defaults, "{file}: installs what it uses");
        if installs.is_empty() {
            continue;
        }
        let (reads, argument) = if file.ends_with(".ps1") {
            (
                "$rust = (Get-Content (Join-Path $PSScriptRoot '../../.github/rust-version') -Raw).Trim()\n",
                "\"$rust-$triple\"",
            )
        } else {
            ("rust=\"$(cat .github/rust-version)\"\n", "\"$rust\"")
        };
        assert_eq!(code.matches(reads).count(), installs.len(), "{file}");
        assert!(installs.iter().all(|a| *a == argument), "{file}");
        installing.push(file);
    }
    installing.sort();
    assert_eq!(
        installing,
        [
            ".github/actions/android-toolchain/action.yml",
            ".github/workflows/app-store.yml",
            ".github/workflows/ci.yml",
            ".github/workflows/ios-release.yml",
            ".github/workflows/ios.yml",
            ".github/workflows/push-gateway.yml",
            ".github/workflows/release.yml",
            "packaging/windows/ci-toolchain.ps1",
        ]
    );
    // What a build leaves for later runs is made with that version, and a
    // new version runs the workflows that look at paths.
    let ios = read(".github/workflows/ios.yml");
    assert!(ios.contains("hashFiles('.github/rust-version', "));
    for workflow in [ios, read(".github/workflows/mobile.yml")] {
        let paths = workflow.matches("\n      - '.github/rust-version'\n");
        assert_eq!(paths.count(), 2);
    }
    // It would overrule the version above, and bind local builds.
    for file in ["rust-toolchain", "rust-toolchain.toml"] {
        assert!(!root().join(file).exists(), "{file}");
    }
}

/// CI runs the real policy readers: the Windows jobs opt in to the registry
/// round trip, the Linux job installs a root-owned policy file first and
/// opts in to reading it (the macOS reader's test needs no setup).
#[test]
fn ci_runs_the_policy_readers() {
    let ci = read(".github/workflows/ci.yml");
    assert_eq!(ci.matches("RUSTKET_TEST_POLICY_REGISTRY").count(), 1);
    assert_eq!(ci.matches("RUSTKET_TEST_POLICY_ETC").count(), 1);
    let linux = job(&ci, "linux", Some("windows"));
    let install = index_of(&linux, "- name: Install a test policy file\n", "linux job");
    let test = index_of(&linux, "- name: Test\n", "linux job");
    assert!(install < test);
    let dir = rustket_core::policy::MANAGED_DIR;
    assert!(linux[install..test].contains(&format!(
        "sudo install -d -o root -g root -m 755 /etc/rustket /etc/rustket/policies {dir}\n"
    )));
    let fixture = "crates/rustket-core/tests/fixtures/policy/ci-managed.json";
    assert!(root().join(fixture).is_file());
    assert!(linux[install..test].contains(&format!(
        "sudo install -o root -g root -m 644 {fixture} {dir}/50-rustket-ci.json\n"
    )));
    assert!(linux[test..].starts_with(
        "- name: Test\n        shell: bash\n        env:\n          RUSTKET_TEST_POLICY_ETC: 1\n        run: |\n"
    ));
    let windows = job(&ci, "windows", Some("macos"));
    let test = index_of(&windows, "- name: Test\n", "windows job");
    assert!(windows[test..].starts_with(
        "- name: Test\n        shell: bash\n        env:\n          RUSTKET_TEST_POLICY_REGISTRY: 1\n        run: |\n"
    ));
}

/// A silent update started by the app waits for it to quit and starts it
/// again (packaging/windows/rustket.iss).
#[test]
fn inno_silent_relaunch() {
    let iss = read("packaging/windows/rustket.iss");
    assert!(iss.contains("\nPrivilegesRequiredOverridesAllowed=commandline dialog\n"));
    assert!(iss.contains(
        "Filename: \"{app}\\rustket.exe\"; Flags: nowait runasoriginaluser; Check: RelaunchRequested"
    ));
    assert!(
        iss.contains("Result := WizardSilent() and (ExpandConstant('{param:relaunch|0}') = '1');")
    );
    let prepare = index_of(&iss, "function PrepareToInstall", "rustket.iss");
    let body = &iss[prepare..];
    assert!(body.contains("if RelaunchRequested() then"));
    assert!(body.contains("WaitForUpdatingApp()"));
    let wait = index_of(&iss, "function WaitForUpdatingApp", "rustket.iss");
    let wait = &iss[wait..prepare.max(wait)];
    assert!(wait.contains("while IsRustketRunning() and (I < 240) do"));
    assert!(wait.contains("Sleep(250);"));
    // An unfinished update is reported (`updater::relaunch::RESULT_FILE`)
    // and the old copy started again.
    assert!(body.contains("RelaunchExe := ExePath();"));
    let deinit = index_of(&iss, "procedure DeinitializeSetup", "rustket.iss");
    let deinit = &iss[deinit..];
    assert!(deinit.contains("if (RelaunchExe = '') or Installed then"));
    assert!(
        deinit.contains("SaveStringToFile(ExpandConstant('{src}\\result'), 'failed:' + FailedStep")
    );
    assert!(deinit.contains("ExecAsOriginalUser(RelaunchExe, "));
    assert!(iss.contains("if CurStep = ssPostInstall then\n    Installed := True;"));
}

#[cfg(feature = "self-update")]
#[test]
fn inno_app_id_matches() {
    let iss = read("packaging/windows/rustket.iss");
    // `{{` escapes the brace in Inno's AppId.
    let id = rustket::updater::INNO_APP_ID;
    assert!(
        iss.contains(&format!("AppId={{{id}")),
        "rustket.iss AppId is {id}"
    );
}

/// Release packages are built with the self-updater.
#[test]
fn release_builds_enable_the_updater() {
    let release = read(".github/workflows/release.yml");
    assert!(release.contains("\n  RUSTKET_CARGO_FEATURES: self-update\n"));
    assert!(release.contains("\n  RUSTKET_UPDATE_REPO: ${{ github.repository }}\n"));
    assert!(release.contains(
        "run: cargo build --locked --profile dist -p rustket --bin rustket --features \"$RUSTKET_CARGO_FEATURES\"\n"
    ));
    for script in ["packaging/common.sh", "packaging/macos/build.sh"] {
        assert!(
            read(script)
                .contains("${RUSTKET_CARGO_FEATURES:+--features \"$RUSTKET_CARGO_FEATURES\"}"),
            "{script} passes RUSTKET_CARGO_FEATURES"
        );
    }
    let ps1 = read("packaging/windows/build.ps1");
    assert!(ps1.contains("@('--features', $env:RUSTKET_CARGO_FEATURES)"));
    assert!(ps1.contains("--target $Triple @Features"));
    let manifest: toml::Table = toml::from_str(&read("crates/rustket/Cargo.toml")).unwrap();
    let feature = manifest["features"]["self-update"].as_array().unwrap();
    assert!(feature.iter().any(|f| f.as_str() == Some("dep:reqwest")));
    assert!(
        manifest["features"].get("default").is_none(),
        "self-update stays off by default"
    );
}

/// GitHub release notes come from CHANGELOG.md.
#[test]
fn release_notes_script() {
    let release = read(".github/workflows/release.yml");
    let changelog = index_of(&release, "\n  changelog:\n", "release.yml");
    assert!(release[changelog..].contains("bash packaging/release-notes.sh \"$version\""));
    assert_eq!(release.matches("    needs: [changelog]\n").count(), 3);
    assert!(release.contains("    needs: [linux, windows, macos]\n"));
    let publish = index_of(&release, "\n  publish:\n", "release.yml");
    let notes = index_of(
        &release,
        "bash packaging/release-notes.sh \"$VERSION\" >\"$RUNNER_TEMP/notes.md\"",
        "release.yml",
    );
    let create = index_of(&release, "gh release create", "release.yml");
    assert!(publish < notes && notes < create);
    assert!(release[create..].contains("--notes-file \"$RUNNER_TEMP/notes.md\" --generate-notes"));
}

/// `## [x.y.z] - YYYY-MM-DD` → `x.y.z`.
fn changelog_heading(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("## [")?;
    let (version, rest) = rest.split_once(']')?;
    Some((version, rest))
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

/// Every version bump needs its CHANGELOG.md section (the GitHub release
/// notes are taken from it, see packaging/release-notes.sh).
#[test]
fn changelog_documents_the_current_version() {
    let version = env!("CARGO_PKG_VERSION");
    let text = read("CHANGELOG.md");
    let lines: Vec<&str> = text.lines().collect();
    let headings: Vec<(usize, &str, &str)> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| changelog_heading(l).map(|(v, rest)| (i, v, rest)))
        .collect();
    assert_eq!(
        headings.first().map(|h| (h.1, h.2)),
        Some(("Unreleased", "")),
        "CHANGELOG.md starts with ## [Unreleased]"
    );

    let mut previous: Option<semver::Version> = None;
    for &(_, v, rest) in &headings[1..] {
        let parsed = semver::Version::parse(v).unwrap_or_else(|e| panic!("## [{v}]: {e}"));
        let date = rest
            .strip_prefix(" - ")
            .unwrap_or_else(|| panic!("## [{v}] needs \" - YYYY-MM-DD\""));
        assert!(is_date(date), "## [{v}]: bad date {date:?}");
        if let Some(prev) = &previous {
            assert!(parsed < *prev, "## [{v}] must come after older versions");
        }
        previous = Some(parsed);
    }

    let at = headings
        .iter()
        .position(|h| h.1 == version)
        .unwrap_or_else(|| panic!("CHANGELOG.md has no ## [{version}] section"));
    assert_eq!(at, 1, "## [{version}] is the newest release section");
    let start = headings[at].0 + 1;
    let end = headings.get(at + 1).map_or(lines.len(), |h| h.0);
    assert!(
        lines[start..end]
            .iter()
            .any(|l| !l.trim().is_empty() && !l.starts_with('[')),
        "## [{version}] is empty"
    );

    let link = |name: &str| {
        lines
            .iter()
            .find_map(|l| l.strip_prefix(&format!("[{name}]: ")))
            .unwrap_or_else(|| panic!("CHANGELOG.md has no [{name}] link"))
    };
    assert!(
        link("Unreleased").ends_with(&format!("/compare/v{version}...HEAD")),
        "[Unreleased] compares v{version}...HEAD"
    );
    assert!(link(version).contains(&format!("v{version}")));
}

/// packaging/release-notes.sh prints exactly the version's section.
#[cfg(unix)]
#[test]
fn release_notes_script_extracts_the_section() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("CHANGELOG.md");
    std::fs::write(
        &file,
        "# Changelog\n\n## [Unreleased]\n\n## [1.2.10] - 2026-01-02\n\n- ten\n\n\
         ## [1.2.1] - 2026-01-01\n\n### Fixed\n\n- one\n\n## [1.2.0] - 2025-12-31\n\n\
         [Unreleased]: https://example.invalid/compare/v1.2.10...HEAD\n",
    )
    .unwrap();
    let run = |version: &str| {
        std::process::Command::new("bash")
            .arg(root().join("packaging/release-notes.sh"))
            .arg(version)
            .arg(&file)
            .output()
            .unwrap()
    };
    let out = run("1.2.1");
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "### Fixed\n\n- one\n");
    let out = run("1.2.10");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "- ten\n");
    // Empty, missing and link-only sections fail.
    for version in ["1.2.0", "9.9.9", "Unreleased"] {
        assert!(!run(version).status.success(), "{version}");
    }
}

// Mac App Store flavor (docs/app-store.md, .github/workflows/app-store.yml).

/// The lines of `text` without YAML/shell comment lines.
fn without_comments(text: &str) -> String {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .map(|l| format!("{l}\n"))
        .collect()
}

/// The text of job `name` in a workflow (up to the next job), comments removed.
fn job(workflow: &str, name: &str, next: Option<&str>) -> String {
    let start = index_of(workflow, &format!("\n  {name}:\n"), name);
    let end = next.map_or(workflow.len(), |n| {
        index_of(workflow, &format!("\n  {n}:\n"), n)
    });
    assert!(start < end, "{name} comes before {next:?}");
    without_comments(&workflow[start..end])
}

#[test]
fn app_store_workflow() {
    let wf = read(".github/workflows/app-store.yml");
    let code = without_comments(&wf);
    assert!(wf.contains("\n  RUSTKET_CARGO_FEATURES: mas\n"));
    // Dependency build scripts in mas-build get a read-only token.
    assert!(wf.contains("\npermissions:\n  contents: read\n\n"));
    // A leading zero in the offset is not octal.
    assert_eq!(wf.matches("GITHUB_RUN_NUMBER + 10#$offset").count(), 2);
    assert!(
        !wf.contains("self-update"),
        "no updater in the store workflow"
    );
    assert!(!wf.contains("RUSTKET_UPDATE_REPO:"));
    assert!(wf.contains("\n  DEVELOPER_DIR: /Applications/Xcode_26.6.app/Contents/Developer\n"));
    assert!(wf.contains("\n    branches: ['app-store-dry-run']\n"));
    assert!(
        !wf.contains("\n  release:"),
        "releases made with GITHUB_TOKEN trigger nothing"
    );
    assert!(wf.contains("\n  group: app-store-${{ github.ref }}\n  cancel-in-progress: false\n"));

    let build = job(&wf, "mas-build", Some("mas-upload"));
    let upload = job(&wf, "mas-upload", Some("mas-sandbox-test"));
    let sandbox = job(&wf, "mas-sandbox-test", None);
    for (name, text) in [
        ("mas-build", &build),
        ("mas-upload", &upload),
        ("mas-sandbox-test", &sandbox),
    ] {
        assert!(text.contains("\n    runs-on: macos-26\n"), "{name} runs-on");
        assert!(
            text.contains("persist-credentials: false"),
            "{name} checkout"
        );
    }

    // The build job runs the app's code and gets no secrets.
    assert!(!build.contains("secrets."));
    assert!(!build.contains("environment:"));
    assert!(
        build.contains("MAS: 1\n          APP_ONLY: 1\n        run: packaging/macos/build.sh\n")
    );
    assert!(build.contains("-C \"$app/MacOS\" rustket -C ../Resources THIRD-PARTY-NOTICES.txt"));
    assert!(build.contains("retention-days: 7"));

    // The signing jobs run no cargo and never execute the binary.
    for (name, text) in [("mas-upload", &upload), ("mas-sandbox-test", &sandbox)] {
        for banned in ["cargo", "rustup", "--version", "--deep"] {
            assert!(!text.contains(banned), "{name} contains {banned}");
        }
        for run in text.match_indices("run: packaging/macos/build.sh") {
            let step = &text[text[..run.0].rfind("- name:").unwrap()..run.0];
            assert!(step.contains("MAS: 1\n"), "{name}: {step}");
            assert!(step.contains("PREBUILT_APP: 1\n"), "{name}: {step}");
            assert!(step.contains("MAS_BINARY: ${{ runner.temp }}/mas-binary/rustket\n"));
        }
        assert!(text.contains("if [ \"$listing\" != \"THIRD-PARTY-NOTICES.txt rustket \" ]; then"));
        assert!(text.contains("if: always()"), "{name} cleans up");
    }
    assert!(upload.contains("\n    environment: app-store\n"));
    assert!(upload.contains("\n    needs: [mas-build]\n"));
    assert!(upload.contains(
        "\n    if: startsWith(github.ref, 'refs/tags/v') || github.ref == 'refs/heads/app-store-dry-run'\n"
    ));
    assert!(sandbox.contains("\n    environment: macos-signing\n"));
    assert!(sandbox.contains("MAS_SANDBOX_TEST: 1\n"));
    assert!(sandbox.contains("github.ref == 'refs/heads/app-store-dry-run'"));

    // Upload only from v* tags, or on request from the dry-run branch.
    assert!(upload.contains(
        "      UPLOAD: ${{ startsWith(github.ref, 'refs/tags/v') || (github.event_name == 'workflow_dispatch' && github.ref == 'refs/heads/app-store-dry-run' && inputs.upload) }}\n"
    ));
    assert!(upload.contains("if: steps.signing.outputs.sign == 'true' && env.UPLOAD == 'true'"));
    assert_eq!(code.matches("xcrun altool --upload-package").count(), 1);
    assert_eq!(code.matches("xcrun altool --validate-app").count(), 1);
    assert_eq!(code.matches("--apple-id \"$MAS_APPLE_ID\"").count(), 2);
    assert_eq!(
        code.matches("python3 -I packaging/macos/altool_result.py \"$log\" \"$code\"")
            .count(),
        2
    );
    for banned in ["--auth-string", "--upload-app"] {
        assert!(!wf.contains(banned), "{banned}");
    }
    // The installer identity is not filtered by the codesigning policy.
    assert!(upload.contains("all=\"$(security find-identity -v \"$SIGNING_KEYCHAIN\")\""));
    assert!(upload.contains("-T /usr/bin/codesign -T /usr/bin/productbuild"));

    // Actions are pinned to the same commits as the release workflow.
    let release = read(".github/workflows/release.yml");
    for line in wf
        .lines()
        .filter(|l| l.trim_start().starts_with("- uses:") || l.trim_start().starts_with("uses:"))
    {
        let action = line.split("uses:").nth(1).unwrap().trim();
        let sha = action.split('@').nth(1).unwrap().split(' ').next().unwrap();
        assert_eq!(sha.len(), 40, "{action} is pinned to a commit");
        assert!(release.contains(action), "{action} as in release.yml");
    }
}

#[test]
fn release_pins_the_macos_toolchain() {
    let release = read(".github/workflows/release.yml");
    for name in ["macos-build", "macos"] {
        let start = index_of(&release, &format!("\n  {name}:\n"), name) + 1;
        // Up to the next job key or the comment above it.
        let job: String = release[start..]
            .lines()
            .enumerate()
            .take_while(|(i, l)| *i == 0 || !(l.starts_with("  ") && !l.starts_with("   ")))
            .map(|(_, l)| format!("{l}\n"))
            .collect();
        assert!(job.contains("\n    runs-on: macos-26\n"), "{name}");
        assert!(
            job.contains(
                "\n      DEVELOPER_DIR: /Applications/Xcode_26.6.app/Contents/Developer\n"
            ),
            "{name}"
        );
    }
    assert!(!release.contains("rustket/mas"));
    let ci = read(".github/workflows/ci.yml");
    assert_eq!(ci.matches("--features rustket/mas").count(), 4);
    assert!(ci.contains("- run: bash -n packaging/macos/build.sh\n"));
}

/// `<key>` → value lines of a flat XML plist (entitlements files).
fn plist_entries(text: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            let key = l.strip_prefix("<key>")?.strip_suffix("</key>")?;
            Some((key.to_owned(), lines[i + 1].to_owned()))
        })
        .collect()
}

#[test]
fn mas_entitlements() {
    let id = rustket::BUNDLE_ID;
    let text = read("packaging/macos/rustket-mas.entitlements");
    let entries = plist_entries(&text);
    let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        keys,
        [
            "com.apple.application-identifier",
            "com.apple.developer.team-identifier",
            "com.apple.security.app-sandbox",
            "com.apple.security.files.user-selected.read-write",
            "com.apple.security.network.client",
        ]
    );
    let value = |k: &str| entries.iter().find(|(key, _)| key == k).unwrap().1.clone();
    let team = value("com.apple.developer.team-identifier");
    let team = team
        .strip_prefix("<string>")
        .and_then(|t| t.strip_suffix("</string>"))
        .unwrap();
    assert_eq!(team, "D6JXBXV9Q5");
    assert_eq!(
        value("com.apple.application-identifier"),
        format!("<string>{team}.{id}</string>")
    );
    for key in &keys[2..] {
        assert_eq!(value(key), "<true/>", "{key}");
    }

    let test = read("packaging/macos/rustket-sandbox-test.entitlements");
    let test_keys: Vec<String> = plist_entries(&test).into_iter().map(|(k, _)| k).collect();
    assert_eq!(test_keys, keys[2..]);
    for text in [&text, &test] {
        for banned in [
            "network.server",
            "temporary-exception",
            "automation.apple-events",
            "files.all",
            "get-task-allow",
            "security.cs.",
            "inherit",
        ] {
            assert!(!text.contains(banned), "{banned}");
        }
    }
    let mac = read("packaging/macos/build.sh");
    assert!(mac.contains("ENTITLEMENTS=\"$MACOS/rustket-mas.entitlements\""));
    assert!(mac.contains("ENTITLEMENTS=\"$MACOS/rustket-sandbox-test.entitlements\""));
}

/// `LOCALIZATIONS="…"` of packaging/macos/build.sh.
fn mac_localizations() -> Vec<String> {
    read("packaging/macos/build.sh")
        .lines()
        .find_map(|l| l.strip_prefix("LOCALIZATIONS=\""))
        .and_then(|l| l.strip_suffix('"'))
        .expect("LOCALIZATIONS in build.sh")
        .split(' ')
        .map(str::to_owned)
        .collect()
}

/// The bundle localizations follow the bundled UI languages (both flavors
/// share `write_info_plist` and `install_localizations`).
#[test]
fn mac_localizations_in_sync() {
    let i18n = read("crates/rustket/src/i18n.rs");
    let complete: Vec<String> = i18n
        .lines()
        .find_map(|l| {
            l.trim()
                .strip_prefix("pub(crate) const BUNDLED_COMPLETE: &[&str] = &[")
        })
        .and_then(|l| l.strip_suffix("];"))
        .expect("BUNDLED_COMPLETE")
        .split(", ")
        .map(|s| match s.trim_matches('"') {
            "zh" => "zh-Hans".to_owned(),
            other => other.to_owned(),
        })
        .collect();
    let langs = mac_localizations();
    assert_eq!(langs, complete);

    let mut dirs: Vec<String> = std::fs::read_dir(root().join("packaging/macos/InfoPlist"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    dirs.sort();
    let mut want: Vec<String> = langs.iter().map(|l| format!("{l}.lproj")).collect();
    want.sort();
    assert_eq!(dirs, want);
    for l in &langs {
        let strings = read(&format!(
            "packaging/macos/InfoPlist/{l}.lproj/InfoPlist.strings"
        ));
        let line = strings
            .lines()
            .find(|s| s.starts_with("\"NSLocalNetworkUsageDescription\" = \""))
            .unwrap_or_else(|| panic!("{l}: NSLocalNetworkUsageDescription"));
        assert!(
            line.ends_with("\";") && line.contains("Rustket"),
            "{l}: {line}"
        );
    }

    let mac = read("packaging/macos/build.sh");
    assert!(mac.contains(
        "    for l in $LOCALIZATIONS; do\n        langs+=\"        <string>$l</string>\"$'\\n'\n"
    ));
    assert!(
        mac.contains("    <key>CFBundleLocalizations</key>\n    <array>\n${langs}    </array>\n")
    );
    // Both assembly branches (MAS and dmg) install them.
    assert_eq!(mac.matches("\n    install_localizations\n").count(), 2);
    assert_eq!(mac.matches("\n    compile_assets\n").count(), 2);
    assert_eq!(
        mac.matches("\n    write_info_plist \"$APP/Contents/Info.plist\"\n")
            .count(),
        2
    );
}

#[test]
fn mas_info_plist() {
    let mac = read("packaging/macos/build.sh");
    let id = rustket::BUNDLE_ID;
    for want in [
        format!("            <key>CFBundleURLName</key>\n            <string>{id}</string>\n"),
        format!("    <key>CFBundleIdentifier</key>\n    <string>{id}</string>\n"),
        format!("BUNDLE_ID={id}\n"),
        "    <key>LSApplicationCategoryType</key>\n    <string>public.app-category.business</string>\n".to_owned(),
        "    <key>ITSAppUsesNonExemptEncryption</key>\n    <false/>".to_owned(),
        "    <key>CFBundleSupportedPlatforms</key>\n    <array>\n        <string>MacOSX</string>\n    </array>\n".to_owned(),
        "    <key>CFBundleIconFile</key>\n    <string>rustket</string>\n".to_owned(),
        "    <key>CFBundleIconName</key>\n    <string>AppIcon</string>".to_owned(),
        "    <key>CFBundleVersion</key>\n    <string>$bundle_version</string>\n".to_owned(),
        "        bundle_version=\"$BUILD_NUMBER\"\n".to_owned(),
        "    BUILD_NUMBER=\"${MAS_BUILD_NUMBER:-}\"\n".to_owned(),
        "    [[ \"$VERSION\" =~ ^[0-9]+\\.[0-9]+\\.[0-9]+$ ]] ||\n".to_owned(),
        "    <key>LSMinimumSystemVersion</key>\n    <string>$MACOSX_DEPLOYMENT_TARGET</string>\n".to_owned(),
        "    <key>NSHumanReadableCopyright</key>\n    <string>Copyright © 2026 Sergey Sokolov. MIT License.</string>\n".to_owned(),
        "    <key>NSLocalNetworkUsageDescription</key>\n".to_owned(),
        "STAGE=\"$OUT/macos-mas\"".to_owned(),
    ] {
        assert!(mac.contains(&want), "missing {want}");
    }
    for key in [
        "BuildMachineOSBuild",
        "DTCompiler",
        "DTPlatformBuild",
        "DTPlatformName",
        "DTPlatformVersion",
        "DTSDKBuild",
        "DTSDKName",
        "DTXcode",
        "DTXcodeBuild",
    ] {
        assert!(mac.contains(&format!("    <key>{key}</key>\n")), "{key}");
    }
    // The DT probe runs only when packaging/macos/xcode-probe exists.
    assert!(mac.contains(
        "    if [ ! -d \"$dir\" ]; then\n        echo \"notice: packaging/macos/xcode-probe"
    ));

    // The MAS branch writes no install-kind marker and runs the binary only
    // when it built it.
    let mas = index_of(
        &mac,
        "if [ \"$MAS\" = 1 ]; then\n    dt_values\n",
        "build.sh",
    );
    let dmg = index_of(&mac, "\nelif [ \"$PREBUILT\" = 1 ]; then\n", "build.sh");
    let branch = &mac[mas..dmg];
    assert!(!branch.contains("install_marker"));
    assert!(branch.contains("die \"install-kind marker in an App Store build\""));
    assert_eq!(mac.matches("install_marker \"").count(), 1);
    assert!(branch.contains(
        "    if [ \"$PREBUILT\" != 1 ]; then\n        \"$APP/Contents/MacOS/rustket\" --version"
    ));
    assert!(
        branch.contains("        install -m755 \"$MAS_BINARY\" \"$APP/Contents/MacOS/rustket\"\n")
    );
    assert!(branch.contains("    check_binary \"$APP/Contents/MacOS/rustket\"\n"));
}

#[test]
fn mas_signing_and_gates() {
    let mac = read("packaging/macos/build.sh");
    let sign = &mac[index_of(
        &mac,
        "    ENTITLEMENTS=\"$MACOS/rustket-mas.entitlements\"",
        "build.sh",
    )..];
    let sign = &sign[..index_of(sign, "    echo \"$PKG\"", "build.sh")];
    let order = [
        "    check_profile \"$MAS_PROVISIONING_PROFILE\"\n",
        "    install -m644 \"$MAS_PROVISIONING_PROFILE\" \"$APP/Contents/embedded.provisionprofile\"\n",
        "    xattr -cr \"$APP\"\n",
        "    codesign --force -o runtime --entitlements \"$ENTITLEMENTS\" --sign \"$IDENTITY\" \"$APP\"\n",
        "    codesign --verify --strict --verbose=2 \"$APP\"",
        "    check_entitlements \"$ENTITLEMENTS\"\n",
        "    productbuild --component \"$APP\" /Applications --sign \"$MAS_INSTALLER_IDENTITY\" \"$PKG\"",
        "    pkgutil --check-signature \"$PKG\"",
    ];
    let mut at = 0;
    for step in order {
        let i = index_of(sign, step, "MAS signing");
        assert!(i >= at, "{step} out of order");
        at = i;
    }
    assert_eq!(sign.matches("codesign --force").count(), 1, "one signature");
    assert!(!sign.contains("--deep"));
    assert!(!sign.contains("notarize"));
    // Profile checks.
    for want in [
        "\"com.apple.application-identifier\") != app_id",
        "\"ProvisionedDevices\" in p",
        "if days < 0:",
        "team not in (p.get(\"TeamIdentifier\") or [])",
    ] {
        assert!(mac.contains(want), "{want}");
    }
    assert!(mac.contains("TEAM_ID=\"${APPLE_TEAM_ID:-D6JXBXV9Q5}\"\n"));
    // Static gates on both slices; a failing nm fails the build.
    for want in [
        "    lipo \"$bin\" -verify_arch arm64 x86_64 ||",
        "    for arch in arm64 x86_64; do\n",
        "info=\"$(vtool -arch \"$arch\" -show-build \"$bin\")\" || die",
        "syms=\"$(nm -u -arch \"$arch\" \"$bin\")\" || die",
        "grep -E '^_(CGS|SLS)[A-Z]'",
        "for marker in didDismissAlert api.github.com install-kind SHA256SUMS; do",
        "[ \"$minos\" = \"$MACOSX_DEPLOYMENT_TARGET\" ]",
    ] {
        assert!(mac.contains(want), "{want}");
    }
    // Assets.car next to the icns.
    assert!(mac.contains(
        "xcrun actool --compile \"$APP/Contents/Resources\" --platform macosx --target-device mac \\\n        --app-icon AppIcon --minimum-deployment-target \"$MACOSX_DEPLOYMENT_TARGET\""
    ));
}

#[test]
fn mas_feature_excludes_updater() {
    let manifest: toml::Table = toml::from_str(&read("crates/rustket/Cargo.toml")).unwrap();
    let features = manifest["features"].as_table().unwrap();
    assert_eq!(features["mas"].as_array().map(Vec::len), Some(0));
    assert!(
        features.get("default").is_none(),
        "mas stays off by default"
    );
    let lib = read("crates/rustket/src/lib.rs");
    assert!(
        lib.contains("#[cfg(all(feature = \"mas\", feature = \"self-update\"))]\ncompile_error!(")
    );
    // The App Store build compiles with exactly the mas feature.
    let mac = read("packaging/macos/build.sh");
    assert!(
        mac.contains(
            "*\" self-update \"*) die \"the App Store build must not enable self-update\""
        )
    );
}

#[test]
fn winit_patch() {
    let manifest: toml::Table = toml::from_str(&read("Cargo.toml")).unwrap();
    assert_eq!(
        manifest["patch"]["crates-io"]["winit"]["path"].as_str(),
        Some("vendor/winit")
    );
    let exclude = manifest["workspace"]["exclude"].as_array().unwrap();
    assert!(exclude.iter().any(|e| e.as_str() == Some("vendor/winit")));
    let members = manifest["workspace"]["members"].as_array().unwrap();
    assert!(
        !members
            .iter()
            .any(|m| m.as_str().unwrap().starts_with("vendor/"))
    );

    let vendored: toml::Table = toml::from_str(&read("vendor/winit/Cargo.toml")).unwrap();
    let version = vendored["package"]["version"].as_str().unwrap();
    let lock = read("Cargo.lock");
    let entry = index_of(&lock, "[[package]]\nname = \"winit\"\n", "Cargo.lock");
    let entry = &lock[entry..];
    let entry = &entry[..entry[1..]
        .find("[[package]]")
        .map_or(entry.len(), |i| i + 1)];
    assert!(entry.contains(&format!("version = \"{version}\"\n")));
    assert!(
        !entry.contains("source = "),
        "Cargo.lock uses the path source"
    );

    for file in ["ffi.rs", "window_delegate.rs"] {
        let text = read(&format!("vendor/winit/src/platform_impl/macos/{file}"));
        assert!(!text.contains("fn CGSMainConnectionID"), "{file}");
        assert!(!text.contains("ffi::CGSMainConnectionID"), "{file}");
        assert!(
            !text.contains("ffi::CGSSetWindowBackgroundBlurRadius("),
            "{file}"
        );
        assert!(
            !text.contains("fn CGSSetWindowBackgroundBlurRadius"),
            "{file}"
        );
    }
    assert!(
        read("vendor/winit/src/platform_impl/macos/window_delegate.rs")
            .contains("    pub fn set_blur(&self, _blur: bool) {}\n")
    );
    assert!(read("vendor/winit/LICENSE").contains("Apache License"));
    assert!(read("vendor/winit/README.rustket.md").contains("```diff\n"));
}

#[test]
fn cosmic_text_patch() {
    let manifest: toml::Table = toml::from_str(&read("Cargo.toml")).unwrap();
    assert_eq!(
        manifest["patch"]["crates-io"]["cosmic-text"]["path"].as_str(),
        Some("vendor/cosmic-text")
    );
    let exclude = manifest["workspace"]["exclude"].as_array().unwrap();
    assert!(
        exclude
            .iter()
            .any(|e| e.as_str() == Some("vendor/cosmic-text"))
    );

    let vendored: toml::Table = toml::from_str(&read("vendor/cosmic-text/Cargo.toml")).unwrap();
    let version = vendored["package"]["version"].as_str().unwrap();
    // One version in the whole program, and that is the copy.
    let lock: toml::Table = toml::from_str(&read("Cargo.lock")).unwrap();
    let entries: Vec<_> = lock["package"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"].as_str() == Some("cosmic-text"))
        .collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["version"].as_str(), Some(version));
    assert!(
        entries[0].get("source").is_none(),
        "Cargo.lock uses the path source"
    );

    assert!(read("vendor/cosmic-text/LICENSE-APACHE").contains("Apache License"));
    assert!(read("vendor/cosmic-text/LICENSE-MIT").contains("System76"));
    let readme = read("vendor/cosmic-text/README.rustket.md");
    assert!(readme.contains(&format!("cosmic-text {version}")));
    assert!(readme.contains("```diff\n"));
    // Changed files say so, as their licence asks, and the README has each.
    for file in [
        "src/shape.rs",
        "src/font/system.rs",
        "src/font/fallback/mod.rs",
        "src/edit/editor.rs",
        "src/buffer.rs",
    ] {
        assert!(
            read(&format!("vendor/cosmic-text/{file}")).contains("Rustket patch"),
            "{file}"
        );
        assert!(
            readme.contains(&format!("+++ vendor/cosmic-text/{file}\n")),
            "{file}"
        );
    }
}

/// The asset catalog icon set renders the same squircle tile as the icns
/// (examples/gen_icons.rs `--appiconset`).
#[test]
fn app_icon_set() {
    let dir = "packaging/macos/AppIcon.appiconset";
    let json: serde_json::Value =
        serde_json::from_str(&read(&format!("{dir}/Contents.json"))).unwrap();
    let images = json["images"].as_array().unwrap();
    let mut pixels = Vec::new();
    for image in images {
        assert_eq!(image["idiom"], "mac");
        let size = image["size"].as_str().unwrap();
        let points: u32 = size.split_once('x').unwrap().0.parse().unwrap();
        let scale: u32 = image["scale"]
            .as_str()
            .unwrap()
            .trim_end_matches('x')
            .parse()
            .unwrap();
        let file = image["filename"].as_str().unwrap();
        let data = bytes(&format!("{dir}/{file}"));
        let info = png::Decoder::new(std::io::Cursor::new(&data))
            .read_info()
            .unwrap();
        let px = points * scale;
        assert_eq!((info.info().width, info.info().height), (px, px), "{file}");
        pixels.push((px, data));
    }
    let mut points: Vec<String> = images
        .iter()
        .map(|i| {
            format!(
                "{}@{}",
                i["size"].as_str().unwrap(),
                i["scale"].as_str().unwrap()
            )
        })
        .collect();
    points.sort();
    assert_eq!(
        points,
        [
            "128x128@1x",
            "128x128@2x",
            "16x16@1x",
            "16x16@2x",
            "256x256@1x",
            "256x256@2x",
            "32x32@1x",
            "32x32@2x",
            "512x512@1x",
            "512x512@2x",
        ]
    );
    // Every PNG the icns has is byte-identical to the catalog's (ic10 is 1024).
    let icns = bytes("crates/rustket/assets/icons/rustket.icns");
    let len = |at: usize| u32::from_be_bytes(icns[at..at + 4].try_into().unwrap()) as usize;
    let mut at = 8;
    let mut compared = 0;
    while at < icns.len() {
        let element = &icns[at + 8..at + len(at + 4)];
        let info = png::Decoder::new(std::io::Cursor::new(element))
            .read_info()
            .unwrap();
        let px = info.info().width;
        let (_, data) = pixels.iter().find(|(p, _)| *p == px).unwrap();
        assert!(data == element, "{px} px differs from the icns");
        compared += 1;
        at += len(at + 4);
    }
    assert_eq!(compared, 8);
    assert!(read("packaging/macos/build.sh").contains("cp -R \"$MACOS/AppIcon.appiconset\""));
}

/// The iOS app's icon (examples/gen_icons.rs `--ios`): one opaque square that
/// iOS cuts itself, with the Mac tile's gradient and its bubble's share.
#[test]
fn ios_app_icon() {
    let dir = "mobile/ios/Rustket/Assets.xcassets/AppIcon.appiconset";
    let json: serde_json::Value =
        serde_json::from_str(&read(&format!("{dir}/Contents.json"))).unwrap();
    let images = json["images"].as_array().unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0]["idiom"], "universal");
    assert_eq!(images[0]["platform"], "ios");
    assert_eq!(images[0]["size"], "1024x1024");
    let file = images[0]["filename"].as_str().unwrap();
    let data = bytes(&format!("{dir}/{file}"));
    let mut reader = png::Decoder::new(std::io::Cursor::new(&data))
        .read_info()
        .unwrap();
    let info = reader.info();
    assert_eq!((info.width, info.height), (1024, 1024));
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    assert_eq!(info.color_type, png::ColorType::Rgb, "no alpha channel");
    assert!(info.trns.is_none(), "no transparent colour");
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut buf).unwrap();
    let pixel = |x: usize, y: usize| <[u8; 3]>::try_from(&buf[(y * 1024 + x) * 3..][..3]).unwrap();
    for (x, y, want) in [
        (0, 0, [0x3D, 0x8B, 0xFF]),
        (1023, 0, [0x3D, 0x8B, 0xFF]),
        (0, 1023, [0x0B, 0x4F, 0xC7]),
        (1023, 1023, [0x0B, 0x4F, 0xC7]),
    ] {
        let got = pixel(x, y);
        assert!(
            got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1),
            "corner {x},{y}: {got:02X?}, the gradient has {want:02X?}"
        );
    }
    // The bubble: 671 units wide in the middle, 176.5 from either side.
    let white: Vec<usize> = (0..1024 * 1024)
        .filter(|i| buf[i * 3..][..3] == [255; 3])
        .map(|i| i % 1024)
        .collect();
    let (left, right) = (white.iter().min().unwrap(), white.iter().max().unwrap());
    assert!((176..=178).contains(left), "{left}");
    assert!((845..=847).contains(right), "{right}");
}

/// The values of `key` in a workflow, one per line that has it.
fn values<'a>(workflow: &'a str, key: &str) -> Vec<&'a str> {
    workflow
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix(key)?.strip_prefix(": "))
        .collect()
}

/// The iPhone app's way to TestFlight (docs/mobile.md, Releasing for iOS):
/// the guarantees of app-store.yml for ios-release.yml.
#[test]
fn ios_release_workflow() {
    let wf = read(".github/workflows/ios-release.yml");
    let code = without_comments(&wf);
    assert!(wf.contains("\npermissions:\n  contents: read\n\n"));
    assert!(wf.contains("\n    tags: ['ios-v*']\n    branches: ['ios-release-dry-run']\n"));
    assert!(wf.contains("\n  group: ios-release-${{ github.ref }}\n  cancel-in-progress: false\n"));
    assert!(wf.contains("\n  DEVELOPER_DIR: /Applications/Xcode_26.6.app/Contents/Developer\n"));
    assert_eq!(wf.matches("GITHUB_RUN_NUMBER + 10#$offset").count(), 2);
    // The desktop updater reads releases/latest.
    for banned in [
        "gh release",
        "contents: write",
        "pull_request",
        "continue-on-error",
    ] {
        assert!(!code.contains(banned), "{banned}");
    }

    let build = job(&wf, "ios-build", Some("ios-upload"));
    let upload = job(&wf, "ios-upload", None);
    for (name, text) in [("ios-build", &build), ("ios-upload", &upload)] {
        assert!(text.contains("\n    runs-on: macos-26\n"), "{name} runs-on");
        assert!(text.contains("persist-credentials: false"), "{name}");
        assert!(
            text.contains("run: packaging/ios/check-app.sh \"$APP\"\n")
                || text.contains("\n          packaging/ios/check-app.sh \"$APP\"\n"),
            "{name} checks the app"
        );
    }

    // The build job runs the code of others and gets no secrets.
    for banned in ["secrets.", "environment:", "secrets:"] {
        assert!(!build.contains(banned), "ios-build contains {banned}");
    }
    assert!(build.contains("RUSTKET_IOS_SLICES: device\n"));
    assert!(build.contains("RUSTKET_CARGO_FLAGS: --locked\n"));
    assert!(!build.contains("RUSTKET_MOBILE_PROFILE"), "what ships");
    assert!(build.contains("CODE_SIGNING_ALLOWED=NO"));
    assert!(build.contains("CURRENT_PROJECT_VERSION=\"$IOS_BUILD_RUN.$GITHUB_RUN_ATTEMPT\""));
    assert!(build.contains("run: packaging/ios/sign.sh --rehearse \"$APP\"\n"));
    assert!(build.contains("^ios-v([0-9]+\\.[0-9]+\\.[0-9]+)-([1-9][0-9]?)$"));

    // The signing job runs none of the app's code and builds nothing.
    for banned in [
        "cargo",
        "rustup",
        "xcodegen",
        "build-rust.sh",
        "walks.sh",
        "--deep",
        "xcodebuild -project",
        " archive\n",
    ] {
        assert!(!upload.contains(banned), "ios-upload contains {banned}");
    }
    assert_eq!(
        upload.matches("xcodebuild").count(),
        upload.matches("xcodebuild -version").count()
    );
    assert!(upload.contains("\n    environment: app-store\n"));
    assert!(upload.contains("\n    needs: [ios-build]\n"));
    let (head, _) = upload.split_once("\n    steps:\n").unwrap();
    assert!(
        !head.contains("secrets."),
        "only the steps that need one get a secret"
    );
    assert!(upload.contains(
        "\n    if: startsWith(github.ref, 'refs/tags/ios-v') || github.ref == 'refs/heads/ios-release-dry-run'\n"
    ));
    // The archive is looked through before anything reads the app, and that
    // before the first secret that signs.
    let unpack = index_of(&upload, "ios_app.py unpack \"$tar\"", "ios-upload");
    let check = index_of(&upload, "packaging/ios/check-app.sh \"$APP\"", "ios-upload");
    let keychain = index_of(&upload, "security create-keychain", "ios-upload");
    let sign = index_of(
        &upload,
        "packaging/ios/sign.sh \"$APP\" \"$IPA\"",
        "ios-upload",
    );
    assert!(unpack < check && check < keychain && keychain < sign);
    let clean = &upload[upload.rfind("- name:").unwrap()..];
    assert!(clean.contains("if: always()"));
    for left in [
        "delete-keychain \"$SIGNING_KEYCHAIN\"",
        "rm -rf \"$API_PRIVATE_KEYS_DIR\"",
        "\"$PROFILE_PATH\"",
        "rustket-ios.p12",
    ] {
        assert!(clean.contains(left), "{left} is removed");
    }

    // Upload only from ios-v* tags, or on request from the dry-run branch.
    assert!(upload.contains(
        "      UPLOAD: ${{ startsWith(github.ref, 'refs/tags/ios-v') || (github.event_name == 'workflow_dispatch' && github.ref == 'refs/heads/ios-release-dry-run' && inputs.upload) }}\n"
    ));
    assert!(upload.contains(
        "- name: Upload to App Store Connect\n        if: steps.signing.outputs.sign == 'true' && env.UPLOAD == 'true'\n"
    ));
    for step in [
        "Sign and pack",
        "API key",
        "Validate with App Store Connect",
    ] {
        assert!(
            upload.contains(&format!(
                "- name: {step}\n        if: steps.signing.outputs.sign == 'true'\n"
            )),
            "{step}"
        );
    }
    for (command, count) in [
        ("xcrun altool --upload-package \"$IPA\" --platform ios ", 1),
        ("--upload-package", 1),
        ("xcrun altool --validate-app \"$IPA\" --platform ios ", 1),
        ("--apple-id \"$MAS_APPLE_ID\"", 2),
        ("--bundle-version \"$IOS_BUILD_NUMBER\"", 2),
        (
            "python3 -I packaging/macos/altool_result.py \"$log\" \"$code\"",
            2,
        ),
        ("--output-format normal", 2),
        ("--output-format", 2),
        ("--upload-app", 0),
        ("--auth-string", 0),
    ] {
        assert_eq!(code.matches(command).count(), count, "{command}");
    }

    // Actions are pinned as in the release workflow, XcodeGen as in ios.yml.
    let release = read(".github/workflows/release.yml");
    for line in wf.lines().filter(|l| l.contains("uses: ")) {
        let action = line.split("uses:").nth(1).unwrap().trim();
        let sha = action.split('@').nth(1).unwrap().split(' ').next().unwrap();
        assert_eq!(sha.len(), 40, "{action} is pinned to a commit");
        assert!(release.contains(action), "{action} as in release.yml");
    }
    let ios = read(".github/workflows/ios.yml");
    for key in [
        "XCODEGEN_VERSION",
        "XCODEGEN_URL",
        "XCODEGEN_SHA256",
        "DEVELOPER_DIR",
    ] {
        assert_eq!(values(&wf, key), values(&ios, key), "{key}");
        assert_eq!(values(&wf, key).len(), 1, "{key}");
    }

    // An ios-v* tag starts nothing else.
    let mut files = Vec::new();
    files_under(".github/workflows", &mut files);
    for file in files {
        let started = starts_for_tag(&without_comments(&read(&file)), "ios-v0.7.0-1");
        assert_eq!(
            started,
            Ok(file.ends_with("/ios-release.yml")),
            "{file}: a push needs a filter of the form `tags: ['…']` or `branches: ['…']`"
        );
    }
    for (on, started) in [
        ("  push:\n    branches: ['**']\n    paths:\n", Ok(false)),
        ("  push:\n    tags: ['v*', 'ios-*']\n", Ok(true)),
        ("  push:\n    tags: ['v*']\n", Ok(false)),
        ("  workflow_dispatch:\n", Ok(false)),
        ("  push:\n    paths:\n", Err(())),
        ("  push:\n  workflow_dispatch:\n", Err(())),
        ("  push:\n    tags:\n      - 'ios-v*'\n", Err(())),
        ("  push:\n    tags-ignore: ['v*']\n", Err(())),
        ("  push: {}\n", Err(())),
    ] {
        let text = format!("name: X\non:\n{on}\njobs:\n");
        assert_eq!(starts_for_tag(&text, "ios-v0.7.0-1"), started, "{on}");
    }
    assert_eq!(starts_for_tag("on: [push]\njobs:\n", "x"), Err(()));
}

/// Whether a push of `tag` starts the workflow `code` (without comments).
/// An error for a `push` with no filter, which starts for every tag, and for
/// a filter in a form this does not read.
fn starts_for_tag(code: &str, tag: &str) -> Result<bool, ()> {
    let (_, on) = code.split_once("on:\n").ok_or(())?;
    let on = on
        .lines()
        .take_while(|l| l.is_empty() || l.starts_with(' '));
    let mut push = on.skip_while(|l| !l.starts_with("  push:"));
    match push.next() {
        None => return Ok(false),
        Some("  push:") => {}
        Some(_) => return Err(()),
    }
    let filters: Vec<(&str, &str)> = push
        .take_while(|l| l.starts_with("    "))
        .filter_map(|l| l.trim_end().strip_prefix("    ")?.split_once(':'))
        .filter(|(key, _)| key.starts_with("tags") || key.starts_with("branches"))
        .collect();
    if filters.is_empty() {
        return Err(());
    }
    let mut started = false;
    for (key, value) in filters {
        if !matches!(key, "tags" | "branches") || !value.starts_with(" ['") {
            return Err(());
        }
        started |= key == "tags"
            && value
                .split('\'')
                .skip(1)
                .step_by(2)
                .any(|p| tag.starts_with(p.split('*').next().unwrap()));
    }
    Ok(started)
}

/// The script of the step `name` in the text of a job.
#[cfg(unix)]
fn step_script(job: &str, name: &str) -> String {
    let step = &job[index_of(job, &format!("- name: {name}\n"), name)..];
    let step = &step[..step[1..].find("\n      - ").map_or(step.len(), |n| n + 2)];
    let (_, script) = step.split_once("        run: |\n").expect(name);
    script
        .lines()
        .map(|l| format!("{}\n", l.strip_prefix("          ").unwrap_or(l)))
        .collect()
}

/// Runs a step's script as GitHub does where a step names no shell, with
/// `bash -e`. Its output goes to a file, which a process left behind cannot
/// keep open for the caller.
#[cfg(unix)]
fn run_step(script: &str, dir: &Path, env: &[(&str, &str)]) -> (bool, String) {
    let file = dir.join("step.sh");
    std::fs::write(&file, script).unwrap();
    let said = std::fs::File::create(dir.join("said")).unwrap();
    let status = std::process::Command::new("bash")
        .arg("-e")
        .arg(&file)
        .current_dir(root())
        .env("RUNNER_TEMP", dir)
        .env("GITHUB_ENV", dir.join("env"))
        .env("GITHUB_OUTPUT", dir.join("output"))
        .envs(env.iter().copied())
        .stdout(said.try_clone().unwrap())
        .stderr(said)
        .status()
        .unwrap();
    let said = std::fs::read_to_string(dir.join("said")).unwrap();
    (status.success(), said)
}

/// The version and the signing policy of ios-release.yml, run.
#[cfg(unix)]
#[test]
fn ios_release_refusals() {
    let wf = read(".github/workflows/ios-release.yml");
    let dir = tempfile::tempdir().unwrap();
    let version = env!("CARGO_PKG_VERSION");
    let script = step_script(
        &job(&wf, "ios-build", Some("ios-upload")),
        "Version and build number",
    );
    for (tag, good) in [
        (format!("ios-v{version}-1"), true),
        (format!("ios-v{version}-99"), true),
        (format!("ios-v{version}-0"), false),
        (format!("ios-v{version}-01"), false),
        (format!("ios-v{version}-100"), false),
        (format!("ios-v{version}"), false),
        (format!("ios-v1{version}-1"), false),
    ] {
        let env = [
            ("REF_TYPE", "tag"),
            ("TAG", tag.as_str()),
            ("IOS_BUILD_OFFSET", ""),
            ("GITHUB_RUN_NUMBER", "7"),
        ];
        let (ok, said) = run_step(&script, dir.path(), &env);
        assert_eq!(ok, good, "{tag}: {said}");
    }

    let script = step_script(&job(&wf, "ios-upload", None), "Signing policy");
    let names = [
        "MAS_CERTIFICATES_P12",
        "MAS_CERTIFICATES_PASSWORD",
        "IOS_PROFILE_B64",
        "APPLE_API_KEY_P8",
        "APPLE_API_KEY_ID",
        "APPLE_API_ISSUER_ID",
        "APPLE_TEAM_ID",
        "MAS_APPLE_ID",
    ];
    // `missing`: one that is empty, or none.
    for missing in names.iter().map(Some).chain([None]) {
        for upload in ["true", "false"] {
            let mut env: Vec<(&str, &str)> = names
                .iter()
                .map(|n| (*n, if Some(n) == missing { "" } else { "x" }))
                .collect();
            env.push(("UPLOAD", upload));
            let output = dir.path().join("output");
            let _ = std::fs::remove_file(&output);
            let (ok, said) = run_step(&script, dir.path(), &env);
            assert_eq!(
                ok,
                missing.is_none() || upload == "false",
                "{missing:?}, upload {upload}: {said}"
            );
            assert_eq!(
                read_lines(&output).contains(&"sign=true".to_owned()),
                missing.is_none(),
                "{missing:?}"
            );
        }
    }
}

#[cfg(unix)]
fn read_lines(file: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(file).unwrap();
    text.lines().map(str::to_owned).collect()
}

/// The altool steps of both store workflows, run over a stand-in for xcrun:
/// a refusal shows its reason, a hang is tried once more, and a complete
/// upload never.
#[cfg(unix)]
#[test]
fn altool_steps() {
    use std::os::unix::fs::PermissionsExt;
    if !have("python3", "-V") {
        eprintln!("python3 not found; skipped");
        return;
    }
    let done = "UPLOAD SUCCEEDED with no errors, 1 warning\nDelivery UUID: 01234567-89ab-cdef-0123-456789abcdef\n";
    let done = format!("printf '{}'\n", done.replace('\n', "\\n"));
    let refused = "echo 'ERROR: [altool] Validation failed (409) Invalid Provisioning Profile.'\n";
    // The stand-in for `sleep` waits for this file and lets the watchdog go off.
    let hang = "touch \"$RUNNER_TEMP/hangs\"\nexec /bin/sleep 60\n";
    let validate = "Validate with App Store Connect";
    let upload = "Upload to App Store Connect";
    // What altool does at each attempt, whether the step succeeds, and what it says.
    let cases: Vec<(&str, Vec<String>, bool, &str)> = vec![
        (
            validate,
            vec!["echo 'VERIFY SUCCEEDED'\n".into()],
            true,
            "VERIFY",
        ),
        (validate, vec![format!("{refused}exit 1\n")], false, "(409)"),
        (upload, vec![done.clone()], true, "UPLOAD SUCCEEDED"),
        (upload, vec![format!("{refused}exit 1\n")], false, "(409)"),
        (upload, vec![refused.into()], false, "(409)"),
        (
            upload,
            vec![hang.into(), done.clone()],
            true,
            "retrying once",
        ),
        (
            upload,
            vec![hang.into(), hang.into()],
            false,
            "altool exited with 143",
        ),
        (
            upload,
            vec!["echo 'WILL RETRY PART 1.'\nexit 1\n".into(), done.clone()],
            true,
            "retrying once",
        ),
        (
            upload,
            vec![format!("{done}kill -ABRT $$\n")],
            true,
            "::warning::altool crashed",
        ),
        (
            upload,
            vec![format!("{done}{hang}")],
            true,
            "::warning::altool crashed",
        ),
        (
            upload,
            vec![format!("{done}exit 1\n")],
            false,
            "altool exited with 1",
        ),
        (
            upload,
            vec!["echo 'Uploading.'\n".into()],
            false,
            "did not confirm",
        ),
    ];
    let mac = read(".github/workflows/app-store.yml");
    let phone = read(".github/workflows/ios-release.yml");
    for (name, job) in [
        (
            "mas-upload",
            job(&mac, "mas-upload", Some("mas-sandbox-test")),
        ),
        ("ios-upload", job(&phone, "ios-upload", None)),
    ] {
        for (step, attempts, good, says) in &cases {
            let dir = tempfile::tempdir().unwrap();
            let program = |name: &str, text: &str| {
                let file = dir.path().join(name);
                std::fs::write(&file, format!("#!/bin/bash\n{text}")).unwrap();
                std::fs::set_permissions(&file, PermissionsExt::from_mode(0o755)).unwrap();
            };
            program(
                "xcrun",
                "echo run >>\"$RUNNER_TEMP/runs\"\nn=$(($(wc -l <\"$RUNNER_TEMP/runs\")))\n. \"$RUNNER_TEMP/attempt-$n\"\n",
            );
            // Ends with the folder when no attempt hangs.
            program(
                "sleep",
                "until rm \"$RUNNER_TEMP/hangs\" 2>/dev/null; do\n  [ -d \"$RUNNER_TEMP\" ] || exit 1\n  /bin/sleep 0.05\ndone\n",
            );
            for (n, does) in attempts.iter().enumerate() {
                std::fs::write(dir.path().join(format!("attempt-{}", n + 1)), does).unwrap();
            }
            let path = format!(
                "{}:{}",
                dir.path().display(),
                std::env::var("PATH").unwrap()
            );
            let env = [
                ("PATH", path.as_str()),
                ("IPA", "Rustket.ipa"),
                ("VERSION", "1.2.3"),
                ("MAS_APPLE_ID", "1"),
                ("MAS_BUILD_NUMBER", "7.1"),
                ("IOS_BUILD_NUMBER", "7.1"),
                ("APPLE_API_KEY_ID", "key"),
                ("APPLE_API_ISSUER_ID", "issuer"),
            ];
            let (ok, said) = run_step(&step_script(&job, step), dir.path(), &env);
            let case = format!("{name}, {step}, {attempts:?}:\n{said}");
            assert_eq!(ok, *good, "{case}");
            assert!(said.contains(says), "{case}");
            assert_eq!(said.contains("::error::"), !good, "{case}");
            assert_eq!(
                read_lines(&dir.path().join("runs")).len(),
                attempts.len(),
                "{case}"
            );
            if name == "ios-upload" && step == &upload && *good {
                assert_eq!(
                    read_lines(&dir.path().join("env")),
                    ["DELIVERY=01234567-89ab-cdef-0123-456789abcdef"],
                    "{case}"
                );
            }
        }
    }
}

/// What the release takes from the app's own files.
#[test]
fn ios_release_app_files() {
    let project = read("mobile/ios/project.yml");
    let target = |name: &str, next: &str| {
        let start = index_of(&project, &format!("\n  {name}:\n"), name);
        project[start..index_of(&project, &format!("\n  {next}:\n"), next)].to_owned()
    };
    let core = target("RustketCore", "RustketKit");
    let kit = target("RustketKit", "Rustket");
    let app = target("Rustket", "RustketKitTests");
    // Every bundle with code has the one privacy manifest.
    let manifest = "- path: Rustket/PrivacyInfo.xcprivacy\n        buildPhase: resources\n";
    assert!(core.contains(manifest) && kit.contains(manifest));
    assert!(app.contains("    sources:\n      - path: Rustket\n"));
    assert!(app.contains(
        "- path: build/notices\n        type: group\n        optional: true\n        buildPhase: resources\n"
    ));
    assert!(
        read("mobile/ios/build-rust.sh").contains("-o \"$build/notices/THIRD-PARTY-NOTICES.txt\"")
    );
    let script = read("packaging/ios/ios_app.py");
    let least = values(&project, "iOS")[0].trim_matches('"').to_owned();
    assert!(script.contains(&format!("\nMIN_IOS = \"{least}\"\n")));
    assert!(
        read("mobile/ios/build-rust.sh").contains(&format!("IPHONEOS_DEPLOYMENT_TARGET={least}\n"))
    );
}

/// The tests of packaging/ios (test_ios_app.py): the decisions about the
/// profile, the entitlements and the app, and sign.sh over stand-ins.
#[cfg(unix)]
#[test]
fn ios_release_scripts() {
    if !have("python3", "-V") {
        eprintln!("python3 not found; skipped");
        return;
    }
    let out = std::process::Command::new("python3")
        .args(["-I", "-B", "-m", "unittest", "discover", "-b", "-s"])
        .arg(root().join("packaging/ios"))
        .args(["-p", "test_ios_app.py"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert!(!said.contains("Ran 0 tests"), "{said}");
}

/// packaging/macos/altool_result.py fails on errors whatever the exit code.
#[cfg(unix)]
#[test]
fn altool_result_script() {
    if std::process::Command::new("python3")
        .arg("-V")
        .output()
        .is_err()
    {
        eprintln!("python3 not found; skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let judge = |log: &str, code: i32, flag: &[&str]| {
        let file = dir.path().join("log");
        std::fs::write(&file, log).unwrap();
        std::process::Command::new("python3")
            .arg("-I")
            .arg(root().join("packaging/macos/altool_result.py"))
            .arg(&file)
            .arg(code.to_string())
            .args(flag)
            .output()
            .unwrap()
            .status
            .success()
    };
    let run = |log: &str, code: i32| judge(log, code, &[]);
    let ok = r#"{"tool-version":"26.0","os-version":"26.1","success-message":"No errors validating archive"}"#;
    assert!(run(ok, 0));
    assert!(run("2026-11-25 No errors uploading. 0 errors.\n", 0));
    assert!(!run(ok, 1));
    assert!(!run("", 0));
    assert!(!run("ERROR: [ContentDelivery.Uploader] failed\n", 0));
    assert!(!run("*** Error: Validation failed (409)\n", 0));
    // Errors behind a log prefix, and JSON after other braces.
    assert!(!run(
        "2026-11-25 10:00:00.000 altool[123:456] *** Error: Error uploading 'Rustket.pkg'.\n",
        0
    ));
    assert!(!run(
        "2026-11-25 10:00:00.000 ERROR: [ContentDelivery.Uploader.0x1] failed\n",
        0
    ));
    assert!(!run(
        "2026-11-25 10:00:00.000 altool[1:2] ERROR ITMS-90296: \"App sandbox not enabled.\"\n",
        0
    ));
    assert!(!run(
        r#"{"product-errors":[{"code":-19208,"message":"Invalid Provisioning Profile"}]}"#,
        0
    ));
    assert!(!run(
        "note {not json}\n{\"product-errors\":[{\"code\":409}]}\n",
        0
    ));
    assert!(run(&format!("note {{not json}}\n{ok}\n"), 0));

    // An upload needs altool's word that it is complete.
    let upload = |log: &str, code: i32| judge(log, code, &["--upload"]);
    let failed = "UPLOAD FAILED with 1 error\nFailed to upload package.\n";
    assert!(!run(failed, 0));
    assert!(!upload(failed, 0));
    assert!(!upload(
        r#"{"os-version":"Version 26.7.3 (Build 25G342)","tool-version":"26.40.1 (174001)"}"#,
        0
    ));
    // As the Mac's uploads print it, with JSON and without.
    let done = "2026-12-29 21:38:58.323  INFO: [ContentDelivery.Uploader.BAD051A00] \n==========================================\nUPLOAD SUCCEEDED with no errors\nDelivery UUID: 01234567-89ab-cdef-0123-456789abcdef\nTransferred 51017025 bytes in 1.311 seconds (38.9MB/s, 311.387Mbps)\n==========================================\n";
    assert!(upload(done, 0));
    assert!(!upload(&done.replace("SUCCEEDED", "STARTED"), 0));
    assert!(!upload(&done.replace("01234567-89ab", ""), 0));
    // A crash after it is no failure; an exit code of altool's own is, and an error line.
    assert!(upload(done, 134));
    assert!(!run(done, 134));
    assert!(!upload(done, 1));
    assert!(!upload(&format!("{done}ERROR: [altool] failed\n"), 134));
    assert!(!judge(done, 0, &["--other"]));
}

#[test]
fn iced_patches() {
    let manifest: toml::Table = toml::from_str(&read("Cargo.toml")).unwrap();
    let exclude = manifest["workspace"]["exclude"].as_array().unwrap();
    let lock: toml::Table = toml::from_str(&read("Cargo.lock")).unwrap();
    for (name, files) in [
        (
            "iced_tiny_skia",
            &[
                "src/engine.rs",
                "src/layer.rs",
                "src/lib.rs",
                "src/primitive.rs",
                "src/raster.rs",
                "src/text.rs",
                "src/vector.rs",
                "src/window/compositor.rs",
            ][..],
        ),
        (
            "iced_graphics",
            &[
                "src/damage.rs",
                "src/text.rs",
                "src/text/editor.rs",
                "src/text/paragraph.rs",
            ][..],
        ),
    ] {
        let dir = format!("vendor/{name}");
        assert_eq!(
            manifest["patch"]["crates-io"][name]["path"].as_str(),
            Some(dir.as_str())
        );
        assert!(exclude.iter().any(|e| e.as_str() == Some(&dir)), "{name}");

        let vendored: toml::Table = toml::from_str(&read(&format!("{dir}/Cargo.toml"))).unwrap();
        let version = vendored["package"]["version"].as_str().unwrap();
        // One version in the whole program, and that is the copy.
        let entries: Vec<_> = lock["package"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["name"].as_str() == Some(name))
            .collect();
        assert_eq!(entries.len(), 1, "{name}");
        assert_eq!(entries[0]["version"].as_str(), Some(version));
        assert!(
            entries[0].get("source").is_none(),
            "Cargo.lock uses the path source of {name}"
        );

        assert!(read(&format!("{dir}/LICENSE")).contains("Héctor Ramón"));
        let readme = read(&format!("{dir}/README.rustket.md"));
        assert!(readme.contains(&format!("{name} {version}")));
        assert!(readme.contains("```diff\n"));
        for file in files {
            assert!(
                read(&format!("{dir}/{file}")).contains("Rustket patch"),
                "{dir}/{file}"
            );
            assert!(
                readme.contains(&format!("+++ {dir}/{file}\n")),
                "{dir}/{file}"
            );
        }
        assert_eq!(readme.matches("\n+++ vendor/").count(), files.len());
    }
}
