#!/usr/bin/env bash
# Builds and tests RustketKit (mobile/ios/Package.swift), the iOS app without its views, on the
# real Rust library of this host.
#
# usage: dev/ios-kit.sh [test|build|lint|ios] [arguments of swift test or swift build]
#   test   (default) cargo build, the bindings, the mock server, swift test
#   build  the same without running the tests
#   ios    compiles the Kit for iOS 17, device and simulator (macOS with Xcode)
#   lint   swift format lint over the Swift files of mobile/ios
#
# env: RUSTKET_CARGO_FLAGS (default empty; CI passes --locked), CARGO_TARGET_DIR (default
# <repo>/target), RUSTKET_TEST_SERVER (switches the live flow on), RUSTKET_SWIFT_HOST=1 (outside
# macOS: use the swift on PATH instead of the container), RUSTKET_SWIFT_IMAGE (another image for
# the container).
#
# Written for the bash 3.2 that macOS ships: no mapfile, and empty arrays are expanded with
# ${a[@]+"${a[@]}"} because of set -u.
set -euo pipefail

die() {
    echo "ios-kit.sh: $*" >&2
    exit 1
}

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ios="$root/mobile/ios"
kit="$ios/build/kit"
host="$(uname -s)"

command="${1:-test}"
[ $# -eq 0 ] || shift
case "$command" in
test | build | lint | ios) ;;
*) die "unknown command $command (test, build, lint or ios)" ;;
esac

if [ "$host" != "Darwin" ] && [ "${RUSTKET_SWIFT_HOST:-}" != "1" ]; then
    # The container way: a `swift` on PATH that runs in the container, for the rest of this script
    # and for nothing else. Cargo, the bindings and the mock server run on the host, which must
    # have the image's glibc or an older one (Ubuntu 24.04).
    [ "$command" != "ios" ] || die "ios needs macOS with Xcode"
    command -v docker >/dev/null 2>&1 || die "docker not found on PATH; with Swift on PATH set RUSTKET_SWIFT_HOST=1"
    # The digest is the index of all architectures; docker run downloads the image when it is missing.
    image="${RUSTKET_SWIFT_IMAGE:-swift:6.3.3-noble@sha256:d537278870c89bf370127584b7953f11885b9255b64970e681f7473a7cebfbc6}"
    mkdir -p "$kit/container/bin" "$kit/container/home"
    # The checkout keeps its own path (the tests find files by #filePath, the linker and the rpath
    # name build/kit/lib) and the files written into it keep their owner. A variable named without
    # a value is passed on when it is set. Docker's own configuration can put a proxy into every
    # container, so the variables are taken out inside, too.
    container=(
        docker run --rm --init --network host --user "$(id -u):$(id -g)"
        --mount "type=bind,source=$root,target=$root"
        --mount "type=bind,source=/etc/ssl/certs,target=/etc/ssl/certs,readonly"
        --env "HOME=$kit/container/home"
        --env NO_PROXY --env no_proxy --env RUSTKET_MOCK --env RUSTKET_TEST_SERVER
    )
    without_proxy=(
        env -u HTTP_PROXY -u HTTPS_PROXY -u ALL_PROXY -u http_proxy -u https_proxy -u all_proxy
    )
    {
        echo '#!/usr/bin/env bash'
        echo '# Written by dev/ios-kit.sh.'
        echo 'case "${1:-}" in build | test) set -- "$1" -j 4 "${@:2}" ;; esac'
        printf 'exec'
        printf ' %q' "${container[@]}"
        printf ' --workdir "$PWD"'
        printf ' %q' "$image" "${without_proxy[@]}"
        printf ' swift "$@"\n'
    } >"$kit/container/swift-$$"
    chmod +x "$kit/container/swift-$$"
    # In one step: another run may be starting the old one.
    mv -f "$kit/container/swift-$$" "$kit/container/bin/swift"
    export PATH="$kit/container/bin:$PATH"
fi

command -v swift >/dev/null 2>&1 || die "swift not found on PATH"

lint() {
    local files=() file
    while IFS= read -r -d '' file; do
        files+=("${file#"$ios"/}")
    done < <(find "$ios" -name build -prune -o -name .swiftpm -prune -o -name '*.xcodeproj' -prune -o \
        -name '*.swift' ! -name L10n.swift ! -path '*/RustketKitTests/Generated/*' -print0)
    cd "$ios"
    swift format lint --strict --configuration .swift-format "${files[@]}"
    echo "==> Lint: ${#files[@]} files pass"
}

