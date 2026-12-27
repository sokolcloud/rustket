#!/usr/bin/env bash
# Checks, signs and verifies the release APK and app bundle (docs/mobile.md, Releasing for
# Android). Used by .github/workflows/android-release.yml and mobile.yml.
#
#   release-artifacts.sh check  <apk> <aab>
#       Package, version name and code of both (equal to each other and to EXPECT_PACKAGE,
#       EXPECT_VERSION_NAME, EXPECT_VERSION_CODE when set), neither of them debuggable, the
#       revision both record (the manifest entry io.github.sokolcloud.rustket.revision under
#       <application>: equal, and EXPECT_REVISION when set), the APK's 16 KB alignment, the
#       LOAD alignment of the 64-bit libraries, no Firebase start-up provider in either manifest
#       (the app sets Firebase up itself, when it needs it), exactly the permissions and the
#       exported components listed below in both manifests (PERMISSIONS, EXPORTED; a new one is
#       added there on purpose, not by a library), the bundle's 16 KB page alignment
#       setting, the same libraries in both, one GNU build ID in each library and the same one
#       in its symbol file in the bundle (which has a .symtab and the library's machine), the
#       third-party notices (assets/THIRD-PARTY-NOTICES.txt in both, equal, with the shape
#       packaging/notices.py --android gives them: its title, Rust crates, Android library
#       families, the Apache license text). With CHECK_RESULT=<file>, appends package=,
#       version_name=, version_code= and revision= (empty for a build without one) lines to it
#       (a step's GITHUB_OUTPUT).
#   release-artifacts.sh sign   <apk> <aab> <signed apk> <signed aab>
#       Signs the APK with apksigner (v2 and v3) and the bundle with jarsigner, with the key
#       RUSTKET_ANDROID_KEY_ALIAS of the PKCS12 keystore RUSTKET_ANDROID_KEYSTORE; passwords
#       RUSTKET_ANDROID_KEYSTORE_PASSWORD and RUSTKET_ANDROID_KEY_PASSWORD (default: the
#       keystore's). The tools read the passwords from the environment, never from an argument.
#   release-artifacts.sh verify <signed apk> <signed aab>
#       Both signatures valid, one signer, APK schemes v2 and v3, the APK still 16 KB aligned,
#       and both certificates' SHA-256 equal to EXPECT_CERT_SHA256 (hex, colons optional).
#
# Tools: the newest Android build-tools (or 36.0.0) of ANDROID_HOME, the JDK, python3, unzip,
# readelf (GNU, or llvm-readelf of ANDROID_NDK_HOME when set), sha256sum.
set -euo pipefail

ABIS="arm64-v8a armeabi-v7a x86_64"
# armeabi-v7a is exempt from Play's 16 KB requirement.
ABIS_64="arm64-v8a x86_64"
LIB=librustket_ffi.so
# The symbol files AGP puts into the bundle for Play.
SYMBOLS=BUNDLE-METADATA/com.android.tools.build.debugsymbols
REVISION_ENTRY=io.github.sokolcloud.rustket.revision
# Written by build-rust.sh with packaging/notices.py --android.
NOTICES=assets/THIRD-PARTY-NOTICES.txt
NOTICES_TITLE="Third-party software in Rustket for Android"
# Every permission the app asks for (the last three through Firebase Messaging and androidx.core,
# whose own receiver permission the app also declares, for its own signature only).
OWN_RECEIVER_PERMISSION=io.github.sokolcloud.rustket.DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION
PERMISSIONS="uses android.permission.INTERNET
uses android.permission.ACCESS_NETWORK_STATE
uses android.permission.POST_NOTIFICATIONS
uses android.permission.RUN_USER_INITIATED_JOBS
uses android.permission.WAKE_LOCK
uses com.google.android.c2dm.permission.RECEIVE
uses $OWN_RECEIVER_PERMISSION
declares $OWN_RECEIVER_PERMISSION signature"
# Every component other apps can reach, with the permission a caller needs: the app's
# activities (the launcher and rocketchat:// links; the Share menu), Firebase's receiver of pushes
# (only Google Play services hold its permission) and androidx's profile installer (only the
# system's shell).
EXPORTED="activity io.github.sokolcloud.rustket.MainActivity open to all
activity io.github.sokolcloud.rustket.ShareActivity open to all
receiver com.google.firebase.iid.FirebaseInstanceIdReceiver behind com.google.android.c2dm.permission.SEND
receiver androidx.profileinstaller.ProfileInstallReceiver behind android.permission.DUMP"

