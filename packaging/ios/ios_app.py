#!/usr/bin/env python3
"""Reads and decides for the iPhone app's release; bash calls Apple's tools around it.

    python3 -I packaging/ios/ios_app.py <command> ...

unpack             the build job's archive, trusting nothing in it
gates              what must hold for the unsigned app (check-app.sh)
rehearsal-profile  a made provisioning profile's content, for sign.sh --rehearse
entitlements       checks a profile and writes the app's entitlements (sign.sh)
signed             compares the entitlements that a signature holds (sign.sh)
ipa                compares the packed .ipa with the signed app (sign.sh)

Every failure is a line `::error::...` that says what to do, and exit 1. No line names a
certificate, its hash or the profile's id. Standard library only, Python 3.9 on. Tests:
packaging/ios/test_ios_app.py.
"""

import argparse
import base64
import datetime
import hashlib
import os
import plistlib
import re
import stat
import sys
import tarfile
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
DOCS = "docs/mobile.md, Releasing for iOS"
APP = "Rustket.app"
BUNDLE_ID = "io.github.sokolcloud.rustket"
MIN_IOS = "17.0"
FRAMEWORKS = ("RustketCore", "RustketKit")
MANIFEST = "PrivacyInfo.xcprivacy"
NOTICES = "THIRD-PARTY-NOTICES.txt"
NOTICES_TITLE = "Third-party software in Rustket for iPhone\n"
MAX_UNPACKED = 1 << 30

# Apple's required-reason APIs as `nm -u` can show them, and the reasons Apple accepts
# (developer.apple.com, NSPrivacyAccessedAPIType, read on 2026-12-31). The second set of a
# category: parts of the names of Foundation's constants and of Swift's mangled names.
CATEGORIES = {
    "NSPrivacyAccessedAPICategoryFileTimestamp": (
        {"stat", "fstat", "fstatat", "lstat", "getattrlist", "getattrlistbulk", "fgetattrlist", "getattrlistat"},
        ("FileCreationDate", "FileModificationDate", "ContentModificationDate", "contentModificationDate",
         "fileModificationDate", "URLCreationDateKey", "creationDate", "FileAttributeKeyV16modificationDate"),
        {"DDA9.1", "C617.1", "3B52.1", "0A2A.1"},
    ),
    "NSPrivacyAccessedAPICategorySystemBootTime": (
        {"mach_absolute_time"},
        ("systemUptime",),
        {"35F9.1", "8FFB.1", "3D61.1"},
    ),
    "NSPrivacyAccessedAPICategoryDiskSpace": (
        {"statfs", "statvfs", "fstatfs", "fstatvfs", "getattrlist", "fgetattrlist", "getattrlistat"},
        ("VolumeAvailableCapacity", "volumeAvailableCapacity", "VolumeTotalCapacity", "volumeTotalCapacity",
         "FileSystemFreeSize", "systemFreeSize", "FileSystemSize", "FileAttributeKeyV10systemSize"),
        {"85F4.1", "E174.1", "7D9E.1", "B728.1"},
    ),
    "NSPrivacyAccessedAPICategoryUserDefaults": (
        set(),
        ("UserDefaults",),
        {"CA92.1", "1C8F.1", "C56D.1", "AC6B.1"},
    ),
    "NSPrivacyAccessedAPICategoryActiveKeyboards": (
        set(),
        ("activeInputModes",),
        {"3EC4.1", "54BD.1"},
    ),
}
# Messages sent by name are no symbols: the selector stands in the binary as a text.
SELECTORS = {
    "systemUptime": "NSPrivacyAccessedAPICategorySystemBootTime",
    "activeInputModes": "NSPrivacyAccessedAPICategoryActiveKeyboards",
}


class Refused(Exception):
    """A sentence for the log that says what is wrong and what to do."""


def load(path):
    try:
        with open(path, "rb") as f:
            value = plistlib.load(f)
    except (OSError, ValueError, plistlib.InvalidFileException) as e:
        raise Refused(f"cannot read the property list {os.path.basename(path)} ({type(e).__name__})") from None
    if not isinstance(value, dict):
        raise Refused(f"{os.path.basename(path)} is no dictionary")
    return value


# --- the archive -----------------------------------------------------------------------------


