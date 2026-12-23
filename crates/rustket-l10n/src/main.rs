//! Writes the mobile apps' generated string files into the repository.

use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
rustket-l10n: generates the mobile apps' strings from the desktop's locale files.

Run it from the repository root after changing crates/rustket/locales/*.yml,
mobile/locales/*.yml or mobile/locales/allowlist.txt, and commit what it writes:

    cargo run -p rustket-l10n

It reads the desktop's locale files, the mobile-only ones and the allowlist, and
writes, for Android, mobile/android/app/src/main/res/values*/l10n.xml and the
Kotlin table L10nTable.kt; for iOS, mobile/ios/Strings/<language>.json, the
Swift table mobile/ios/RustketKit/Strings/L10n.swift, the plural rules' cases
mobile/ios/RustketKitTests/Generated/plural-cases.json and the texts iOS itself looks
up for a notification, mobile/ios/Rustket/Localizable/*.lproj/Localizable.strings. A key mobile.ios.X is
the iPhone's wording of mobile.X: iOS shows it under mobile.X, Android never.

It fails with the key's name when a key lacks a language, its placeholders
differ between languages, a plural group lacks a variant or %{count}, two keys
share a resource name (or take one the app defines by hand), a mobile.ios.X has
no mobile.X or differs from it in its placeholders or in being plural, or the
allowlist names a key that does not exist. Languages of the desktop's files
other than en, ru, es, th and zh are left out, with a note.

Options:
    --check        write nothing; fail if a generated file is not up to date
    --root <dir>   the repository root (default: the one this tool was built in)
    -h, --help     this text
";

fn main() -> ExitCode {
    let mut check = false;
    let mut root = rustket_l10n::repo_root();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--root" => match args.next() {
                Some(dir) => root = PathBuf::from(dir),
                None => return usage("--root needs a directory"),
            },
            "-h" | "--help" => {
                print!("{HELP}");
                return ExitCode::SUCCESS;
            }
            other => return usage(&format!("unknown argument {other}")),
        }
    }
    let generated =
        rustket_l10n::load(&root).and_then(|c| rustket_l10n::files(&c, &root).map(|f| (c, f)));
    let (catalog, files) = match generated {
        Ok(generated) => generated,
        Err(e) => {
            eprintln!("rustket-l10n: {e}");
            return ExitCode::FAILURE;
        }
    };
    for lang in &catalog.ignored_languages {
        eprintln!("rustket-l10n: note: the desktop's {lang} texts are not generated");
    }
    let mut stale = Vec::new();
    for (rel, content) in files {
        let path = root.join(&rel);
        let current = std::fs::read_to_string(&path).ok();
        if current.as_deref().map(|c| c.replace("\r\n", "\n")) == Some(content.clone()) {
            continue;
        }
        if check {
            stale.push(rel);
            continue;
        }
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, content));
        if let Err(e) = written {
            eprintln!("rustket-l10n: {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
        println!("wrote {rel}");
    }
    if !stale.is_empty() {
        for rel in stale {
            eprintln!("rustket-l10n: {rel} is not up to date");
        }
        eprintln!(
            "regenerate from the repository root: {}",
            rustket_l10n::REGENERATE
        );
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn usage(reason: &str) -> ExitCode {
    eprintln!("rustket-l10n: {reason}\n\n{HELP}");
    ExitCode::from(2)
}