die() {
    echo "::error::release-artifacts: $*" >&2
    exit 1
}

build_tools() {
    local bt="${ANDROID_HOME:?ANDROID_HOME is not set}/build-tools"
    if [ -x "$bt/36.0.0/apksigner" ]; then
        echo "$bt/36.0.0"
    else
        local newest
        newest="$(find "$bt" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -1)"
        [ -n "$newest" ] || die "no build-tools under $bt"
        echo "$newest"
    fi
}

readelf_tool() {
    local llvm="${ANDROID_NDK_HOME:-}/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-readelf"
    if [ -n "${ANDROID_NDK_HOME:-}" ] && [ -x "$llvm" ]; then
        echo "$llvm"
    else
        command -v readelf || die "no readelf"
    fi
}

# The base module of a bundle as a proto-format APK (manifest and resource table at its
# root), which aapt2 reads like an APK.
bundle_base_as_apk() {
    python3 -I - "$1" "$2" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as aab, zipfile.ZipFile(sys.argv[2], "w") as out:
    out.writestr("AndroidManifest.xml", aab.read("base/manifest/AndroidManifest.xml"))
    out.writestr("resources.pb", aab.read("base/resources.pb"))
PY
}

# aapt2 prints the manifest's strings unescaped, so a line break in one could add lines to its
# dumps: a manifest with one is refused. aapt2's dump of the string pool counts the strings in its
# first line, then prints one line per string.
no_line_breaks() {
    local count lines
    # Counted through a pipe: a command substitution would drop the line breaks that end the
    # last string.
    lines="$("$1/aapt2" dump xmlstrings --file AndroidManifest.xml "$2" | wc -l)" \
        || die "aapt2 cannot read the manifest of $3"
    count="$("$1/aapt2" dump xmlstrings --file AndroidManifest.xml "$2" \
        | sed -n '1s/^String pool of [0-9]* unique .* strings, \([0-9]*\) entries .*/\1/p')" \
        || die "aapt2 cannot read the manifest of $3"
    [ -n "$count" ] || die "cannot read the string pool of the manifest of $3"
    [ "$count" -eq "$((lines - 1))" ] || die "the manifest of $3 has a string with a line break"
}

# The app's manifest removes Firebase's start-up provider; a library must not bring it back.
no_firebase_provider() {
    local strings
    strings="$("$1/aapt2" dump xmlstrings --file AndroidManifest.xml "$2")" \
        || die "aapt2 cannot read the manifest of $3"
    if grep -q 'FirebaseInitProvider' <<<"$strings"; then
        die "the manifest of $3 has Firebase's start-up provider (FirebaseInitProvider)"
    fi
}