def unpack(archive, target):
    """Files and folders below Rustket.app only; modes are 0755 or 0644, whatever the archive says."""
    seen = set()
    total = 0
    with tarfile.open(archive, "r:") as tar:
        members = tar.getmembers()
        for m in members:
            name = m.name[:-1] if m.name.endswith("/") else m.name
            parts = name.split("/")
            shown = ascii(name)[:200]
            if not re.fullmatch(r"[\x20-\x7e]+", name) or "\\" in name:
                raise Refused(f"the archive has an unexpected name {shown}")
            if parts[0] != APP or any(p in ("", ".", "..") for p in parts):
                raise Refused(f"the archive has a path outside {APP}: {shown}")
            if not (m.isreg() or m.isdir()):
                raise Refused(f"the archive has something that is neither a file nor a folder: {shown}")
            if name.lower() in seen:
                raise Refused(f"the archive has {shown} twice")
            seen.add(name.lower())
            for p in parts:
                if p.lower() == "_codesignature" or p.lower().endswith((".mobileprovision", ".provisionprofile")):
                    raise Refused(f"the archive has a signature or a profile of its own: {shown}")
            total += m.size
        if not any(m.name.rstrip("/") == APP and m.isdir() for m in members):
            raise Refused(f"the archive has no folder {APP}")
        if total > MAX_UNPACKED:
            raise Refused(f"the archive is {total} bytes large")
        for m in members:
            path = os.path.join(target, *m.name.rstrip("/").split("/"))
            if m.isdir():
                os.makedirs(path, exist_ok=True)
                continue
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with tar.extractfile(m) as source, open(path, "xb") as out:
                while chunk := source.read(1 << 20):
                    out.write(chunk)
            os.chmod(path, 0o755 if m.mode & 0o100 else 0o644)
    print(f"unpacked {len(members)} entries, {total} bytes")


# --- the gates -------------------------------------------------------------------------------


def debug_markers(root=ROOT):
    """What the debug switches and the mock server are called, from the sources: texts that a
    release binary must not contain, and names of types, which stand in it between two NULs."""
    ios = os.path.join(root, "mobile", "ios")
    texts, types = set(), set()
    for folder in ("Rustket/Debug", "RustketUITests", "RustketTests", "RustketKitTests"):
        found = set()
        for base, _, names in os.walk(os.path.join(ios, folder)):
            for name in names:
                if not name.endswith(".swift"):
                    continue
                with open(os.path.join(base, name), encoding="utf-8") as f:
                    source = f.read()
                found |= set(re.findall(r"RUSTKET_[A-Z_]+", source))
                if folder == "Rustket/Debug":
                    types |= set(re.findall(
                        r"^ {4}(?:(?:final|public|private|@\w+) )*(?:class|struct|enum|actor) (\w+)", source, re.M,
                    ))
        if not found:
            raise Refused(f"no switch found in mobile/ios/{folder}: the search for debug switches proves nothing")
        texts |= found
    with open(os.path.join(root, "crates", "rustket-mock-rc", "Cargo.toml"), encoding="utf-8") as f:
        package = re.search(r'^name = "([^"]+)"$', f.read(), re.M)
    if not package or not types:
        raise Refused("no name of the mock server or of a debug type found in the sources")
    texts.add(package.group(1))
    return sorted(texts), sorted(types)


def check_manifest(manifest, where):
    """The categories a privacy manifest names; the rules are those of Apple's TN3181."""
    errors = []
    if manifest.get("NSPrivacyTracking") is not False or manifest.get("NSPrivacyTrackingDomains"):
        errors.append(f"{where} says that the app tracks")
    if manifest.get("NSPrivacyCollectedDataTypes") != []:
        errors.append(f"{where} names collected data; the App Privacy answers must say the same ({DOCS})")
    named = set()
    entries = manifest.get("NSPrivacyAccessedAPITypes")
    if not isinstance(entries, list) or not entries:
        errors.append(f"{where} has no NSPrivacyAccessedAPITypes")
        entries = []
    for entry in entries:
        category = entry.get("NSPrivacyAccessedAPIType") if isinstance(entry, dict) else None
        if category not in CATEGORIES or category in named:
            errors.append(f"{where} has an unknown or repeated category {category!r}")
            continue
        named.add(category)
        reasons = entry.get("NSPrivacyAccessedAPITypeReasons")
        if not isinstance(reasons, list) or not reasons or not set(reasons) <= CATEGORIES[category][2]:
            errors.append(f"{where} gives {category} the reasons {reasons!r}, which Apple does not know")
    return named, errors


