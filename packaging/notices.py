#!/usr/bin/env python3
"""Writes the third-party notices for the rustket binary to stdout.

Every crate compiled into the binary (normal dependencies of `rustket`, from
`cargo tree`) with its license expression and the full text of each license,
copyright and notice file the crate ships (located through `cargo metadata`).
Identical texts are printed once with the list of crates they cover. Bundled
non-crate assets (fonts, icon font, data tables) come from packaging/licenses
and the font directory, and so does the notice of the Rust standard library,
which every build links; the MIT and Apache-2.0 texts it refers to end the
output.

    python3 -I packaging/notices.py > THIRD-PARTY-NOTICES
    python -I packaging/notices.py x86_64-pc-windows-msvc -o THIRD-PARTY-NOTICES.txt

The optional arguments are the target triples of the binary (default: the
host; a universal macOS binary passes both), so Windows and macOS packages
list the crates compiled for them. The output is
UTF-8 with LF line ends on every platform; `-o` avoids shell redirection,
which re-encodes text in Windows PowerShell.

With --android it describes the Android app instead (mobile/android/build-rust.sh
writes it into the APK's assets): the crates linked into librustket_ffi.so
(package rustket-ffi, without what only procedural macros use) for the given
Android target triples, the Rust standard library and the other bundled entries
of ANDROID_ASSETS, and the Android libraries from
mobile/android/notices/libraries.txt. Its license texts come from
packaging/licenses only, never from the build machine; a license id without a
text there ends the run, naming what needs it (a crate that ships no license
file, a row or an entry).

With --ios it describes the iPhone app (mobile/ios/build-rust.sh writes it, project.yml
puts it into the app): the crates linked into the framework RustketCore for the given target
triple and the entries of IOS_ASSETS, in the form of the Android app's and with its rules for
license texts. The app has no libraries besides.

    python3 -I packaging/notices.py --ios aarch64-apple-ios -o THIRD-PARTY-NOTICES.txt

`-o` writes a temporary file beside the output and replaces the output only
when everything was written: a failed run leaves neither.

    python3 -I packaging/notices.py --android aarch64-linux-android -o NOTICES.txt

With --gateway it describes the push gateway's binary (package
rustket-push-gateway, without what only procedural macros use; the release
workflow .github/workflows/push-gateway.yml puts it into the archives and the
image): its crates for the given target triples, the Rust standard library and,
for a musl target, musl libc, which such a build links statically.

    python3 -I packaging/notices.py --gateway x86_64-unknown-linux-musl -o THIRD-PARTY-NOTICES.txt
"""

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LICENSE_FILE = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense|authors)", re.I)
RUST_STD = "packaging/licenses/rust-std.txt"
APACHE = "packaging/licenses/Apache-2.0.txt"
ASSETS = [
    ("Rust standard library (statically linked into the binary)", RUST_STD),
    ("Noto Sans fonts (bundled in the binary)", "crates/rustket-ui/assets/fonts/OFL.txt"),
    ("Lucide icons", "packaging/licenses/Lucide.txt"),
    ("Emoji table", "packaging/licenses/emoji-data.txt"),
    ("BIP-39 word list", "packaging/licenses/bip39.txt"),
    ("List of top-level domains", "packaging/licenses/tlds.txt"),
    ("Rocket.Chat notification sounds", "crates/rustket/assets/sounds/LICENSE"),
]
# The push gateway's binary: no assets, only what every build links, and musl for the
# static builds.
GATEWAY = "rustket-push-gateway"
GATEWAY_STD = ("Rust standard library (statically linked into the binary)", RUST_STD)
GATEWAY_MUSL = ("musl libc (statically linked into the binary)", "packaging/licenses/musl.txt")
# Title (saying where it is), notice file, and the SPDX ids whose texts the file refers to the
# "License texts" section for.
ANDROID_ASSETS = [
    (
        "Rust standard library (statically linked into librustket_ffi.so)",
        RUST_STD, ["MIT", "Apache-2.0"],
    ),
    ("Emoji table (compiled into librustket_ffi.so)", "packaging/licenses/emoji-data.txt", []),
    ("BIP-39 word list (compiled into librustket_ffi.so)", "packaging/licenses/bip39.txt", []),
    ("List of top-level domains (compiled into librustket_ffi.so)", "packaging/licenses/tlds.txt", []),
    (
        "UniFFI Kotlin bindings (generated into the app's code)",
        "mobile/android/notices/uniffi-bindings.txt", ["MPL-2.0"],
    ),
    (
        "Material Icons (icon shapes in the app's code)",
        "mobile/android/notices/material-icons.txt", ["Apache-2.0"],
    ),
]
IOS_ASSETS = [
    (
        "Rust standard library (statically linked into the framework RustketCore)",
        RUST_STD, ["MIT", "Apache-2.0"],
    ),
    ("Emoji table (compiled into the framework RustketCore)", "packaging/licenses/emoji-data.txt", []),
    ("BIP-39 word list (compiled into the framework RustketCore)", "packaging/licenses/bip39.txt", []),
    ("List of top-level domains (compiled into the framework RustketCore)", "packaging/licenses/tlds.txt", []),
    (
        "UniFFI Swift bindings (generated into the framework RustketCore)",
        "mobile/ios/notices/uniffi-bindings.txt", ["MPL-2.0"],
    ),
]
# The entries whose notice gets the version of this package from the workspace's metadata.
UNIFFI_ENTRIES = ("mobile/android/notices/uniffi-bindings.txt", "mobile/ios/notices/uniffi-bindings.txt")
UNIFFI_BINDGEN = "uniffi_bindgen"
ANDROID_TABLE = "mobile/android/notices/libraries.txt"
ANDROID_NOTICES = "mobile/android/notices"
# The license texts the notices of the mobile apps may need, by SPDX id (MIT is the constant below).
ANDROID_TEXTS = {
    "Apache-2.0": ("Apache License 2.0", APACHE),
    "MPL-2.0": ("Mozilla Public License 2.0", "packaging/licenses/MPL-2.0.txt"),
    # Google Play services, two Firebase modules and Play Age Signals: not open source, the terms are Google's.
    "LicenseRef-Android-SDK-License": (
        "Android Software Development Kit License", "mobile/android/notices/android-sdk-license.txt",
    ),
    # What the Play Age Signals library brings in: likewise.
    "LicenseRef-Play-Core-SDK-Terms": (
        "Play Core Software Development Kit Terms of Service", "mobile/android/notices/play-core-license.txt",
    ),
}

MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""


def cargo(*args):
    return subprocess.run(
        ["cargo", *args], cwd=ROOT, check=True, capture_output=True,
        text=True, encoding="utf-8",
    ).stdout


def linked_crates(target, package="rustket", edges="normal"):
    out = cargo(
        "tree", "--locked", "-p", package, "-e", edges,
        "--prefix", "none", "--format", "{p}", *target,
    )
    crates = set()
    for line in out.splitlines():
        parts = line.split()
        # Path crates print their path: "winit v0.30.13 (/…/vendor/winit)";
        # main() drops the workspace members among them. Proc macros run at
        # build time only.
        if len(parts) >= 2 and "(proc-macro)" not in parts:
            crates.add((parts[0], parts[1].lstrip("v")))
    return crates


def license_files(manifest_path):
    root = os.path.dirname(manifest_path)
    found = []
    for name in sorted(os.listdir(root)):
        path = os.path.join(root, name)
        if os.path.isfile(path) and LICENSE_FILE.match(name):
            found.append(path)
    return found


def spdx_ids(expression):
    return [t for t in re.split(r"[\s()/]+", expression) if t and t not in ("OR", "AND", "WITH")]


def read_notice(rel, what):
    """The stripped text of a checked-in notice file; a missing one ends the run naming `what`."""
    try:
        with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
            return f.read().strip()
    except OSError as e:
        sys.exit(f"notices.py: {what}: cannot read {rel} ({e.strerror})")


