"""Tests of ios_app.py, sign.sh and check-app.sh, on any Unix.

    python3 -I -B -m unittest discover -b -s packaging/ios -p 'test_ios_app.py'

Apple's tools are small stand-ins on PATH that record how they were called; openssl and zip are
the real ones. The app is a made one, and so is every profile. The packaging tests of
crates/rustket run this file (ios_release_scripts).
"""

import datetime
import hashlib
import io
import os
import plistlib
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile

sys.dont_write_bytecode = True  # no __pycache__ in the checkout
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import ios_app  # noqa: E402

TEAM = "TEAM000001"
APP_ID = f"{TEAM}.io.github.sokolcloud.rustket"
NOW = datetime.datetime(2027, 1, 1)
CERTIFICATE = b"a certificate"
SHA1 = hashlib.sha1(CERTIFICATE).hexdigest().upper()
MANIFEST = os.path.join(ios_app.ROOT, "mobile", "ios", "Rustket", "PrivacyInfo.xcprivacy")

# What the binaries imported in an unsigned Release build of 03cdac61.
UNDEFINED = {
    "Rustket.app": ["_objc_msgSend", "_$s10RustketKit8AppModelCMa"],
    "RustketKit": ["_lstat", "_swift_retain"],
    "RustketCore": ["_stat", "_fstat", "_lstat", "_fstatat", "_statfs", "_fstatfs", "_utimes", "_futimes",
                    "_gettimeofday", "_clock_gettime", "_clock_gettime_nsec_np", "_sysctlbyname"],
}

STAND_IN = r'''#!/usr/bin/env python3
import os, plistlib, shutil, sys
args = sys.argv[1:]
name = os.path.basename(sys.argv[0])
with open(os.environ["CALLS"], "a") as f:
    f.write(" ".join([name] + args) + "\n")
broken = os.environ.get("BROKEN", "")
if name == "xattr":
    sys.exit(0)
if name == "security":
    sys.stdout.write(open(os.environ["CERTIFICATES"]).read())
    sys.exit(0)
if name == "xcrun":
    if args[0] == "--sdk":
        print("26.5")
        sys.exit(0)
    bundle = os.path.basename(args[-1])
    facts = os.path.join(os.environ["FACTS"], "Rustket.app" if bundle == "Rustket" else bundle)
    sys.stdout.write(open(facts + {"lipo": ".archs", "vtool": ".build", "nm": ".undefined"}[args[0]]).read())
    sys.exit(0)
assert name == "codesign"
target = args[-1]
folder = os.path.join(target, "_CodeSignature")
own = os.path.join(folder, "CodeResources")
if "--force" in args:
    if broken == "sign":
        sys.exit(1)
    claimed = {}
    if "--entitlements" in args:
        claimed = plistlib.load(open(args[args.index("--entitlements") + 1], "rb"))
    elif broken == "framework":
        claimed = {"get-task-allow": True}
    if claimed and broken == "changed":
        claimed["aps-environment"] = "development"
    shutil.rmtree(folder, ignore_errors=True)
    os.mkdir(folder)
    plistlib.dump(claimed, open(own, "wb"))
elif "--verify" in args:
    sys.exit(0 if os.path.exists(own) and broken != "verify" else 1)
elif "--entitlements" in args:
    claimed = plistlib.load(open(own, "rb"))
    if claimed:
        sys.stdout.buffer.write(plistlib.dumps(claimed))
else:
    print("TeamIdentifier=" + ("OTHER00001" if broken == "team" else os.environ["TEAM"]), file=sys.stderr)
'''