def needed_categories(undefined, binary):
    """Category -> the names in the binary that need it."""
    found = {}
    for symbol in undefined:
        name = symbol[1:] if symbol.startswith("_") else symbol
        plain = name.split("$", 1)[0]
        for category, (functions, pieces, _) in CATEGORIES.items():
            if plain in functions or any(p in name for p in pieces):
                found.setdefault(category, set()).add(name)
    for selector, category in SELECTORS.items():
        if b"\0" + selector.encode() + b"\0" in binary:
            found.setdefault(category, set()).add(selector)
    return found


def check_info(info, sdk, version, run, attempt):
    errors = []

    def want(key, value):
        if info.get(key) != value or type(info.get(key)) is not type(value):
            errors.append(f"{key} in the Info.plist is {info.get(key)!r}, expected {value!r}")

    want("CFBundleIdentifier", BUNDLE_ID)
    want("CFBundleShortVersionString", version)
    want("RustketPushEnvironment", "production")
    want("ITSAppUsesNonExemptEncryption", False)
    want("DTPlatformName", "iphoneos")
    want("DTSDKName", f"iphoneos{sdk}")
    for key in ("DTXcode", "DTXcodeBuild", "DTSDKBuild"):
        if not info.get(key):
            errors.append(f"the Info.plist has no {key}: App Store Connect asks for what Xcode writes there")
    if "UILaunchScreen" not in info:
        errors.append("the Info.plist has no UILaunchScreen")
    if "arm64" not in (info.get("UIRequiredDeviceCapabilities") or []):
        errors.append("the Info.plist does not ask for arm64 in UIRequiredDeviceCapabilities (ITMS-90502)")
    # The run is this one; the attempt is this one or an earlier one, whose app a re-run of the
    # failed jobs takes again (ios-release.yml, Version and build number).
    build = info.get("CFBundleVersion")
    match = re.fullmatch(r"([1-9][0-9]*)\.([1-9][0-9]*)", build if isinstance(build, str) else "")
    if not match or int(match[1]) != run or int(match[2]) > attempt:
        errors.append(f"the build number of the app is {build!r}, expected {run}.<1 to {attempt}>")
    icons = info.get("CFBundleIcons") or {}
    icon = (icons.get("CFBundlePrimaryIcon") or {}).get("CFBundleIconName") or info.get("CFBundleIconName")
    if icon != "AppIcon":
        errors.append(f"the Info.plist names the icon {icon!r}, not AppIcon: the icon was not compiled in")
    return errors


def check_files(app):
    errors = []
    for base, folders, names in os.walk(app):
        for name in folders + names:
            path = os.path.join(base, name)
            rel = os.path.relpath(path, app)
            if os.path.islink(path):
                errors.append(f"{rel} is a link")
            if name.lower().endswith((
                ".a", ".o", ".swiftmodule", ".swiftinterface", ".swiftdoc", ".xctest", ".xctestrun", ".dsym",
                ".debug.dylib", ".mobileprovision",
            )) or name == "_CodeSignature":
                errors.append(f"{rel} does not belong into the app")
    for name in (NOTICES, MANIFEST, "Assets.car"):
        path = os.path.join(app, name)
        if not os.path.isfile(path) or os.path.getsize(path) == 0:
            errors.append(f"{name} is missing at the top of the app")
    if not any(n.startswith("AppIcon") and n.endswith(".png") for n in os.listdir(app)):
        errors.append("no AppIcon*.png at the top of the app: the icon was not compiled in")
    try:
        with open(os.path.join(app, NOTICES), encoding="utf-8") as f:
            if f.readline() != NOTICES_TITLE:
                errors.append(f"{NOTICES} is not the iPhone app's (packaging/notices.py --ios)")
    except (OSError, UnicodeDecodeError):
        pass
    inside = os.path.join(app, "Frameworks")
    have = sorted(os.listdir(inside)) if os.path.isdir(inside) else []
    if have != sorted(f"{f}.framework" for f in FRAMEWORKS):
        errors.append(f"Frameworks holds {have}: sign.sh and the gates know only {list(FRAMEWORKS)}")
    for name in ("PlugIns", "Extensions", "Watch", "XPCServices", "SystemExtensions"):
        if os.path.exists(os.path.join(app, name)):
            errors.append(f"{name} is in the app: an extension needs a profile and entitlements of its own")
    return errors


