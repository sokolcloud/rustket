#!/usr/bin/env bash
# Builds the iOS static libraries of crates/rustket-ffi, generates the Swift
# bindings and assembles build/RustketCoreFFI.xcframework for project.yml.
#
# env: RUSTKET_MOBILE_PROFILE (default: mobile), RUSTKET_CARGO_FLAGS (default
# empty; CI passes --locked), CARGO_TARGET_DIR (default: <repo>/target).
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
for triple in "$device_triple" "$sim_triple"; do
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

# --print native-static-libs is only printed when rustc runs, so the device
# build always carries it (the extra argument is part of the fingerprint) and
# its output is kept in a log to repeat the line at the end.
native_log="$build/native-static-libs.log"
echo "==> cargo rustc --target $device_triple (profile $profile)"
cargo rustc ${cargo_flags[@]+"${cargo_flags[@]}"} -p rustket-ffi --lib --crate-type staticlib \
    --profile "$profile" --target "$device_triple" -- --print native-static-libs 2>&1 |
    tee "$native_log"

echo "==> cargo rustc --target $sim_triple (profile $profile)"
cargo rustc ${cargo_flags[@]+"${cargo_flags[@]}"} -p rustket-ffi --lib --crate-type staticlib \
    --profile "$profile" --target "$sim_triple"

device_lib="$target_dir/$device_triple/$profile_dir/librustket_ffi.a"
sim_lib="$target_dir/$sim_triple/$profile_dir/librustket_ffi.a"
[ -f "$device_lib" ] || die "missing $device_lib"
[ -f "$sim_lib" ] || die "missing $sim_lib"

echo "==> Swift bindings"
rm -rf "$bindgen_out" "$generated" "$headers"
mkdir -p "$bindgen_out" "$generated" "$headers"
cargo run -q ${cargo_flags[@]+"${cargo_flags[@]}"} -p rustket-uniffi-bindgen -- \
    generate --language swift --out-dir "$bindgen_out" "$device_lib"
for f in RustketCore.swift RustketCoreFFI.h RustketCoreFFI.modulemap; do
    [ -f "$bindgen_out/$f" ] || die "the bindings generator did not write $f"
done
mv "$bindgen_out/RustketCore.swift" "$generated/RustketCore.swift"
mv "$bindgen_out/RustketCoreFFI.h" "$headers/RustketCoreFFI.h"
# A library XCFramework only exposes a module map named module.modulemap.
mv "$bindgen_out/RustketCoreFFI.modulemap" "$headers/module.modulemap"
rm -rf "$bindgen_out"

echo "==> XCFramework"
rm -rf "$xcframework"
xcodebuild -create-xcframework \
    -library "$device_lib" -headers "$headers" \
    -library "$sim_lib" -headers "$headers" \
    -output "$xcframework"

echo "==> Done"
echo "Swift bindings: $generated/RustketCore.swift"
echo "XCFramework:    $xcframework"
if grep -q 'native-static-libs' "$native_log"; then
    echo "Native libraries the static library needs ($device_triple):"
    grep 'native-static-libs' "$native_log"
else
    echo "rustc printed no native-static-libs line (the device library was up to date);"
    echo "remove $device_lib and run again to see it."
fi