def read_table():
    """The rows of the Android libraries table: (pattern, library, license, holder, notices, note)."""
    rows = []
    seen = {}
    with open(os.path.join(ROOT, ANDROID_TABLE), encoding="utf-8") as f:
        for number, line in enumerate(f, 1):
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            fields = [x.strip() for x in line.split(" | ")]
            if len(fields) != 6 or not all(fields):
                sys.exit(f"{ANDROID_TABLE}:{number}: expected 6 fields separated by ' | '")
            pattern, library, lic, holder, notices, note = fields
            if pattern in seen:
                sys.exit(f"{ANDROID_TABLE}:{number}: a second row for {pattern} (line {seen[pattern]})")
            seen[pattern] = number
            notices = [] if notices == "-" else notices.split()
            rows.append((pattern, library, lic, holder, notices, "" if note == "-" else note))
    if not rows:
        sys.exit(f"{ANDROID_TABLE}: no rows")
    return rows


def license_text(spdx, needer):
    if spdx == "MIT":
        return "MIT License", MIT
    if spdx not in ANDROID_TEXTS:
        sys.exit(f"notices.py: no license text for {spdx} in packaging/licenses ({needer} needs it)")
    title, rel = ANDROID_TEXTS[spdx]
    return title, read_notice(rel, f"the license text of {spdx}")


def need(needed, ids, needer):
    """Records the license ids whose texts the final section prints, with who needs each first."""
    for spdx in ids:
        needed.setdefault(spdx, needer)


def write_android_libraries(w, rows, needed):
    """The Android libraries section; the ids of its licenses go into `needed`."""
    w(f"{'=' * 78}\nAndroid library families ({len(rows)})\n{'=' * 78}\n\n")
    w("The Java and Kotlin libraries of the app (Maven modules of its release build),\n")
    w("by family: Maven group or group:artifact prefix | library | license |\n")
    w("copyright holder as the library's POM, its parent POM or the jar's manifest\n")
    w("names it, or as the note under the row says.\n\n")
    for pattern, library, lic, holder, _, note in rows:
        w(f"{pattern} | {library} | {lic} | {holder}\n")
        if note:
            w(f"    {note}\n")
        need(needed, spdx_ids(lic), f"the row {pattern}")
    w("\n")
    for pattern, library, _, _, notices, _ in rows:
        for name in notices:
            text = read_notice(os.path.join(ANDROID_NOTICES, name), f"the row {pattern}")
            w(f"{'-' * 78}\n{library}: {name}\n{'-' * 78}\n\n{text}\n\n")


def write_license_texts(w, needed):
    """The license texts of the whole file, each once."""
    w(f"{'=' * 78}\nLicense texts\n{'=' * 78}\n\n")
    w("The texts of the licenses named above that are not printed with a crate or a\n")
    w("notice.\n")
    for spdx in sorted(needed):
        title, text = license_text(spdx, needed[spdx])
        w(f"\n{'-' * 78}\n{title} ({spdx})\n{'-' * 78}\n\n{text}\n")


def bindgen_version(meta):
    """The version of uniffi_bindgen in the workspace's metadata (Cargo.lock)."""
    versions = sorted({p["version"] for p in meta["packages"] if p["name"] == UNIFFI_BINDGEN})
    if len(versions) != 1:
        sys.exit(f"notices.py: expected one version of {UNIFFI_BINDGEN} in the workspace, found {versions}")
    return versions[0]