def bundles(app):
    """(name for the log, folder) of the three bundles with code."""
    return [(APP, app)] + [(f, os.path.join(app, "Frameworks", f"{f}.framework")) for f in FRAMEWORKS]


def check_binary(name, folder, facts, sdk, markers, named_by_app):
    """`facts`: what check-app.sh wrote about the binary: <name>.archs, .build and .undefined."""
    errors = []

    def fact(kind):
        with open(os.path.join(facts, f"{name}.{kind}"), encoding="utf-8", errors="replace") as f:
            return f.read()

    info = load(os.path.join(folder, "Info.plist"))
    if info.get("MinimumOSVersion") != MIN_IOS:
        errors.append(f"{name} asks for iOS {info.get('MinimumOSVersion')!r}, expected {MIN_IOS}")
    archs = fact("archs").split()
    if archs != ["arm64"]:
        errors.append(f"{name} has the architectures {archs}, expected arm64 alone")
    build = dict(line.split(None, 1) for line in fact("build").splitlines() if len(line.split(None, 1)) == 2)
    got = tuple(build.get(k, "").strip() for k in ("platform", "minos", "sdk"))
    if got != ("IOS", MIN_IOS, sdk):
        errors.append(f"{name} is built for {got}, expected {('IOS', MIN_IOS, sdk)}")
    # The name is the last field, whether nm prints "_sym" or "U _sym".
    undefined = [line.split()[-1] for line in fact("undefined").splitlines() if line.split()]
    if not any(s.startswith("_") for s in undefined):
        errors.append(f"nm listed no imported symbols for {name}: the search for them proves nothing")
    with open(os.path.join(folder, info.get("CFBundleExecutable") or "?"), "rb") as f:
        binary = f.read()
    texts, types = markers
    left = [t for t in texts if t.encode() in binary] + [t for t in types if b"\0" + t.encode() + b"\0" in binary]
    if left:
        errors.append(f"{name} contains debug switches: {', '.join(left)}")
    path = os.path.join(folder, MANIFEST)
    if not os.path.isfile(path):
        return errors + [f"{name} has no {MANIFEST} (project.yml puts the app's into every bundle with code)"]
    named, wrong = check_manifest(load(path), f"{MANIFEST} of {name}")
    errors += wrong
    for category, symbols in sorted(needed_categories(undefined, binary).items()):
        print(f"{name}: {category}: {', '.join(sorted(symbols))}")
        if category not in named or category not in named_by_app:
            errors.append(
                f"{name} uses {', '.join(sorted(symbols))}, and {MANIFEST} does not name {category}: "
                "add it with the reason that fits (docs/mobile.md, The privacy manifest)"
            )
    return errors


def gates(app, facts, sdk, version, run, attempt):
    errors = check_files(app)
    if errors:
        return errors
    errors += check_info(load(os.path.join(app, "Info.plist")), sdk, version, run, attempt)
    named_by_app, _ = check_manifest(load(os.path.join(app, MANIFEST)), MANIFEST)
    markers = debug_markers()
    for name, folder in bundles(app):
        errors += check_binary(name, folder, facts, sdk, markers, named_by_app)
    return errors


# --- the profile and the entitlements --------------------------------------------------------


def entitlements(team):
    """What the app claims. `.shared` stands first: the core names no group, and iOS puts a new
    keychain item into the first one, where an extension of a later version can read it. It stays
    first in every later build: one without it would not find those items."""
    app_id = f"{team}.{BUNDLE_ID}"
    return {
        "application-identifier": app_id,
        "com.apple.developer.team-identifier": team,
        "aps-environment": "production",
        "get-task-allow": False,
        "beta-reports-active": True,
        "keychain-access-groups": [f"{app_id}.shared", app_id],
    }


def allows(allowed, claimed):
    """Whether a profile's value covers a claimed one; a text of the profile may end in `*`."""
    if isinstance(claimed, list):
        items = allowed if isinstance(allowed, list) else [allowed]
        return all(any(allows(a, c) for a in items) for c in claimed)
    if type(allowed) is not type(claimed):
        return False
    if isinstance(claimed, str) and allowed.endswith("*"):
        return claimed.startswith(allowed[:-1])
    return allowed == claimed


