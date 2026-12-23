#!/bin/sh
# Builds the Rust library for the Android app:
#   app/build/rustJniLibs/<abi>/librustket_ffi.so   arm64-v8a, armeabi-v7a, x86_64 (cargo ndk, API 26)
#   app/build/rustHostLib/librustket_ffi.{so,dylib} host debug build, for JVM unit tests
#   app/build/generated/uniffi/                       Kotlin bindings (io.github.sokolcloud.rustket.ffi)
#   app/build/generated/notices/THIRD-PARTY-NOTICES.txt  the app's third-party notices, an asset
#                                                     (packaging/notices.py --android; needs python3)
#
# Environment:
#   ANDROID_NDK_HOME        default: $ANDROID_HOME/ndk/27.0.12077973 (the Gradle task buildRust
#                           sets it from sdk.dir or ANDROID_HOME and ndkVersion)
#   RUSTKET_MOBILE_PROFILE  cargo profile of the Android libraries, default: mobile
#   RUSTKET_CARGO_FLAGS     extra cargo flags, e.g. --locked
#   CARGO_TARGET_DIR        honoured when set
set -eu

NDK_VERSION=27.0.12077973
ABIS="arm64-v8a armeabi-v7a x86_64"
PLATFORM=26

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo_root=$(CDPATH= cd -- "$script_dir/../.." && pwd)
app_build="$script_dir/app/build"

die() {
    echo "build-rust.sh: $*" >&2
    exit 1
}

# rustup installs per user; Gradle and IDEs often start without it on PATH.
if ! command -v cargo >/dev/null 2>&1 && [ -x "$HOME/.cargo/bin/cargo" ]; then
    PATH="$HOME/.cargo/bin:$PATH"
    export PATH
fi
command -v cargo >/dev/null 2>&1 || die "cargo not found (install Rust with rustup)"
command -v python3 >/dev/null 2>&1 \
    || die "python3 not found (it writes the third-party notices, packaging/notices.py)"
cargo ndk --version >/dev/null 2>&1 \
    || die "cargo-ndk not found (cargo install cargo-ndk --version 4.1.2 --locked)"

if [ -z "${ANDROID_NDK_HOME:-}" ]; then
    [ -n "${ANDROID_HOME:-}" ] || die "set ANDROID_NDK_HOME or ANDROID_HOME"
    ANDROID_NDK_HOME="$ANDROID_HOME/ndk/$NDK_VERSION"
fi
[ -f "$ANDROID_NDK_HOME/source.properties" ] \
    || die "no Android NDK at $ANDROID_NDK_HOME (install NDK $NDK_VERSION with the SDK manager)"
export ANDROID_NDK_HOME

profile=${RUSTKET_MOBILE_PROFILE:-mobile}
# Word splitting is intended: several flags may be given.
cargo_flags=${RUSTKET_CARGO_FLAGS:-}
target_dir=${CARGO_TARGET_DIR:-$repo_root/target}

cd "$repo_root"

# The Rust target of each ABI, for the notices.
rust_target() {
    case $1 in
        arm64-v8a) echo aarch64-linux-android ;;
        armeabi-v7a) echo armv7-linux-androideabi ;;
        x86_64) echo x86_64-linux-android ;;
        x86) echo i686-linux-android ;;
        *) die "no Rust target known for ABI $1" ;;
    esac
}

ndk_targets=
rust_targets=
for abi in $ABIS; do
    ndk_targets="$ndk_targets -t $abi"
    rust_targets="$rust_targets $(rust_target "$abi")"
done
echo "build-rust.sh: Android libraries ($ABIS, profile $profile)" >&2
# cargo ndk copies a library only when it is newer than the copy already there: start empty, so
# that a library built earlier (another profile or target directory) cannot stay behind.
rm -rf "$app_build/rustJniLibs"
# `rustc --crate-type cdylib`: only the library that ships. Cargo applies the profile's link-time
# optimisation to none of a package's crate types when `lib` is among them, as Cargo.toml has it.
# aws-lc-sys: its cc-based builder, no CMake needed. Set for the Android builds only, so the
# host build below shares its artifacts with plain `cargo test` runs.
# shellcheck disable=SC2086
AWS_LC_SYS_CMAKE_BUILDER=0 cargo ndk $ndk_targets -P "$PLATFORM" -o "$app_build/rustJniLibs" \
    rustc $cargo_flags -p rustket-ffi --lib --crate-type cdylib --profile "$profile"
for abi in $ABIS; do
    [ -f "$app_build/rustJniLibs/$abi/librustket_ffi.so" ] \
        || die "cargo ndk produced no $abi/librustket_ffi.so"
done

echo "build-rust.sh: third-party notices" >&2
rm -rf "$app_build/generated/notices"
mkdir -p "$app_build/generated/notices"
# shellcheck disable=SC2086
python3 -I "$repo_root/packaging/notices.py" --android $rust_targets \
    -o "$app_build/generated/notices/THIRD-PARTY-NOTICES.txt" \
    || die "packaging/notices.py failed"

echo "build-rust.sh: host library and Kotlin bindings" >&2
# shellcheck disable=SC2086
cargo build $cargo_flags -p rustket-ffi
host_lib=
for name in librustket_ffi.so librustket_ffi.dylib; do
    if [ -f "$target_dir/debug/$name" ]; then
        host_lib="$target_dir/debug/$name"
        break
    fi
done
[ -n "$host_lib" ] || die "no host librustket_ffi.so or .dylib in $target_dir/debug"
rm -rf "$app_build/rustHostLib"
mkdir -p "$app_build/rustHostLib"
cp "$host_lib" "$app_build/rustHostLib/"

# The generator runs cargo metadata in the current directory (the workspace root) to find
# crates/rustket-ffi/uniffi.toml. ktlint is not required: --no-format.
rm -rf "$app_build/generated/uniffi"
# shellcheck disable=SC2086
cargo run $cargo_flags -q -p rustket-uniffi-bindgen -- generate --language kotlin --no-format \
    --out-dir "$app_build/generated/uniffi" "$host_lib"
[ -f "$app_build/generated/uniffi/io/github/sokolcloud/rustket/ffi/rustket_ffi.kt" ] \
    || die "the bindings generator wrote no rustket_ffi.kt"
echo "build-rust.sh: done" >&2