def write_output(path, text):
    """Writes the whole text to a temporary file beside `path` and then replaces `path`, so a
    failed write leaves neither a cut-off output nor the temporary file."""
    tmp = os.path.join(
        os.path.dirname(os.path.abspath(path)), f".{os.path.basename(path)}.{os.getpid()}.tmp",
    )
    try:
        with open(tmp, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
        os.replace(tmp, path)
    except BaseException:
        try:
            os.remove(tmp)
        except FileNotFoundError:
            pass
        raise


def main():
    parser = argparse.ArgumentParser(description="Third-party notices of the rustket binary.")
    parser.add_argument("targets", nargs="*", help="target triples (default: the host)")
    parser.add_argument("-o", "--output", help="write to this file instead of stdout")
    parser.add_argument(
        "--android", action="store_true",
        help="the Android app (librustket_ffi.so and its libraries) instead of the binary",
    )
    parser.add_argument(
        "--ios", action="store_true",
        help="the iPhone app (its framework RustketCore) instead of the binary",
    )
    parser.add_argument(
        "--gateway", action="store_true",
        help="the push gateway's binary (rustket-push-gateway) instead of rustket",
    )
    args = parser.parse_args()
    if args.android and not args.targets:
        parser.error("--android needs the Android target triples")
    if args.ios and not args.targets:
        parser.error("--ios needs the iOS target triple")
    if args.android + args.ios + args.gateway > 1:
        parser.error("--android, --ios and --gateway exclude each other")
    mobile = args.android or args.ios
    target = [a for t in args.targets for a in ("--target", t)]
    platform = [a for t in args.targets for a in ("--filter-platform", t)]
    if mobile:
        # Crates reached only through procedural macros are not in the library.
        wanted = linked_crates(target, "rustket-ffi", "normal,no-proc-macro")
    elif args.gateway:
        wanted = linked_crates(target, GATEWAY, "normal,no-proc-macro")
    else:
        wanted = linked_crates(target)
    rows = read_table() if args.android else []
    meta = json.loads(cargo("metadata", "--locked", "--format-version", "1", *platform))
    texts = {}  # sha256 -> (text, [crate labels])
    order = []
    missing = []
    crates = []
    mpl = []  # (label, repository, crates.io address) of the crates under MPL-2.0
    # Vendored, patched crates (vendor/, [patch.crates-io]) have no source but
    # are third-party code like the registry crates.
    members = set(meta["workspace_members"])
    for pkg in meta["packages"]:
        if (pkg["name"], pkg["version"]) not in wanted or pkg["id"] in members:
            continue
        label = f"{pkg['name']} {pkg['version']}"
        crates.append((label, pkg.get("license") or "see license file"))
        files = license_files(pkg["manifest_path"])
        if mobile and not files and not pkg.get("license"):
            sys.exit(f"notices.py: the crate {label} has no license file and no license expression")
        ids = spdx_ids(pkg.get("license") or "")
        if mobile and any(i.upper().startswith("MPL-2.0") for i in ids):
            if not pkg.get("repository"):
                sys.exit(f"notices.py: the crate {label} is under MPL-2.0 and names no repository")
            mpl.append((label, pkg["repository"], f"https://crates.io/crates/{pkg['name']}/{pkg['version']}"))
        if not files:
            authors = ", ".join(pkg.get("authors") or []) or "the authors"
            missing.append((label, pkg.get("license") or "?", pkg.get("repository") or "", authors))
        for path in files:
            with open(path, encoding="utf-8", errors="replace") as f:
                text = f.read().strip()
            key = hashlib.sha256(text.encode()).hexdigest()
            if key not in texts:
                texts[key] = (text, [])
                order.append(key)
            texts[key][1].append(f"{label} ({os.path.basename(path)})")

    # The whole text is made first and written at once (write_output).
    parts = []
    w = parts.append
    needed = {}  # SPDX id -> who needs its text first (the mobile apps)
    if args.android:
        w("Third-party software in Rustket for Android\n")
        w("===========================================\n\n")
        w("The app's native library librustket_ffi.so is built from the Rust crates\n")
        w("listed below and from the Rust standard library. The next section lists data\n")
        w("and code that come with the app; each entry's title says where it is (in the\n")
        w("library, in the app's code). The app also contains the Android libraries\n")
        w("listed after the crates. Their copyright notices and license texts follow.\n\n")
    elif args.ios:
        w("Third-party software in Rustket for iPhone\n")
        w("==========================================\n\n")
        w("The app's framework RustketCore is built from the Rust crates listed below and\n")
        w("from the Rust standard library. The next section lists data and code that come\n")
        w("with it. Their copyright notices and license texts follow.\n\n")
    if mobile:
        for title, rel, ids in ANDROID_ASSETS if args.android else IOS_ASSETS:
            text = read_notice(rel, f"the entry {title}")
            if rel in UNIFFI_ENTRIES:
                text += f"\n\nThe app's bindings are generated by {UNIFFI_BINDGEN} {bindgen_version(meta)}."
            need(needed, ids, f"the entry {title}")
            w(f"{'-' * 78}\n{title}\n{'-' * 78}\n\n{text}\n\n")
    else:
        if args.gateway:
            musl = any("musl" in t for t in args.targets)
            assets = [GATEWAY_STD] + ([GATEWAY_MUSL] if musl else [])
            w("Third-party software in the Rustket push gateway\n")
            w("================================================\n\n")
            w(f"The {GATEWAY} binary is statically linked with the Rust crates\n")
            w("listed below and with what the next section lists. Their copyright notices\n")
            w("and license texts follow.\n\n")
        else:
            assets = ASSETS
            w("Third-party software in Rustket\n")
            w("===============================\n\n")
            w("The rustket binary is statically linked with the Rust crates listed below and\n")
            w("embeds the assets in the next section. Their copyright notices and license\n")
            w("texts follow.\n\n")
        for title, rel in assets:
            with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
                text = f.read().strip()
            w(f"{'-' * 78}\n{title}\n{'-' * 78}\n\n{text}\n\n")
    w(f"{'=' * 78}\nRust crates ({len(crates)})\n{'=' * 78}\n\n")
    for label, lic in sorted(crates):
        w(f"{label} | {lic}\n")
    w("\n")
    if mpl:
        # MPL-2.0 section 3.2(a): where the source code of these crates can be had.
        w("The source code of the crates under MPL-2.0 is at these addresses\n")
        w("(repository | crates.io):\n")
        for label, repo, crates_io in sorted(mpl):
            w(f"{label} | {repo} | {crates_io}\n")
        w("\n")
    for key in order:
        text, owners = texts[key]
        w(f"{'-' * 78}\n")
        for owner in sorted(owners):
            w(f"{owner}\n")
        w(f"{'-' * 78}\n\n{text}\n\n")
    if missing and mobile:
        w(f"{'-' * 78}\n")
        w("Crates that ship no license file. License expression and authors are from\n")
        w("their Cargo.toml; the license texts are at the end of this file.\n\n")
        for label, lic, repo, authors in sorted(missing):
            w(f"{label} | {lic} | {repo}\n    Copyright (c) {authors}\n")
            need(needed, spdx_ids(lic), f"the crate {label}")
        w("\n")
    elif not mobile:
        if missing:
            w(f"{'-' * 78}\n")
            w("Crates that ship no license file. License expression and authors are from\n")
            w("their Cargo.toml; the standard license texts follow the list.\n\n")
            for label, lic, repo, authors in sorted(missing):
                w(f"{label} | {lic} | {repo}\n    Copyright (c) {authors}\n")
            w("\n")
        # The notice of the Rust standard library refers here for both texts, so they are
        # printed for every build and from the repository, never from the build machine.
        who = "for the Rust standard library and crates above"
        apache = read_notice(APACHE, "the license text of Apache-2.0")
        w(f"{'-' * 78}\nMIT License ({who})\n{'-' * 78}\n\n{MIT}\n")
        w(f"\n{'-' * 78}\nApache License 2.0 ({who})\n{'-' * 78}\n\n{apache}\n")
        path = "/usr/share/common-licenses/CC0-1.0"
        if any("CC0-1.0" in lic for _, lic, _, _ in missing) and os.path.isfile(path):
            with open(path, encoding="utf-8") as f:
                text = f.read().strip()
            w(f"\n{'-' * 78}\nCC0-1.0 (for the crates above that use it)\n{'-' * 78}\n\n{text}\n")
    if args.android:
        write_android_libraries(w, rows, needed)
    if mobile:
        write_license_texts(w, needed)

    text = "".join(parts)
    if args.output:
        write_output(args.output, text)
    else:
        sys.stdout.reconfigure(encoding="utf-8", newline="\n")
        sys.stdout.write(text)


if __name__ == "__main__":
    main()