def check_profile(profile, team, certificate, now):
    """(errors, warnings). `certificate`: SHA-1 of the signing certificate, upper-case hex."""
    again = f"make a new profile ({DOCS}) and set the secret IOS_PROVISIONING_PROFILE"
    errors, warnings = [], []
    allowed = profile.get("Entitlements")
    allowed = allowed if isinstance(allowed, dict) else {}
    claims = entitlements(team)
    if "ProvisionedDevices" in profile or profile.get("ProvisionsAllDevices") or allowed.get("get-task-allow") is not False:
        errors.append(
            "the profile is for development, single devices or in-house use: choose Distribution, "
            f"App Store Connect; {again}"
        )
    if "iOS" not in (profile.get("Platform") or []):
        errors.append(f"the profile is not for iOS (the Mac's is another one): {again}")
    if team not in (profile.get("TeamIdentifier") or []):
        errors.append(f"the profile is of another team than APPLE_TEAM_ID: {again}")
    if allowed.get("application-identifier") != claims["application-identifier"]:
        errors.append(f"the profile is for another App ID than {BUNDLE_ID}: {again}")
    if allowed.get("aps-environment") != "production":
        errors.append(
            f"the profile allows no notifications (aps-environment production): switch on Push Notifications for the App ID, then {again}"
        )
    for key, value in claims.items():
        if key not in ("application-identifier", "aps-environment", "get-task-allow") and not allows(allowed.get(key), value):
            errors.append(f"the profile does not allow the entitlement {key}: {again}")
    certificates = [hashlib.sha1(c).hexdigest().upper() for c in profile.get("DeveloperCertificates") or []]
    if certificate.upper() not in certificates:
        errors.append(
            f"the profile was made for another certificate than the one in MAS_CERTIFICATES_P12: {again}, choosing that Apple Distribution certificate"
        )
    expires = profile.get("ExpirationDate")
    if not isinstance(expires, datetime.datetime):
        errors.append(f"the profile has no expiration date: {again}")
    else:
        days = (expires - now).total_seconds() / 86400
        if days <= 0:
            errors.append(f"the profile expired on {expires:%Y-%m-%d}: {again}")
        elif days < 30:
            warnings.append(f"the profile expires on {expires:%Y-%m-%d}, in {days:.0f} days: {again}")
    return errors, warnings


def certificates_of(pem):
    blocks = re.findall(r"-----BEGIN CERTIFICATE-----(.*?)-----END CERTIFICATE-----", pem, re.S)
    return [base64.b64decode("".join(b.split())) for b in blocks]


def rehearsal_profile(team, certificate, now):
    """As Apple's: what the app claims, partly by wildcard, and more that it does not claim."""
    allowed = entitlements(team)
    allowed["keychain-access-groups"] = [f"{team}.*", "com.apple.token"]
    allowed["com.apple.developer.rehearsal"] = True
    return {
        "Name": "Rehearsal",
        "Platform": ["iOS"],
        "TeamIdentifier": [team],
        "DeveloperCertificates": [certificate],
        "ExpirationDate": now + datetime.timedelta(days=60),
        "Entitlements": allowed,
    }


def signed(got, want):
    """`got`: what `codesign -d --entitlements - --xml` printed; `want`: None for a framework."""
    try:
        have = plistlib.loads(got) if got.strip() else {}
    except (ValueError, plistlib.InvalidFileException):
        return ["codesign printed no property list for the entitlements"]
    except Exception as e:  # expat's own error type is no ValueError
        return [f"codesign printed no property list for the entitlements ({type(e).__name__})"]
    if want is None:
        return [f"a framework was signed with entitlements: {', '.join(sorted(have))}"] if have else []
    return [
        f"the entitlement {k} is signed as {have.get(k)!r}, expected {want.get(k)!r}"
        for k in sorted(set(want) | set(have))
        if want.get(k) != have.get(k) or type(want.get(k)) is not type(have.get(k))
    ]


# --- the .ipa --------------------------------------------------------------------------------


