#!/usr/bin/env bash
# Checks, signs and verifies the release APK and app bundle (docs/mobile.md, Releasing for
# Android). Used by .github/workflows/android-release.yml and mobile.yml.
#
#   release-artifacts.sh check  <apk> <aab>
#       Package, version name and code of both (equal to each other and to EXPECT_PACKAGE,
#       EXPECT_VERSION_NAME, EXPECT_VERSION_CODE when set), the APK's 16 KB alignment, the
#       LOAD alignment of the 64-bit libraries, the bundle's 16 KB page alignment setting and
#       the same libraries in both. With CHECK_RESULT=<file>, appends package=, version_name=
#       and version_code= lines to it (a step's GITHUB_OUTPUT).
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
# readelf (llvm-readelf of ANDROID_NDK_HOME when set), sha256sum.
set -euo pipefail

ABIS="arm64-v8a armeabi-v7a x86_64"
# armeabi-v7a is exempt from Play's 16 KB requirement.
ABIS_64="arm64-v8a x86_64"
LIB=librustket_ffi.so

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

cmd_check() {
    local apk="$1" aab="$2" tools badging pkg code name bpkg bcode bname
    need_file "$apk"
    need_file "$aab"
    tools="$(build_tools)"

    badging="$("$tools/aapt2" dump badging "$apk")"
    pkg="$(sed -n "s/^package: name='\([^']*\)'.*/\1/p" <<<"$badging")"
    code="$(sed -n "s/^package: .* versionCode='\([^']*\)'.*/\1/p" <<<"$badging")"
    name="$(sed -n "s/^package: .* versionName='\([^']*\)'.*/\1/p" <<<"$badging")"
    bundle_base_as_apk "$aab" "$TMP/base.apk"
    badging="$("$tools/aapt2" dump badging "$TMP/base.apk")"
    bpkg="$(sed -n "s/^package: name='\([^']*\)'.*/\1/p" <<<"$badging")"
    bcode="$(sed -n "s/^package: .* versionCode='\([^']*\)'.*/\1/p" <<<"$badging")"
    bname="$(sed -n "s/^package: .* versionName='\([^']*\)'.*/\1/p" <<<"$badging")"
    echo "APK: package $pkg, versionName $name, versionCode $code"
    echo "AAB: package $bpkg, versionName $bname, versionCode $bcode"
    [ -n "$pkg" ] && [ -n "$code" ] && [ -n "$name" ] || die "cannot read the APK's package and version"
    [ "$pkg" = "$bpkg" ] && [ "$code" = "$bcode" ] && [ "$name" = "$bname" ] \
        || die "the APK and the bundle differ in package or version"
    [ -z "${EXPECT_PACKAGE:-}" ] || [ "$pkg" = "$EXPECT_PACKAGE" ] \
        || die "package $pkg, expected $EXPECT_PACKAGE"
    [ -z "${EXPECT_VERSION_CODE:-}" ] || [ "$code" = "$EXPECT_VERSION_CODE" ] \
        || die "versionCode $code, expected $EXPECT_VERSION_CODE"
    [ -z "${EXPECT_VERSION_NAME:-}" ] || [ "$name" = "$EXPECT_VERSION_NAME" ] \
        || die "versionName $name, expected $EXPECT_VERSION_NAME"

    check_apk_alignment "$apk" "$tools"

    local tmp="$TMP" abi aligns readelf
    readelf="$(readelf_tool)"
    for abi in $ABIS; do
        unzip -p "$apk" "lib/$abi/$LIB" >"$tmp/apk-$abi.so"
        unzip -p "$aab" "base/lib/$abi/$LIB" >"$tmp/aab-$abi.so"
        [ -s "$tmp/apk-$abi.so" ] || die "lib/$abi/$LIB missing from $apk"
        [ "$(file_sha256 "$tmp/apk-$abi.so")" = "$(file_sha256 "$tmp/aab-$abi.so")" ] \
            || die "base/lib/$abi/$LIB of the bundle differs from the APK's"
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
        printf 'package=%s\nversion_name=%s\nversion_code=%s\n' "$pkg" "$name" "$code" >>"$CHECK_RESULT"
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

[ $# -ge 1 ] || { sed -n '2,22s/^# \{0,1\}//p' "$0" >&2; exit 2; }
cmd="$1"
shift
case "$cmd" in
    check) [ $# -eq 2 ] || die "check <apk> <aab>"; cmd_check "$@" ;;
    sign) [ $# -eq 4 ] || die "sign <apk> <aab> <signed apk> <signed aab>"; cmd_sign "$@" ;;
    verify) [ $# -eq 2 ] || die "verify <signed apk> <signed aab>"; cmd_verify "$@" ;;
    *) die "unknown command $cmd" ;;
esac