# The manifest's permissions and exported components as lines of the form of PERMISSIONS and
# EXPORTED ("permission <line>", "component <line>"). A component counts as exported unless its
# android:exported is a plain false, or it is absent and the component has no intent filter;
# one whose name or permission is not text shows as such and so matches no expected line.
manifest_surface() {
    "$1/aapt2" dump xmltree --file AndroidManifest.xml "$2" | awk '
        function value(line) {
            if (line ~ /^ *A: [^"]*\)="[^"]*" \(Raw: "[^"]*"\)$/) {
                line = substr(line, index(line, "\"") + 1)
                return substr(line, 1, index(line, "\"") - 1)
            }
            sub(/^[^=]*\)=/, "", line)
            return "(not text) " line
        }
        function flush_permission() {
            if (el ~ /^uses-permission/) print "permission uses " name
            if (el ~ /^permission/) print "permission declares " name " " (level ~ /^0x0*2$/ ? "signature" : "protection level " level)
        }
        function flush_component() {
            if (kind && (exported == "" ? filter : exported !~ /^(false|0x0+)$/))
                print "component " kind " " cname " " (guard == "" ? "open to all" : "behind " guard)
            kind = ""
        }
        /^ *A: / {
            # A bundle gives a number or a boolean its source text too.
            v = $0; if (v !~ /="/) sub(/ \(Raw: "[^"]*"\)$/, "", v)
            if (index($0, "/res/android:name(0x01010003)=")) { name = value($0); if (own) cname = name }
            else if (index($0, "/res/android:protectionLevel(0x01010009)=")) { sub(/^[^=]*=/, "", v); level = v }
            else if (own && index($0, "/res/android:exported(0x01010010)=")) { sub(/^[^=]*=/, "", v); exported = v }
            else if (own && index($0, "/res/android:permission(0x01010006)=")) guard = value($0)
            next
        }
        $1 == "E:" {
            flush_permission()
            el = $2; sub(/^.*:/, "", el)
            name = ""; level = "none"; own = 0
            if (el == "intent-filter") filter = 1
            if (el ~ /^(activity|activity-alias|service|receiver|provider)$/) {
                flush_component()
                kind = el; own = 1; cname = ""; exported = ""; guard = ""; filter = 0
            }
        }
        END { flush_permission(); flush_component() }'
}

# manifest_surface equals the lists: every line more, and every one less, is named, then it fails.
check_surface() {
    local tools="$1" file="$2" shown="$3" surface kind what found expected more less differs=""
    surface="$(manifest_surface "$tools" "$file")" || die "cannot read the manifest of $shown"
    for kind in permission component; do
        found="$(sed -n "s/^$kind //p" <<<"$surface" | LC_ALL=C sort)"
        if [ "$kind" = permission ]; then
            expected="$PERMISSIONS" what="permission"
        else
            expected="$EXPORTED" what="exported component"
        fi
        expected="$(LC_ALL=C sort <<<"$expected")"
        more="$(LC_ALL=C comm -13 <(echo "$expected") <(echo "$found"))"
        less="$(LC_ALL=C comm -23 <(echo "$expected") <(echo "$found"))"
        [ -z "$more" ] || differs+="$(sed "s/^/not expected $what: /" <<<"$more")"$'\n'
        [ -z "$less" ] || differs+="$(sed "s/^/missing $what: /" <<<"$less")"$'\n'
    done
    [ -z "$differs" ] && return 0
    printf '%s' "$differs" >&2
    die "the permissions or exported components of $shown are not the expected ones ($(wc -l <<<"${differs%$'\n'}") above):" \
        "see where each comes from, then take it out of the app's manifest or change PERMISSIONS or EXPORTED in" \
        "mobile/android/release-artifacts.sh (docs/mobile.md, Releasing for Android)"
}

# Every manifest entry <meta-data android:name="$REVISION_ENTRY"> directly under <application>
# (the ones PackageManager keeps in ApplicationInfo.metaData), one per line as "entry:<value>",
# so that an empty value is a line too. Only the android:name and android:value attributes count
# (no_line_breaks first: a dump line is then one element or one attribute). A value counts as
# text only when aapt2 shows it as text without a quote whose raw form is the same; anything else
# is marked "(not text)". An android:resource beside the value is not looked at.
manifest_revisions() {
    "$1/aapt2" dump xmltree --file AndroidManifest.xml "$2" | awk -v entry="$REVISION_ENTRY" '
        function value(line,   v, n) {
            if (line ~ /^ *A: [^"]*\)="[^"]*" \(Raw: "[^"]*"\)$/) {
                v = substr(line, index(line, "\"") + 1)
                v = substr(v, 1, length(v) - 2)
                n = index(v, "\" (Raw: \"")
                if (substr(v, 1, n - 1) == substr(v, n + 9)) return substr(v, 1, n - 1)
            }
            if (line ~ /^ *A: [^"]*\)=""$/) return ""
            sub(/^[^=]*\)=/, "", line)
            return "(not text) " line
        }
        function flush() { if (meta && name == entry) print "entry:" val }
        # aapt2 prints the namespace declarations of an element (N:) where the element would
        # stand and the element 2 spaces further for each: its level is that of its first N:.
        $1 == "N:" { if (!ns) ns = match($0, /[^ ]/); next }
        $1 == "E:" {
            flush()
            # The parent is the nearest element above at a lower level.
            depth = ns ? ns : match($0, /[^ ]/); ns = 0
            while (top > 0 && at[top] >= depth) top--
            # PackageManager reads an element by its local name, whatever its namespace.
            el = $2; sub(/^.*:/, "", el)
            meta = (el == "meta-data" && top > 0 && element[top] == "application")
            top++; at[top] = depth; element[top] = el
            name = ""; val = ""; next
        }
        meta && /^ *A: http:\/\/schemas\.android\.com\/apk\/res\/android:name\(0x01010003\)=/ { name = value($0) }
        meta && /^ *A: http:\/\/schemas\.android\.com\/apk\/res\/android:value\(0x01010024\)=/ { val = value($0) }
        END { flush() }'
}

# The commit a file records: its 40 hex digits for "git:<id>", empty for "unknown" (a build
# without GITHUB_SHA). No entry under <application>, two entries there (whatever their values),
# or any other value (empty, a resource, not text) fails.
revision_of() {
    local values="$1" file="$2"
    [ -n "$values" ] || die "$file has no revision entry (meta-data $REVISION_ENTRY in its manifest)"
    [ "$(wc -l <<<"$values")" -eq 1 ] || die "$file has more than one revision entry ($REVISION_ENTRY)"
    values="${values#entry:}"
    if [[ "$values" =~ ^git:([0-9a-f]{40})$ ]]; then
        echo "${BASH_REMATCH[1]}"
    elif [ "$values" = unknown ]; then
        echo ""
    else
        die "$file: the revision entry ($REVISION_ENTRY) is neither git:<commit id> nor unknown: $values"
    fi
}

# The GNU build ID of an ELF file (readelf -n, GNU or LLVM) when it has exactly one.
build_id() {
    local ids
    ids="$("$1" -n "$2" | sed -n 's/^[[:space:]]*Build ID:[[:space:]]*//p')"
    [[ "$ids" =~ ^[0-9a-f]{40}$ ]] || return 1
    echo "$ids"
}

# The Machine: line of an ELF header (readelf -h, GNU or LLVM); fails when there is none.
elf_machine() {
    local header machine
    header="$("$1" -h "$2")" || return 1
    machine="$(sed -n 's/^[[:space:]]*Machine:[[:space:]]*//p' <<<"$header")"
    [ -n "$machine" ] || return 1
    echo "$machine"
}

# Prints "<enabled> <alignment>" of optimizations.uncompress_native_libraries in the bundle's
# BundleConfig.pb (bundletool's config.proto: BundleConfig.optimizations = 2,
# Optimizations.uncompress_native_libraries = 2, its enabled = 1 and alignment = 2, where
# PAGE_ALIGNMENT_16K = 2). Standard library only; bundletool itself is not on the runners.
bundle_native_config() {
    python3 -I - "$1" <<'PY'
import sys, zipfile

def varint(b, i):
    shift = value = 0
    while True:
        if i >= len(b):
            sys.exit("BundleConfig.pb: truncated")
        c = b[i]
        i += 1
        value |= (c & 0x7F) << shift
        shift += 7
        if not c & 0x80:
            return value, i

def fields(b):
    i, out = 0, {}
    while i < len(b):
        key, i = varint(b, i)
        number, wire = key >> 3, key & 7
        if wire == 0:
            value, i = varint(b, i)
        elif wire == 2:
            n, i = varint(b, i)
            value, i = b[i:i + n], i + n
        elif wire == 1:
            value, i = b[i:i + 8], i + 8
        elif wire == 5:
            value, i = b[i:i + 4], i + 4
        else:
            sys.exit("BundleConfig.pb: unexpected wire type %d" % wire)
        out[(number, wire)] = value
    return out

with zipfile.ZipFile(sys.argv[1]) as aab:
    config = fields(aab.read("BundleConfig.pb"))
optimizations = fields(config.get((2, 2), b""))
native = fields(optimizations.get((2, 2), b""))
print(native.get((1, 0), 0), native.get((2, 0), 0))
PY
}

# Upper-case hex without separators.
normalize_sha256() {
    tr -d ': \t\n' <<<"$1" | tr '[:lower:]' '[:upper:]'
}

file_sha256() {
    sha256sum <"$1" | cut -d' ' -f1
}

need_file() {
    [ -f "$1" ] || die "$1 does not exist"
}

# The third-party notices: in the APK and the bundle, byte-equal, with the generator's sections.
check_notices() {
    local apk="$1" aab="$2" tmp="$TMP" file crates
    unzip -p "$apk" "$NOTICES" >"$tmp/apk-notices.txt" 2>/dev/null || die "$NOTICES missing from $apk"
    unzip -p "$aab" "base/$NOTICES" >"$tmp/aab-notices.txt" 2>/dev/null \
        || die "base/$NOTICES missing from $aab"
    [ "$(file_sha256 "$tmp/apk-notices.txt")" = "$(file_sha256 "$tmp/aab-notices.txt")" ] \
        || die "base/$NOTICES of the bundle differs from the APK's"
    file="$tmp/apk-notices.txt"
    [ "$(head -n 1 "$file")" = "$NOTICES_TITLE" ] \
        || die "$NOTICES of $apk does not start with \"$NOTICES_TITLE\""
    crates="$(sed -n 's/^Rust crates (\([0-9]*\))$/\1/p' "$file" | head -n 1)"
    [ -n "$crates" ] && [ "$crates" -gt 0 ] || die "$NOTICES of $apk has no Rust crates section"
    grep -qE '^Android library families \([1-9][0-9]*\)$' "$file" \
        || die "$NOTICES of $apk has no Android library families section"
    # The license texts at the end, the Apache License among them: its heading there, and after
    # it the line that opens its terms.
    awk '/^Apache License 2\.0 \(Apache-2\.0\)$/ { heading = 1 }
         heading && /^ *TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION$/ { found = 1 }
         END { exit !found }' "$file" \
        || die "$NOTICES of $apk lacks the Apache License 2.0 text"
    echo "notices: $(wc -c <"$file") bytes, $crates Rust crates"
}

cmd_check() {
    local apk="$1" aab="$2" tools apk_badging badging pkg code name bpkg bcode bname
    need_file "$apk"
    need_file "$aab"
    tools="$(build_tools)"

    apk_badging="$("$tools/aapt2" dump badging "$apk")"
    pkg="$(sed -n "s/^package: name='\([^']*\)'.*/\1/p" <<<"$apk_badging")"
    code="$(sed -n "s/^package: .* versionCode='\([^']*\)'.*/\1/p" <<<"$apk_badging")"
    name="$(sed -n "s/^package: .* versionName='\([^']*\)'.*/\1/p" <<<"$apk_badging")"
    bundle_base_as_apk "$aab" "$TMP/base.apk"
    badging="$("$tools/aapt2" dump badging "$TMP/base.apk")"
    bpkg="$(sed -n "s/^package: name='\([^']*\)'.*/\1/p" <<<"$badging")"
    bcode="$(sed -n "s/^package: .* versionCode='\([^']*\)'.*/\1/p" <<<"$badging")"
    bname="$(sed -n "s/^package: .* versionName='\([^']*\)'.*/\1/p" <<<"$badging")"
    echo "APK: package $pkg, versionName $name, versionCode $code"
    echo "AAB: package $bpkg, versionName $bname, versionCode $bcode"
    if grep -q '^application-debuggable' <<<"$apk_badging"; then die "$apk is debuggable"; fi
    if grep -q '^application-debuggable' <<<"$badging"; then die "$aab is debuggable"; fi
    [ -n "$pkg" ] && [ -n "$code" ] && [ -n "$name" ] || die "cannot read the APK's package and version"
    [ "$pkg" = "$bpkg" ] && [ "$code" = "$bcode" ] && [ "$name" = "$bname" ] \
        || die "the APK and the bundle differ in package or version"
    [ -z "${EXPECT_PACKAGE:-}" ] || [ "$pkg" = "$EXPECT_PACKAGE" ] \
        || die "package $pkg, expected $EXPECT_PACKAGE"
    [ -z "${EXPECT_VERSION_CODE:-}" ] || [ "$code" = "$EXPECT_VERSION_CODE" ] \
        || die "versionCode $code, expected $EXPECT_VERSION_CODE"
    [ -z "${EXPECT_VERSION_NAME:-}" ] || [ "$name" = "$EXPECT_VERSION_NAME" ] \
        || die "versionName $name, expected $EXPECT_VERSION_NAME"

    local rev brev
    no_line_breaks "$tools" "$apk" "$apk"
    no_line_breaks "$tools" "$TMP/base.apk" "$aab"
    no_firebase_provider "$tools" "$apk" "$apk"
    no_firebase_provider "$tools" "$TMP/base.apk" "$aab"
    check_surface "$tools" "$apk" "$apk"
    check_surface "$tools" "$TMP/base.apk" "$aab"
    echo "permissions and exported components: as expected"
    rev="$(revision_of "$(manifest_revisions "$tools" "$apk")" "$apk")"
    brev="$(revision_of "$(manifest_revisions "$tools" "$TMP/base.apk")" "$aab")"
    echo "revision: ${rev:-none (unknown)}"
    [ "$rev" = "$brev" ] \
        || die "the APK records revision ${rev:-unknown}, the bundle ${brev:-unknown}"
    if [ -n "${EXPECT_REVISION:-}" ]; then
        [[ "$EXPECT_REVISION" =~ ^[0-9a-f]{40}$ ]] || die "EXPECT_REVISION is not a commit id (40 lower-case hex digits)"
        [ "$rev" = "$EXPECT_REVISION" ] \
            || die "revision ${rev:-none (unknown)}, expected $EXPECT_REVISION"
    fi

    check_notices "$apk" "$aab"
    check_apk_alignment "$apk" "$tools"

    local tmp="$TMP" abi aligns readelf id sym_id out machine sym_machine
    readelf="$(readelf_tool)"
    for abi in $ABIS; do
        unzip -p "$apk" "lib/$abi/$LIB" >"$tmp/apk-$abi.so"
        unzip -p "$aab" "base/lib/$abi/$LIB" >"$tmp/aab-$abi.so"
        [ -s "$tmp/apk-$abi.so" ] || die "lib/$abi/$LIB missing from $apk"
        [ "$(file_sha256 "$tmp/apk-$abi.so")" = "$(file_sha256 "$tmp/aab-$abi.so")" ] \
            || die "base/lib/$abi/$LIB of the bundle differs from the APK's"
        # A crash report names each frame's library by its build ID, and Play matches it to
        # the symbol file by the same ID.
        if ! id="$(build_id "$readelf" "$tmp/apk-$abi.so")"; then
            die "lib/$abi/$LIB of $apk does not carry exactly one GNU build ID"
        fi
        echo "$abi build ID: $id"
        unzip -p "$aab" "$SYMBOLS/$abi/$LIB.sym" >"$tmp/aab-$abi.sym" 2>/dev/null \
            || die "$SYMBOLS/$abi/$LIB.sym missing from $aab"
        if ! sym_id="$(build_id "$readelf" "$tmp/aab-$abi.sym")"; then
            die "$SYMBOLS/$abi/$LIB.sym of $aab does not carry exactly one GNU build ID"
        fi
        [ "$sym_id" = "$id" ] \
            || die "$SYMBOLS/$abi/$LIB.sym of $aab has build ID $sym_id, the library $id"
        # A symbol file without symbols (a stripped copy, say after strip = "symbols" in the
        # profile) is of no use to Play.
        out="$("$readelf" -SW "$tmp/aab-$abi.sym")" || die "readelf cannot read $SYMBOLS/$abi/$LIB.sym of $aab"
        grep -q ' \.symtab ' <<<"$out" || die "$SYMBOLS/$abi/$LIB.sym of $aab has no .symtab section"
        machine="$(elf_machine "$readelf" "$tmp/apk-$abi.so")" \
            || die "cannot read the machine of lib/$abi/$LIB of $apk"
        sym_machine="$(elf_machine "$readelf" "$tmp/aab-$abi.sym")" \
            || die "cannot read the machine of $SYMBOLS/$abi/$LIB.sym of $aab"
        [ "$sym_machine" = "$machine" ] \
            || die "$SYMBOLS/$abi/$LIB.sym of $aab is for machine $sym_machine, the library for $machine"
    done
    for abi in $ABIS_64; do
        aligns="$("$readelf" -lW "$tmp/apk-$abi.so" | awk '$1 == "LOAD" { print $NF }' | sort -u)"
        echo "$abi LOAD alignment: $aligns"
        [ "$aligns" = 0x4000 ] || die "lib/$abi/$LIB: LOAD segments not aligned to 16 KB ($aligns)"
    done
    # Play builds the APKs it delivers from the bundle: they keep the libraries uncompressed
    # and 16 KB aligned only when the bundle says so.
    local native
    native="$(bundle_native_config "$aab")"
    echo "bundle uncompressNativeLibraries (enabled, alignment): $native"
    [ "$native" = "1 2" ] \
        || die "the bundle does not keep native libraries uncompressed and 16 KB aligned (enabled, alignment: $native; want 1 2)"
    if [ -n "${CHECK_RESULT:-}" ]; then
        printf 'package=%s\nversion_name=%s\nversion_code=%s\nrevision=%s\n' "$pkg" "$name" "$code" "$rev" >>"$CHECK_RESULT"
    fi
    echo "check: $apk and $aab are consistent"
}