if [ "$command" = "lint" ]; then
    [ $# -eq 0 ] || die "lint takes no arguments"
    lint
    exit 0
fi

command -v cargo >/dev/null 2>&1 || die "cargo not found on PATH"

cargo_flags=()
if [ -n "${RUSTKET_CARGO_FLAGS:-}" ]; then
    case "$RUSTKET_CARGO_FLAGS" in
    *$'\n'*) die "RUSTKET_CARGO_FLAGS must be a single line" ;;
    esac
    read -r -a cargo_flags <<<"$RUSTKET_CARGO_FLAGS"
fi
# A build for a named target goes to another folder, and the tests would run on an old library.
for flag in ${cargo_flags[@]+"${cargo_flags[@]}"}; do
    case "$flag" in
    --target | --target=*) die "RUSTKET_CARGO_FLAGS must not name a --target" ;;
    esac
done
unset CARGO_BUILD_TARGET

target_dir="${CARGO_TARGET_DIR:-$root/target}"
case "$target_dir" in
/*) ;;
*) target_dir="$root/$target_dir" ;;
esac

if [ "$host" = "Darwin" ]; then
    library=librustket_ffi.dylib
    export MACOSX_DEPLOYMENT_TARGET=14.0
else
    library=librustket_ffi.so
fi

# Replaces $2 with $1 only when they differ, so that nothing compiles again for no reason.
put() {
    if cmp -s "$1" "$2"; then
        rm -f "$1"
    else
        mv -f "$1" "$2"
    fi
}

# One folder per run: different commands may run side by side, but not the same one twice.
work="$kit/work-$$"
mock_pid=

# Sends $1 to the programs still running, except the mock server to their whole groups. The ids come
# from bash's own jobs: one that has ended may belong to somebody else by now.
stop_programs() {
    local pid
    for pid in $(jobs -rp); do
        if [ "$pid" = "$mock_pid" ]; then
            kill -TERM "$pid" 2>/dev/null || true
        else
            kill "-$1" -- "-$pid" 2>/dev/null || true
        fi
    done
}

finish() {
    # From here a second signal ends the script at once.
    trap - HUP INT TERM
    local waited=0
    # Without bash's lines about the programs that a signal ended.
    {
        # INT: on it swift test also ends the test process, which has a group of its own.
        stop_programs INT
        while [ -n "$(jobs -rp)" ] && [ "$waited" -lt 100 ]; do
            waited=$((waited + 1))
            sleep 0.1
        done
        # A script started with INT ignored hands that on to its programs.
        stop_programs TERM
        wait
    } 2>/dev/null
    rm -rf "$work"
}
trap finish EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

# Runs a function that ends in exec and waits for it. In the foreground bash would answer a signal
# only after the program has ended. With job control on (set -m) the program leads a process group
# of its own, which holds what it starts too; a group in the background must not read the terminal.
run() {
    local code=0 pid
    set -m
    "$@" </dev/null &
    pid=$!
    set +m
    wait "$pid" || code=$?
    return "$code"
}

cargo_build() {
    cd "$root"
    exec cargo build --profile dev --target-dir "$target_dir" ${cargo_flags[@]+"${cargo_flags[@]}"} "$@"
}

rust() {
    local packages=(-p rustket-ffi -p rustket-uniffi-bindgen)
    if [ -f "$root/crates/rustket-mock-rc/Cargo.toml" ]; then
        packages+=(-p rustket-mock-rc)
    fi
    echo "==> cargo build ${packages[*]}"
    run cargo_build "${packages[@]}"
    [ -f "$target_dir/debug/$library" ] || die "missing $target_dir/debug/$library"
}

bindings() {
    echo "==> Swift bindings"
    mkdir -p "$work" "$kit/lib" "$kit/RustketCore" "$kit/RustketCoreFFI"

    # Cargo names the dylib by a path with a hash in it, which can change under a test bundle
    # that is already linked: the copy goes by @rpath.
    cp "$target_dir/debug/$library" "$work/$library"
    if [ "$host" = "Darwin" ]; then
        install_name_tool -id "@rpath/$library" "$work/$library"
    fi
    put "$work/$library" "$kit/lib/$library"

    (cd "$root" && "$target_dir/debug/uniffi-bindgen" \
        generate --language swift --out-dir "$work" "$target_dir/debug/$library")
    local file
    for file in RustketCore.swift RustketCoreFFI.h; do
        [ -f "$work/$file" ] || die "the bindings generator did not write $file"
    done
    put "$work/RustketCore.swift" "$kit/RustketCore/RustketCore.swift"
    put "$work/RustketCoreFFI.h" "$kit/RustketCoreFFI/RustketCoreFFI.h"
    # The generated map names Darwin's modules, which Linux does not have.
    cat >"$work/module.modulemap" <<'MAP'
module RustketCoreFFI [system] {
    header "RustketCoreFFI.h"
    link "rustket_ffi"
    export *
}
MAP
    put "$work/module.modulemap" "$kit/RustketCoreFFI/module.modulemap"
}

mock() {
    unset RUSTKET_MOCK
    local program="$target_dir/debug/rustket-mock-rc" url_file="$work/mock-url" waited=0
    if [ ! -f "$root/crates/rustket-mock-rc/Cargo.toml" ]; then
        echo "==> No mock server in this checkout: the flows on it are skipped"
        return 0
    fi
    "$program" --url-file "$url_file" >"$kit/mock.log" 2>&1 &
    mock_pid=$!
    while [ ! -s "$url_file" ]; do
        kill -0 "$mock_pid" 2>/dev/null || die "the mock server ended at once, see $kit/mock.log"
        [ "$waited" -lt 200 ] || die "the mock server wrote no address within 10 s, see $kit/mock.log"
        waited=$((waited + 1))
        sleep 0.05
    done
    RUSTKET_MOCK="$(cat "$url_file")"
    export RUSTKET_MOCK
}

# The core's HTTP client takes a proxy from these variables and, on a Mac, from System Settings
# when they name none; only NO_PROXY keeps requests to this host away from both.
swift_kit() {
    local verb="$1"
    shift
    cd "$ios"
    exec env -u HTTP_PROXY -u HTTPS_PROXY -u ALL_PROXY -u http_proxy -u https_proxy -u all_proxy \
        NO_PROXY=127.0.0.1,localhost,::1 no_proxy=127.0.0.1,localhost,::1 \
        swift "$verb" --scratch-path build/kit/swiftpm \
        -Xlinker "-L$kit/lib" -Xlinker -rpath -Xlinker "$kit/lib" "$@"
}

# xcodebuild takes a project in the folder instead of the package, and xcodegen writes one into
# mobile/ios: the package is built through a folder of links to its parts.
ios() {
    [ "$host" = "Darwin" ] || die "ios needs macOS with Xcode"
    command -v xcodebuild >/dev/null 2>&1 || die "xcodebuild not found: install Xcode and run xcode-select"
    local stage="$kit/ios-package" part name device simulator failed=""
    rm -rf "$stage"
    mkdir -p "$stage/build/kit"
    for part in Package.swift RustketKit RustketKitTests; do
        ln -sn "$ios/$part" "$stage/$part"
    done
    for part in RustketCore RustketCoreFFI; do
        ln -sn "$kit/$part" "$stage/build/kit/$part"
    done
    echo "==> xcodebuild for iOS 17, device and simulator"
    # Groups of their own, as in run().
    set -m
    ios_one device 'generic/platform=iOS' "$@" </dev/null &
    device=$!
    ios_one simulator 'generic/platform=iOS Simulator' "$@" </dev/null &
    simulator=$!
    set +m
    wait "$device" || failed="device"
    wait "$simulator" || failed="$failed simulator"
    for name in device simulator; do
        grep -E '(warning|error):' "$kit/ios-$name.log" | grep -v '^note:' | sort -u || true
    done
    [ -z "$failed" ] || die "did not compile for: $failed (see $kit/ios-*.log)"
    echo "==> The Kit compiles for iOS 17"
}

ios_one() {
    local name="$1" destination="$2"
    shift 2
    cd "$kit/ios-package"
    exec xcodebuild build -scheme RustketKit -destination "$destination" \
        -derivedDataPath "$kit/ios-$name" CODE_SIGNING_ALLOWED=NO "$@" >"$kit/ios-$name.log" 2>&1
}

rust
bindings
case "$command" in
build) run swift_kit build --build-tests "$@" ;;
ios) ios "$@" ;;
test)
    mock
    echo "==> swift test"
    run swift_kit test "$@"
    ;;
esac