def info(**more):
    base = {
        "CFBundleIdentifier": "io.github.sokolcloud.rustket",
        "CFBundleExecutable": "Rustket",
        "CFBundleShortVersionString": "0.7.0",
        "CFBundleVersion": "12.1",
        "MinimumOSVersion": "17.0",
        "RustketPushEnvironment": "production",
        "ITSAppUsesNonExemptEncryption": False,
        "DTPlatformName": "iphoneos",
        "DTSDKName": "iphoneos26.5",
        "DTSDKBuild": "23F70",
        "DTXcode": "2660",
        "DTXcodeBuild": "17F113",
        "UILaunchScreen": {},
        "UIRequiredDeviceCapabilities": ["arm64"],
        "CFBundleIcons": {"CFBundlePrimaryIcon": {"CFBundleIconName": "AppIcon"}},
    }
    base.update(more)
    return base


def write(path, content, mode=0o644):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(content if isinstance(content, bytes) else content.encode())
    os.chmod(path, mode)


def profile(**more):
    made = ios_app.rehearsal_profile(TEAM, CERTIFICATE, NOW)
    made.update(more)
    return made


class Made(unittest.TestCase):
    """A made app, and the facts check-app.sh would find about it."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.dir = os.path.realpath(folder.name)
        self.app = os.path.join(self.dir, "Rustket.app")
        self.facts = os.path.join(self.dir, "facts")
        with open(MANIFEST, "rb") as f:
            self.manifest = f.read()
        write(f"{self.app}/Info.plist", plistlib.dumps(info()))
        write(f"{self.app}/Rustket", b"\xcf\xfa\xed\xfe app", 0o755)
        for name in ("Assets.car", "AppIcon60x60@2x.png"):
            write(f"{self.app}/{name}", b"x")
        write(f"{self.app}/en.lproj/InfoPlist.strings", b"x")
        write(f"{self.app}/THIRD-PARTY-NOTICES.txt", ios_app.NOTICES_TITLE + "text\n")
        write(f"{self.app}/PrivacyInfo.xcprivacy", self.manifest)
        for name in ios_app.FRAMEWORKS:
            inside = f"{self.app}/Frameworks/{name}.framework"
            write(f"{inside}/{name}", b"\xcf\xfa\xed\xfe " + name.encode(), 0o755)
            write(f"{inside}/Info.plist", plistlib.dumps({"CFBundleExecutable": name, "MinimumOSVersion": "17.0"}))
            write(f"{inside}/PrivacyInfo.xcprivacy", self.manifest)
        for name, symbols in UNDEFINED.items():
            self.fact(name, "archs", "arm64\n")
            self.fact(name, "build", "x:\nLoad command 9\n      cmd LC_BUILD_VERSION\n  cmdsize 32\n platform IOS\n"
                                     "    minos 17.0\n      sdk 26.5\n   ntools 1\n")
            self.fact(name, "undefined", "\n".join(symbols) + "\n")

    def fact(self, name, kind, text):
        write(f"{self.facts}/{name}.{kind}", text)


class Gates(Made):
    def errors(self, run=12, attempt=1):
        return ios_app.gates(self.app, self.facts, "26.5", "0.7.0", run, attempt)

    def refused(self, part, **k):
        errors = self.errors(**k)
        self.assertTrue(any(part in e for e in errors), f"{part!r} not in {errors}")

    def test_the_made_app_passes(self):
        self.assertEqual(self.errors(), [])

    def test_every_line_of_the_info_plist_counts(self):
        for key, value in [
            ("CFBundleIdentifier", "io.github.sokolcloud.other"), ("CFBundleShortVersionString", "0.6.0"),
            ("MinimumOSVersion", "16.0"), ("RustketPushEnvironment", "development"),
            ("ITSAppUsesNonExemptEncryption", True), ("ITSAppUsesNonExemptEncryption", 0),
            ("DTPlatformName", "iphonesimulator"), ("DTSDKName", "iphoneos27.0"), ("DTXcode", ""), ("CFBundleIcons", {}),
            ("UIRequiredDeviceCapabilities", []), ("CFBundleVersion", "1"),
        ]:
            write(f"{self.app}/Info.plist", plistlib.dumps(info(**{key: value})))
            self.assertEqual(len(self.errors()), 1, (key, value))
        without = info()
        del without["UILaunchScreen"]
        write(f"{self.app}/Info.plist", plistlib.dumps(without))
        self.refused("UILaunchScreen")

    def test_a_rerun_takes_the_app_of_an_earlier_attempt(self):
        self.assertEqual(self.errors(attempt=3), [])
        self.refused("build number", run=13)
        for build in ("12.4", "12", "12.0", "012.1", "12.1.1", "11.1"):
            write(f"{self.app}/Info.plist", plistlib.dumps(info(CFBundleVersion=build)))
            self.refused("expected 12.<1 to 3>", attempt=3)

    def test_the_binaries(self):
        for name in UNDEFINED:
            self.fact(name, "archs", "x86_64 arm64\n")
            self.refused(f"{name} has the architectures")
            self.fact(name, "archs", "arm64\n")
            build = f"{self.facts}/{name}.build"
            with open(build, encoding="utf-8") as f:
                right = f.read()
            for old, new in [("17.0", "26.0"), ("26.5", "27.0"), ("IOS", "IOSSIMULATOR")]:
                write(build, right.replace(old, new))
                self.refused(f"{name} is built for")
            write(build, right)
            self.fact(name, "undefined", "")
            self.refused("the search for them proves nothing")
            self.fact(name, "undefined", "\n".join(UNDEFINED[name]))
        self.assertEqual(self.errors(), [])
        write(f"{self.app}/Frameworks/RustketKit.framework/Info.plist",
              plistlib.dumps({"CFBundleExecutable": "RustketKit", "MinimumOSVersion": "18.0"}))
        self.refused("RustketKit asks for iOS")

    def test_debug_switches(self):
        texts, types = ios_app.debug_markers()
        self.assertIn("RUSTKET_UI_STATE", texts)
        self.assertIn("RUSTKET_MOCK", texts)
        self.assertIn("rustket-mock-rc", texts)
        self.assertIn("LaunchOptions", types)
        self.assertIn("MadePushCenter", types)
        core = f"{self.app}/Frameworks/RustketCore.framework/RustketCore"
        for text in (b"RUSTKET_UI_FRAMES", b"rustket-mock-rc", b"\0LaunchOptions\0"):
            write(core, b"\xcf\xfa " + text + b" x", 0o755)
            self.refused("RustketCore contains debug switches")
        write(core, b"\xcf\xfa MyLaunchOptionsOfUIKit RUSTKET_CORE", 0o755)
        self.assertEqual(self.errors(), [])

    def test_a_search_for_no_switches_is_an_error(self):
        root = os.path.join(self.dir, "root")
        os.makedirs(f"{root}/mobile/ios/Rustket/Debug")
        with self.assertRaises(ios_app.Refused):
            ios_app.debug_markers(root)

    def test_files(self):
        for path in ("libx.a", "RustketKit.swiftmodule", "Tests.xctest", "embedded.mobileprovision",
                     "Rustket.debug.dylib", "PlugIns/Share.appex/Share", "Frameworks/libswiftCore.dylib",
                     "_CodeSignature/CodeResources"):
            write(f"{self.app}/{path}", b"x")
            self.assertTrue(self.errors(), path)
            top = f"{self.app}/{path.split('/')[0]}" if not path.startswith("Frameworks") else f"{self.app}/{path}"
            shutil.rmtree(top) if os.path.isdir(top) else os.remove(top)
        self.assertEqual(self.errors(), [])
        os.symlink("Rustket", f"{self.app}/link")
        self.refused("link is a link")
        os.remove(f"{self.app}/link")
        for name in ("THIRD-PARTY-NOTICES.txt", "PrivacyInfo.xcprivacy", "Assets.car", "AppIcon60x60@2x.png"):
            os.rename(f"{self.app}/{name}", f"{self.dir}/kept")
            self.assertTrue(self.errors(), name)
            os.rename(f"{self.dir}/kept", f"{self.app}/{name}")
        write(f"{self.app}/THIRD-PARTY-NOTICES.txt", "Third-party software in Rustket for Android\n")
        self.refused("is not the iPhone app's")

    def test_the_manifest_names_what_the_binaries_use(self):
        kit = f"{self.app}/Frameworks/RustketKit.framework"
        for symbol, category in [
            ("_OBJC_CLASS_$_NSUserDefaults", "UserDefaults"), ("_$sSo14NSUserDefaultsC10FoundationE", "UserDefaults"),
        ]:
            self.fact("RustketKit", "undefined", f"_lstat\n{symbol}\n")
            self.refused(category)
        self.fact("RustketKit", "undefined", "_lstat\n")
        write(f"{kit}/RustketKit", b"\xcf\xfa \0activeInputModes\0", 0o755)
        self.refused("ActiveKeyboards")
        write(f"{kit}/RustketKit", b"\xcf\xfa", 0o755)
        # Each bundle by its own manifest, and the app's for all.
        for path in (f"{kit}/PrivacyInfo.xcprivacy", f"{self.app}/PrivacyInfo.xcprivacy"):
            less = plistlib.loads(self.manifest)
            less["NSPrivacyAccessedAPITypes"] = less["NSPrivacyAccessedAPITypes"][1:]
            write(path, plistlib.dumps(less))
            self.refused("NSPrivacyAccessedAPICategoryFileTimestamp")
            write(path, self.manifest)
        os.remove(f"{kit}/PrivacyInfo.xcprivacy")
        self.refused("RustketKit has no PrivacyInfo.xcprivacy")

    def test_symbols_and_their_categories(self):
        def found(*symbols):
            return sorted(c.replace("NSPrivacyAccessedAPICategory", "") for c in ios_app.needed_categories(symbols, b""))

        self.assertEqual(found("_stat"), ["FileTimestamp"])
        self.assertEqual(found("_statfs"), ["DiskSpace"])
        self.assertEqual(found("_getattrlist"), ["DiskSpace", "FileTimestamp"])
        self.assertEqual(found("_mach_absolute_time"), ["SystemBootTime"])
        self.assertEqual(found("_NSFileModificationDate"), ["FileTimestamp"])
        self.assertEqual(found("_NSURLVolumeAvailableCapacityForImportantUsageKey"), ["DiskSpace"])
        self.assertEqual(found("_clock_gettime", "_utimes", "_sysctlbyname", "_pthread_mutexattr_init", "_status"), [])

    def test_a_manifest_that_apple_would_refuse(self):
        right = plistlib.loads(self.manifest)
        self.assertEqual(ios_app.check_manifest(right, "it")[1], [])
        category = "NSPrivacyAccessedAPICategoryDiskSpace"
        entry = {"NSPrivacyAccessedAPIType": category, "NSPrivacyAccessedAPITypeReasons": ["E174.1"]}
        for more in [
            {"NSPrivacyTracking": True}, {"NSPrivacyTrackingDomains": ["x"]},
            {"NSPrivacyCollectedDataTypes": [{}]}, {"NSPrivacyAccessedAPITypes": []},
            {"NSPrivacyAccessedAPITypes": [entry, entry]},
            {"NSPrivacyAccessedAPITypes": [dict(entry, NSPrivacyAccessedAPITypeReasons=[])]},
            {"NSPrivacyAccessedAPITypes": [dict(entry, NSPrivacyAccessedAPITypeReasons=["C617.1"])]},
            {"NSPrivacyAccessedAPITypes": [dict(entry, NSPrivacyAccessedAPIType="Other")]},
        ]:
            self.assertEqual(len(ios_app.check_manifest({**right, **more}, "it")[1]), 1, more)


class Archive(Made):
    def pack(self, *entries):
        """The made app and further entries (name, type or None, mode)."""
        path = os.path.join(self.dir, "app.tar")
        with tarfile.open(path, "w") as tar:
            tar.add(self.app, "Rustket.app")
            for name, kind, mode in entries:
                member = tarfile.TarInfo(name)
                member.mode = mode
                if kind:
                    member.type, member.linkname = kind, "Rustket"
                    tar.addfile(member)
                else:
                    member.size = 1
                    tar.addfile(member, io.BytesIO(b"x"))
        return path

    def unpack(self, *entries):
        out = tempfile.mkdtemp(dir=self.dir)
        try:
            ios_app.unpack(self.pack(*entries), out)
        except ios_app.Refused:
            self.assertEqual(os.listdir(out), [], "nothing is written before everything was looked at")
            raise
        return os.path.join(out, "Rustket.app")

    def test_the_app_comes_out_as_it_went_in(self):
        app = self.unpack(("Rustket.app/odd", None, 0o6777))
        with open(f"{app}/Info.plist", "rb") as f:
            self.assertEqual(plistlib.load(f), info())
        self.assertEqual(os.stat(f"{app}/Rustket").st_mode & 0o7777, 0o755)
        self.assertEqual(os.stat(f"{app}/Info.plist").st_mode & 0o7777, 0o644)
        self.assertEqual(os.stat(f"{app}/odd").st_mode & 0o7777, 0o755)

    def test_everything_else_is_refused(self):
        for name, kind in [
            ("other", None), ("/etc/x", None), ("Rustket.app/../x", None), ("../x", None), ("./Rustket.app/x", None),
            ("Rustket.app//x", None), ("Rustket.app/l", tarfile.SYMTYPE), ("Rustket.app/l", tarfile.LNKTYPE),
            ("Rustket.app/l", tarfile.FIFOTYPE), ("Rustket.app/l", tarfile.CHRTYPE), ("Rustket.app/rustket", None),
            ("Rustket.app/_CodeSignature/CodeResources", None), ("Rustket.app/embedded.mobileprovision", None),
            ("Rustket.app/Frameworks/RustketKit.framework/_CodeSignature", tarfile.DIRTYPE),
            ("Rustket.app/a\nb", None), ("Rustket.app/\u00e9", None),
        ]:
            with self.subTest(name), self.assertRaises(ios_app.Refused):
                self.unpack((name, kind, 0o644))


class Profile(unittest.TestCase):
    def check(self, made, certificate=SHA1, now=NOW):
        return ios_app.check_profile(made, TEAM, certificate, now)

    def refused(self, part, made, **k):
        errors, _ = self.check(made, **k)
        self.assertEqual(len(errors), 1, errors)
        self.assertIn(part, errors[0])
        self.assertNotIn(SHA1, errors[0])

    def allowing(self, **more):
        made = profile()
        made["Entitlements"].update(more)
        return made

    def test_the_right_profile(self):
        self.assertEqual(self.check(profile()), ([], []))
        self.assertEqual(self.check(profile(), certificate=SHA1.lower()), ([], []))

    def test_what_is_wrong_is_said_once(self):
        self.refused("App Store Connect", profile(ProvisionedDevices=["x"]))
        self.refused("App Store Connect", profile(ProvisionsAllDevices=True))
        self.refused("App Store Connect", self.allowing(**{"get-task-allow": True}))
        self.refused("not for iOS", profile(Platform=["OSX"]))
        self.refused("another team", profile(TeamIdentifier=["OTHER00001"]))
        self.refused("another App ID", self.allowing(**{"application-identifier": f"{TEAM}.*"}))
        self.refused("Push Notifications", self.allowing(**{"aps-environment": "development"}))
        self.refused("beta-reports-active", self.allowing(**{"beta-reports-active": False}))
        self.refused("keychain-access-groups", self.allowing(**{"keychain-access-groups": [APP_ID]}))
        self.refused("another certificate", profile(DeveloperCertificates=[b"other"]))
        self.refused("another certificate", profile(), certificate="-")
        self.refused("no expiration date", profile(ExpirationDate="soon"))
        self.refused("expired on 2027-03-02", profile(), now=NOW + datetime.timedelta(days=60))
        without = profile()
        del without["Entitlements"]["aps-environment"]
        self.refused("Push Notifications", without)
        self.assertGreater(len(self.check({})[0]), 5)

    def test_a_profile_near_its_end_warns(self):
        errors, warnings = self.check(profile(), now=NOW + datetime.timedelta(days=31))
        self.assertEqual((errors, len(warnings)), ([], 1))
        self.assertEqual(self.check(profile(), now=NOW + datetime.timedelta(days=29))[1], [])

    def test_the_claims(self):
        claims = ios_app.entitlements(TEAM)
        self.assertEqual(claims, {
            "application-identifier": APP_ID,
            "com.apple.developer.team-identifier": TEAM,
            "aps-environment": "production",
            "get-task-allow": False,
            "beta-reports-active": True,
            "keychain-access-groups": [f"{APP_ID}.shared", APP_ID],
        })
        # The same groups in the same order in the file that Xcode signs a phone's build with.
        with open(os.path.join(os.path.dirname(MANIFEST), "Rustket.entitlements"), "rb") as f:
            own = plistlib.load(f)
        self.assertEqual(sorted(own), ["aps-environment", "keychain-access-groups"])
        groups = [g.replace("$(AppIdentifierPrefix)", f"{TEAM}.") for g in own["keychain-access-groups"]]
        self.assertEqual(groups, claims["keychain-access-groups"])

    def test_wildcards(self):
        self.assertTrue(ios_app.allows(["A.*"], ["A.b", "A.c"]))
        self.assertFalse(ios_app.allows(["A.*"], ["A.b", "B.c"]))
        self.assertFalse(ios_app.allows(None, ["A.b"]))
        self.assertFalse(ios_app.allows(1, True))

    def test_the_signed_entitlements(self):
        want = ios_app.entitlements(TEAM)
        self.assertEqual(ios_app.signed(plistlib.dumps(want), want), [])
        self.assertEqual(len(ios_app.signed(plistlib.dumps({**want, "more": True}), want)), 1)
        self.assertEqual(len(ios_app.signed(plistlib.dumps({**want, "get-task-allow": 0}), want)), 1)
        self.assertEqual(len(ios_app.signed(b"", want)), len(want))
        self.assertEqual(ios_app.signed(b"\n", None), [])
        self.assertEqual(len(ios_app.signed(plistlib.dumps({"a": 1}), None)), 1)
        for text in (b"<plist><dict>", b"junk"):
            self.assertEqual(len(ios_app.signed(text, None)), 1)


@unittest.skipUnless(shutil.which("openssl") and shutil.which("zip"), "needs openssl and zip")
class Scripts(Made):
    """sign.sh and check-app.sh themselves, over the stand-ins."""

    def setUp(self):
        super().setUp()
        tools = os.path.join(self.dir, "tools")
        for name in ("codesign", "security", "xattr", "xcrun"):
            write(f"{tools}/{name}", STAND_IN, 0o755)
        self.calls = os.path.join(self.dir, "calls")
        write(self.calls, b"")
        os.mkdir(f"{self.dir}/tmp")
        self.env = {
            "PATH": f"{tools}:{os.environ['PATH']}", "TMPDIR": f"{self.dir}/tmp", "HOME": self.dir,
            "CALLS": self.calls, "TEAM": TEAM, "FACTS": self.facts,
        }
        self.key, self.cert = f"{self.dir}/key.pem", f"{self.dir}/cert.pem"
        self.openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=made", "-days", "2",
                     "-keyout", self.key, "-out", self.cert)
        with open(self.cert, encoding="ascii") as f:
            self.der = ios_app.certificates_of(f.read())[0]
        self.sha1 = hashlib.sha1(self.der).hexdigest().upper()

    def openssl(self, *args):
        subprocess.run(["openssl", *args], check=True, capture_output=True)

    def made_profile(self, **more):
        made = ios_app.rehearsal_profile(TEAM, self.der, ios_app.now())
        made.update(more)
        write(f"{self.dir}/profile.plist", plistlib.dumps(made))
        self.openssl("smime", "-sign", "-nodetach", "-binary", "-outform", "DER", "-signer", self.cert,
                     "-inkey", self.key, "-in", f"{self.dir}/profile.plist", "-out", f"{self.dir}/made.mobileprovision")
        return f"{self.dir}/made.mobileprovision"

    def script(self, name, *args, **env):
        run = subprocess.run(["bash", os.path.join(HERE, name), *args], env={**self.env, **env},
                             capture_output=True, text=True, check=False)
        self.assertEqual(os.listdir(f"{self.dir}/tmp"), [], "nothing is left behind")
        return run.returncode, run.stdout + run.stderr

    def sign(self, **env):
        self.ipa = os.path.join(self.dir, "out", "Rustket.ipa")
        given = {"IOS_SIGN_IDENTITY": self.sha1, "APPLE_TEAM_ID": TEAM}
        if "IOS_PROVISIONING_PROFILE" not in env:
            given["IOS_PROVISIONING_PROFILE"] = self.made_profile()
        return self.script("sign.sh", self.app, self.ipa, **{**given, **env})

    def signings(self):
        with open(self.calls, encoding="utf-8") as f:
            return [line.split() for line in f if line.startswith("codesign --force")]

    def test_signing_and_packing(self):
        os.symlink("Rustket", f"{self.app}/link")
        code, out = self.sign()
        self.assertEqual(code, 0, out)
        self.assertNotIn(self.sha1, out)
        calls = self.signings()
        self.assertEqual([os.path.basename(c[-1]) for c in calls],
                         ["RustketCore.framework", "RustketKit.framework", "Rustket.app"])
        self.assertEqual(["--entitlements" in c for c in calls], [False, False, True])
        with open(self.calls, encoding="utf-8") as f:
            self.assertNotIn("--deep", f.read())
        self.assertTrue(all(self.sha1 in c for c in calls))
        with zipfile.ZipFile(self.ipa) as z:
            names = z.namelist()
            self.assertTrue(all(n.startswith("Payload/Rustket.app/") or n == "Payload/" for n in names))
            top = "Payload/Rustket.app/"
            self.assertEqual(plistlib.loads(z.read(top + "_CodeSignature/CodeResources")), ios_app.entitlements(TEAM))
            self.assertEqual(z.getinfo(top + "Rustket").external_attr >> 16, 0o100755)
            self.assertEqual(z.getinfo(top + "link").external_attr >> 16 & 0o170000, 0o120000)
            with open(f"{self.dir}/made.mobileprovision", "rb") as f:
                self.assertEqual(z.read(top + "embedded.mobileprovision"), f.read())
        self.assertFalse(os.path.exists(f"{self.app}/embedded.mobileprovision"), "the app stays as it was")

    def test_what_stops_the_signing(self):
        for broken in ("sign", "verify", "changed", "framework", "team"):
            code, out = self.sign(BROKEN=broken)
            self.assertEqual((code, out.count("::error::")), (1, 1), (broken, out))
            self.assertFalse(os.path.exists(self.ipa), broken)
        write(self.calls, b"")
        for env in (
            {"IOS_PROVISIONING_PROFILE": self.cert},
            {"IOS_PROVISIONING_PROFILE": f"{self.dir}/none"},
            {"IOS_PROVISIONING_PROFILE": self.made_profile(ProvisionedDevices=["x"])},
            {"IOS_SIGN_IDENTITY": "Apple Distribution"},
            {"IOS_SIGN_IDENTITY": ""},
            {"IOS_SIGN_IDENTITY": "0" * 40},
            {"APPLE_TEAM_ID": ""},
        ):
            code, out = self.sign(**env)
            self.assertEqual((code, out.count("::error::")), (1, 1), (env, out))
        self.assertEqual(self.signings(), [], "nothing is signed with a wrong profile")
        write(f"{self.app}/Frameworks/libx.dylib", b"x")
        self.assertEqual(self.sign()[0], 1)

    def test_the_rehearsal(self):
        code, out = self.script("sign.sh", "--rehearse", self.app)
        self.assertEqual(code, 0, out)
        self.assertEqual([c[c.index("--sign") + 1] for c in self.signings()], ["-", "-", "-"])
        # With the certificate that is there already, in place of the profile's.
        write(self.calls, b"")
        with open(self.cert, encoding="ascii") as f:
            cert = f.read()
        other = f"{self.dir}/other.pem"
        self.openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=other", "-days", "2",
                     "-keyout", f"{self.dir}/other.key", "-out", other)
        with open(other, encoding="ascii") as f:
            write(f"{self.dir}/all.pem", f.read() + cert)
        keychain = {"SIGNING_KEYCHAIN": "k", "CERTIFICATES": f"{self.dir}/all.pem", "APPLE_TEAM_ID": TEAM}
        code, out = self.script("sign.sh", "--rehearse", self.app, IOS_SIGN_IDENTITY=self.sha1, **keychain)
        self.assertEqual(code, 0, out)
        self.assertNotIn(self.sha1, out)
        self.assertEqual({c[c.index("--sign") + 1] for c in self.signings()}, {self.sha1})
        code, out = self.script("sign.sh", "--rehearse", self.app, IOS_SIGN_IDENTITY="0" * 40, **keychain)
        self.assertEqual(code, 1, out)
        code, out = self.script("sign.sh", "--rehearse", self.app, BROKEN="changed")
        self.assertEqual(code, 1, out)

    def test_the_gates_script(self):
        given = {"VERSION": "0.7.0", "IOS_BUILD_RUN": "12", "GITHUB_RUN_ATTEMPT": "2"}
        code, out = self.script("check-app.sh", self.app, **given)
        self.assertEqual(code, 0, out)
        self.assertEqual(self.script("check-app.sh", self.app, **{**given, "VERSION": "0.7.1"})[0], 1)
        os.remove(f"{self.app}/Frameworks/RustketKit.framework/RustketKit")
        self.assertEqual(self.script("check-app.sh", self.app, **given)[0], 1)

    def test_an_ipa_that_lost_something(self):
        payload = f"{self.dir}/Payload"
        shutil.copytree(self.app, f"{payload}/Rustket.app")
        for name in ("embedded.mobileprovision", "_CodeSignature/CodeResources"):
            write(f"{payload}/Rustket.app/{name}", b"x")
        ipa = f"{self.dir}/x.ipa"

        def pack():
            if os.path.exists(ipa):
                os.remove(ipa)
            subprocess.run(["zip", "-qryX", ipa, "Payload"], cwd=self.dir, check=True)

        check = ios_app.check_ipa
        pack()
        self.assertEqual(check(ipa, payload), [])
        os.chmod(f"{payload}/Rustket.app/Rustket", 0o644)
        self.assertEqual(len(check(ipa, payload)), 1)
        os.chmod(f"{payload}/Rustket.app/Rustket", 0o755)
        write(f"{payload}/Rustket.app/Assets.car", b"y")
        self.assertEqual(len(check(ipa, payload)), 1)
        write(f"{payload}/Rustket.app/more", b"y")
        self.assertEqual(len(check(ipa, payload)), 2)
        os.remove(f"{payload}/Rustket.app/embedded.mobileprovision")
        pack()
        self.assertEqual(len(check(ipa, payload)), 1)


if __name__ == "__main__":
    unittest.main()