check_apk_alignment() {
    local apk="$1" tools="$2" out abi
    if ! out="$("$tools/zipalign" -c -P 16 -v 4 "$apk")"; then
        echo "$out"
        die "zipalign -c -P 16 rejects $apk"
    fi
    for abi in $ABIS; do
        grep -qE "lib/$abi/$LIB \(OK" <<<"$out" \
            || die "lib/$abi/$LIB missing from $apk or not aligned"
    done
}

cmd_sign() {
    local apk="$1" aab="$2" out_apk="$3" out_aab="$4" tools tmp="$TMP"
    need_file "$apk"
    need_file "$aab"
    : "${RUSTKET_ANDROID_KEYSTORE:?not set}" "${RUSTKET_ANDROID_KEY_ALIAS:?not set}"
    [ -n "${RUSTKET_ANDROID_KEYSTORE_PASSWORD:-}" ] || die "RUSTKET_ANDROID_KEYSTORE_PASSWORD is not set"
    need_file "$RUSTKET_ANDROID_KEYSTORE"
    export RUSTKET_ANDROID_KEYSTORE_PASSWORD
    export RUSTKET_ANDROID_KEY_PASSWORD="${RUSTKET_ANDROID_KEY_PASSWORD:-$RUSTKET_ANDROID_KEYSTORE_PASSWORD}"
    tools="$(build_tools)"

    # apksigner keeps the entries where they are: align first (a no-op for AGP's output).
    "$tools/zipalign" -f -P 16 4 "$apk" "$tmp/aligned.apk"
    "$tools/apksigner" sign \
        --ks "$RUSTKET_ANDROID_KEYSTORE" --ks-type PKCS12 \
        --ks-key-alias "$RUSTKET_ANDROID_KEY_ALIAS" \
        --ks-pass env:RUSTKET_ANDROID_KEYSTORE_PASSWORD \
        --key-pass env:RUSTKET_ANDROID_KEY_PASSWORD \
        --v1-signing-enabled false --v2-signing-enabled true --v3-signing-enabled true \
        --v4-signing-enabled false \
        --out "$out_apk" "$tmp/aligned.apk"
    # The JAR signature Play expects on an uploaded bundle. No timestamp: nothing outside the
    # runner is contacted.
    # Its output names no secret; shown only when it fails (a wrong password or alias).
    local out
    if ! out="$(jarsigner -keystore "$RUSTKET_ANDROID_KEYSTORE" -storetype PKCS12 \
        -storepass:env RUSTKET_ANDROID_KEYSTORE_PASSWORD \
        -keypass:env RUSTKET_ANDROID_KEY_PASSWORD \
        -sigalg SHA256withRSA -digestalg SHA-256 \
        -signedjar "$out_aab" "$aab" "$RUSTKET_ANDROID_KEY_ALIAS" 2>&1)"; then
        echo "$out" >&2
        die "jarsigner could not sign $aab"
    fi
    echo "sign: wrote $out_apk and $out_aab"
}