def check_ipa(path, payload):
    """The archive holds exactly the files of `payload` (its parent is not named), with their
    modes, links and contents."""
    errors = []
    parent = os.path.dirname(os.path.abspath(payload))
    want = {}
    for base, folders, names in os.walk(payload):
        for name in names + [f for f in folders if os.path.islink(os.path.join(base, f))]:
            full = os.path.join(base, name)
            want[os.path.relpath(full, parent)] = full
    with zipfile.ZipFile(path) as ipa:
        files = [i for i in ipa.infolist() if not i.is_dir()]
        names = [i.filename for i in files]
        if sorted(names) != sorted(want):
            wrong = sorted(set(names) ^ set(want))[:5]
            errors.append(f"the .ipa and the signed app differ in their files: {wrong}")
        for entry in files:
            full = want.get(entry.filename)
            if full is None:
                continue
            mode = os.lstat(full).st_mode
            if stat.S_IFMT(entry.external_attr >> 16) != stat.S_IFMT(mode) or (
                not stat.S_ISLNK(mode) and stat.S_IMODE(entry.external_attr >> 16) != stat.S_IMODE(mode)
            ):
                errors.append(f"{entry.filename} has another mode in the .ipa")
            if stat.S_ISLNK(mode):
                content = os.readlink(full).encode()
            else:
                with open(full, "rb") as f:
                    content = f.read()
            if ipa.read(entry) != content:
                errors.append(f"{entry.filename} has another content in the .ipa")
    for name in ("embedded.mobileprovision", "_CodeSignature/CodeResources", "Info.plist"):
        if f"Payload/{APP}/{name}" not in names:
            errors.append(f"the .ipa has no Payload/{APP}/{name}")
    return errors


def now():
    return datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None)


def run(args):
    if args.command == "unpack":
        unpack(args.archive, args.target)
        return []
    if args.command == "gates":
        return gates(args.app, args.facts, args.sdk, args.version, args.run, args.attempt)
    if args.command == "rehearsal-profile":
        with open(args.certificates, encoding="ascii") as f:
            found = {hashlib.sha1(c).hexdigest().upper(): c for c in certificates_of(f.read())}
        sha1 = args.sha1.upper() if args.sha1 else next(iter(found), "")
        if sha1 not in found:
            return ["no certificate for the rehearsal's profile"]
        with open(args.out, "wb") as f:
            plistlib.dump(rehearsal_profile(args.team, found[sha1], now()), f)
        print(sha1)
        return []
    if args.command == "entitlements":
        errors, warnings = check_profile(load(args.profile), args.team, args.certificate, now())
        for w in warnings:
            print(f"::warning::{w}")
        if not errors:
            with open(args.out, "wb") as f:
                plistlib.dump(entitlements(args.team), f)
        return errors
    if args.command == "signed":
        with open(args.got, "rb") as f:
            return signed(f.read(), load(args.want) if args.want else None)
    return check_ipa(args.ipa, args.payload)


def main():
    parser = argparse.ArgumentParser(description="Decisions of the iPhone app's release.")
    commands = parser.add_subparsers(dest="command", required=True)
    p = commands.add_parser("unpack")
    p.add_argument("archive")
    p.add_argument("target")
    p = commands.add_parser("gates")
    p.add_argument("app")
    p.add_argument("facts")
    p.add_argument("--sdk", required=True)
    p.add_argument("--version", required=True)
    p.add_argument("--run", required=True, type=int)
    p.add_argument("--attempt", required=True, type=int)
    p = commands.add_parser("rehearsal-profile")
    p.add_argument("certificates", help="PEM, one or more")
    p.add_argument("out")
    p.add_argument("--team", required=True)
    p.add_argument("--sha1", help="which certificate; default: the first")
    p = commands.add_parser("entitlements")
    p.add_argument("profile", help="the decoded profile")
    p.add_argument("out")
    p.add_argument("--team", required=True)
    p.add_argument("--certificate", required=True, help="SHA-1 of the signing certificate")
    p = commands.add_parser("signed")
    p.add_argument("got", help="the output of codesign")
    p.add_argument("--want", help="the entitlements' file; without it there must be none")
    p = commands.add_parser("ipa")
    p.add_argument("ipa")
    p.add_argument("payload")
    args = parser.parse_args()
    try:
        errors = run(args)
    except Refused as e:
        errors = [str(e)]
    for e in errors:
        print(f"::error::{e}")
    sys.exit(1 if errors else 0)


if __name__ == "__main__":
    main()
