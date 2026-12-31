#!/usr/bin/env bash
# Builds the iOS static libraries of crates/rustket-ffi, generates the Swift
# bindings and assembles build/RustketCoreFFI.xcframework for project.yml. With
# the device's slice it writes the app's third-party notices, too
# (build/notices/THIRD-PARTY-NOTICES.txt, packaging/notices.py --ios; needs
# python3); without it there are none, and the app is built without them. They
# are not in the library's cache of ios.yml.
#
# env: RUSTKET_IOS_SLICES (default "device sim"; "sim" builds only what the
# simulator needs, "device" only what a phone needs), RUSTKET_MOBILE_PROFILE
# (default: mobile), RUSTKET_CARGO_FLAGS (default empty; CI passes --locked),
# CARGO_TARGET_DIR (default: <repo>/target).
#
# Written for the bash 3.2 that macOS ships: no mapfile, and empty arrays are
# expanded with ${a[@]+"${a[@]}"} because of set -u.
set -euo pipefail

die() {
    echo "build-rust.sh: $*" >&2
    exit 1
}

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"

[ "$(uname -s)" = "Darwin" ] || die "needs macOS with Xcode (this host is $(uname -s))"
command -v xcodebuild >/dev/null 2>&1 || die "xcodebuild not found: install Xcode and run xcode-select"
command -v cargo >/dev/null 2>&1 || die "cargo not found on PATH"
command -v rustc >/dev/null 2>&1 || die "rustc not found on PATH"
command -v python3 >/dev/null 2>&1 || die "python3 not found (it writes the third-party notices)"

with_device=
with_sim=
for slice in ${RUSTKET_IOS_SLICES:-device sim}; do
    case "$slice" in
    device) with_device=1 ;;
    sim) with_sim=1 ;;
    *) die "RUSTKET_IOS_SLICES: unknown slice $slice (device, sim)" ;;
    esac
done
[ -n "$with_device$with_sim" ] || die "RUSTKET_IOS_SLICES names no slice (device, sim)"

profile="${RUSTKET_MOBILE_PROFILE:-mobile}"
cargo_flags=()
if [ -n "${RUSTKET_CARGO_FLAGS:-}" ]; then
    read -r -a cargo_flags <<<"$RUSTKET_CARGO_FLAGS"
fi

export IPHONEOS_DEPLOYMENT_TARGET=17.0
export AWS_LC_SYS_CMAKE_BUILDER=0

device_triple=aarch64-apple-ios
sim_triple=aarch64-apple-ios-sim

cd "$root"

sysroot="$(rustc --print sysroot)"
for triple in ${with_device:+"$device_triple"} ${with_sim:+"$sim_triple"}; do
    [ -d "$sysroot/lib/rustlib/$triple" ] ||
        die "Rust target $triple is not installed (rustup target add $triple)"
done

target_dir="${CARGO_TARGET_DIR:-$root/target}"
case "$target_dir" in
/*) ;;
*) target_dir="$root/$target_dir" ;;
esac

# Cargo puts the dev profile into "debug"; every other profile into its own name.
case "$profile" in
dev) profile_dir=debug ;;
*) profile_dir="$profile" ;;
esac

build="$here/build"
generated="$build/generated"
headers="$build/headers"
bindgen_out="$build/uniffi-out"
xcframework="$build/RustketCoreFFI.xcframework"
mkdir -p "$build"
# The notices are those of the library beside them, or none.
rm -rf "$build/notices"

# Asked for before the build: what changes while it runs may not be in the library.
sources="$("$here/core-sources.sh")"

native_log="$build/native-static-libs.log"
libraries=()
bindings_from=

# Builds the library of one slice; further arguments go to cargo rustc.
build_slice() {
    local triple="$1"
    shift
    echo "==> cargo rustc --target $triple (profile $profile)"
    cargo rustc ${cargo_flags[@]+"${cargo_flags[@]}"} -p rustket-ffi --lib --crate-type staticlib \
        --profile "$profile" --target "$triple" "$@"
}

# Puts the library of a built slice into the XCFramework.
add_slice() {
    local library="$target_dir/$1/$profile_dir/librustket_ffi.a"
    [ -f "$library" ] || die "missing $library"
    libraries+=(-library "$library" -headers "$headers")
    bindings_from="$library"
}

if [ -n "$with_device" ]; then
    # --print native-static-libs is only printed when rustc runs, so the device
    # build always carries it (the extra argument is part of the fingerprint) and
    # its output is kept in a log to repeat the line at the end.
    build_slice "$device_triple" -- --print native-static-libs 2>&1 | tee "$native_log"
    add_slice "$device_triple"
fi
if [ -n "$with_sim" ]; then
    build_slice "$sim_triple"
    add_slice "$sim_triple"
fi

echo "==> Swift bindings"
rm -rf "$bindgen_out" "$generated" "$headers"
mkdir -p "$bindgen_out" "$generated" "$headers"
cargo run -q ${cargo_flags[@]+"${cargo_flags[@]}"} -p rustket-uniffi-bindgen -- \
    generate --language swift --out-dir "$bindgen_out" "$bindings_from"
for f in RustketCore.swift RustketCoreFFI.h RustketCoreFFI.modulemap; do
    [ -f "$bindgen_out/$f" ] || die "the bindings generator did not write $f"
done
mv "$bindgen_out/RustketCore.swift" "$generated/RustketCore.swift"
mv "$bindgen_out/RustketCoreFFI.h" "$headers/RustketCoreFFI.h"
# A library XCFramework only exposes a module map named module.modulemap.
mv "$bindgen_out/RustketCoreFFI.modulemap" "$headers/module.modulemap"
rm -rf "$bindgen_out"

if [ -n "$with_device" ]; then
    echo "==> Third-party notices"
    mkdir "$build/notices"
    python3 -I "$root/packaging/notices.py" --ios "$device_triple" -o "$build/notices/THIRD-PARTY-NOTICES.txt" ||
        die "packaging/notices.py failed"
fi

echo "==> XCFramework"
rm -rf "$xcframework"
xcodebuild -create-xcframework "${libraries[@]}" -output "$xcframework"
# Last, and in a folder that was made anew: a build that stops halfway leaves none.
echo "$sources" >"$generated/core-sources.sha256"

echo "==> Done"
echo "Swift bindings: $generated/RustketCore.swift"
echo "XCFramework:    $xcframework"
if [ -z "$with_device" ]; then
    echo "Without the device's slice: only for the simulator."
elif grep -q 'native-static-libs' "$native_log"; then
    echo "Native libraries the static library needs ($device_triple):"
    grep 'native-static-libs' "$native_log"
else
    echo "rustc printed no native-static-libs line (the device library was up to date);"
    echo "remove $target_dir/$device_triple/$profile_dir/librustket_ffi.a and run again to see it."
fi