cmd_verify() {
    local apk="$1" aab="$2" tools expect out signers apk_sha aab_sha jar
    need_file "$apk"
    need_file "$aab"
    [ -n "${EXPECT_CERT_SHA256:-}" ] || die "EXPECT_CERT_SHA256 is not set"
    expect="$(normalize_sha256 "$EXPECT_CERT_SHA256")"
    [[ "$expect" =~ ^[0-9A-F]{64}$ ]] || die "EXPECT_CERT_SHA256 is not a SHA-256 fingerprint"
    tools="$(build_tools)"

    out="$("$tools/apksigner" verify --verbose --print-certs "$apk")" \
        || { echo "$out"; die "apksigner rejects $apk"; }
    grep -qx 'Verified using v2 scheme (APK Signature Scheme v2): true' <<<"$out" || die "$apk: no v2 signature"
    grep -qx 'Verified using v3 scheme (APK Signature Scheme v3): true' <<<"$out" || die "$apk: no v3 signature"
    grep -qx 'Number of signers: 1' <<<"$out" || die "$apk: not exactly one signer"
    apk_sha="$(sed -n 's/^Signer #1 certificate SHA-256 digest: //p' <<<"$out")"
    apk_sha="$(normalize_sha256 "$apk_sha")"
    echo "APK certificate SHA-256: $apk_sha"

    out="$(jarsigner -verify -verbose "$aab" 2>&1)" || { echo "$out"; die "jarsigner rejects $aab"; }
    grep -q '^jar verified\.' <<<"$out" || { echo "$out" | tail -20; die "$aab is not a verified signed jar"; }
    # A modified entry fails jarsigner itself; an added one is only listed with "?". (AGP's own
    # bundle signature puts MANIFEST.MF after other entries, which jarsigner reports as
    # "not signed in JarInputStream": not an unsigned entry.)
    if grep -q 'This jar contains unsigned entries' <<<"$out" || grep -qE '^[[:space:]]+\?[[:space:]]+[0-9]' <<<"$out"; then
        grep -E '^[[:space:]]+\?[[:space:]]+[0-9]' <<<"$out" | head -20
        die "$aab has unsigned entries"
    fi
    jar="$(keytool -printcert -jarfile "$aab")"
    signers="$(grep -c '^Signer #' <<<"$jar" || true)"
    [ "$signers" = 1 ] || die "$aab: $signers signers, expected 1"
    aab_sha="$(normalize_sha256 "$(sed -n 's/^[[:space:]]*SHA256: //p' <<<"$jar" | head -1)")"
    echo "AAB certificate SHA-256: $aab_sha"

    [ "$apk_sha" = "$aab_sha" ] || die "the APK and the bundle are signed with different certificates"
    [ "$apk_sha" = "$expect" ] \
        || die "the signing certificate $apk_sha is not the expected $expect (ANDROID_SIGNING_CERT_SHA256)"
    check_apk_alignment "$apk" "$tools"
    echo "verify: both signed with the expected certificate"
}

TMP="$(mktemp -d)"
trap 'rm -rf -- "$TMP"' EXIT

[ $# -ge 1 ] || { sed -n '2,31s/^# \{0,1\}//p' "$0" >&2; exit 2; }
cmd="$1"
shift
case "$cmd" in
    check) [ $# -eq 2 ] || die "check <apk> <aab>"; cmd_check "$@" ;;
    sign) [ $# -eq 4 ] || die "sign <apk> <aab> <signed apk> <signed aab>"; cmd_sign "$@" ;;
    verify) [ $# -eq 2 ] || die "verify <signed apk> <signed aab>"; cmd_verify "$@" ;;
    *) die "unknown command $cmd" ;;
esac
