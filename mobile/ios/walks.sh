#!/usr/bin/env bash
# Builds the app with its tests, runs the unit tests, and walks through the app in a simulator:
# forty-seven passes, each with its own look, text size and language, that leave pictures, accessibility
# trees and audit.txt.
#
# usage: mobile/ios/walks.sh [build|tests [kit|writing|room|others]|pass <1..47>|all]
#   build     xcodegen, then the app and all its tests (needs build-rust.sh to have run)
#   tests     the Kit's tests and the hosted ones; `kit`: the Kit's alone, `writing`: the hosted ones about writing in a
#             room, `room`: most of the others about a room, `others`: the hosted ones but these two (one Mac of ios.yml
#             has too little time for all)
#   pass <n>  1 to 3 up to a workspace, 4 to 6 its sign-in, 7 the sign-in in the browser and links,
#             8 to 10 its rooms, 11 finding one of them, 12 to 16 a room and its messages (15 and 16: with taps
#             on quotes and what lies in them),
#             17 what marks a room as read, 18 to 20 writing in a room, 21 what was typed and is not sent,
#             22 quotes and the menu of a message, 23 to 25 notifications,
#             26 to 28 what can be done with a message (27: when its room is left meanwhile), 29 and 30 its edit,
#             31 and 35 threads, 32 and 36 the card of a person and reports, 33 and 34 the pictures of messages,
#             37 and 38 the picture viewer, 39 and 41 the files of messages, 40 and 41 files that are sent,
#             42 to 45 the keys of encrypted messages, 46 and 47 writing in an encrypted room;
#             1, 4, 7, 8, 11, 12, 15, 17, 18, 21, 22, 23, 26, 29, 31 to 33, 37, 39, 40, 42, 43 and 46: light,
#             English; 2, 5, 9, 13, 19, 24, 27 and 47: dark, Russian (47 also in Thai at the largest text); 3, 6, 10,
#             14, 16, 20 and 25: light, Thai, the largest text; 28, 30, 34 to 36, 38, 41, 44 and 45: dark, Russian, the
#             largest text
#   all       (default) build, tests and every pass, also after one of them failed
#
# env: RUSTKET_SHOTS (the pictures' folder, default build/shots; the pass's own folder in it is
# emptied first), RUSTKET_SIMULATOR (a simulator's id, else pick-simulator.sh chooses),
# RUSTKET_MOCK_BIN (a built rustket-mock-rc, else cargo builds it, with CARGO_TARGET_DIR and
# RUSTKET_CARGO_FLAGS).
#
# The simulator is booted when it is shut down and stays running; its appearance and text size are
# put back. Logs and result bundles: build/walks-*. Before and after each of the passes 23 to 25 the app is deleted from
# the simulator, with its permission for notifications.
#
# Written for the bash 3.2 that macOS ships: no mapfile, and empty arrays are expanded with
# ${a[@]+"${a[@]}"} because of set -u.
set -euo pipefail

die() {
    echo "walks.sh: $*" >&2
    exit 1
}

ios="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$ios/../.." && pwd)"
build="$ios/build"

command="${1:-all}"
[ $# -eq 0 ] || shift
number=
part=
case "$command" in
build | all) ;;
tests)
    part="${1:-}"
    [ $# -eq 0 ] || shift
    case "$part" in
    "" | kit | writing | room | others) ;;
    *) die "tests takes kit, writing, room, others or nothing" ;;
    esac
    ;;
pass)
    number="${1:-}"
    [ $# -eq 0 ] || shift
    case "$number" in
    [1-9] | [123][0-9] | 4[0-7]) ;;
    *) die "pass needs a number from 1 to 47" ;;
    esac
    ;;
*) die "unknown command $command (build, tests, pass or all)" ;;
esac
[ $# -eq 0 ] || die "too many arguments"

[ "$(uname -s)" = "Darwin" ] || die "needs macOS with Xcode (this host is $(uname -s))"
command -v xcodebuild >/dev/null 2>&1 || die "xcodebuild not found: install Xcode and run xcode-select"

shots="${RUSTKET_SHOTS:-$build/shots}"
case "$shots" in
/*) ;;
*) shots="$PWD/$shots" ;;
esac

# A folder of this run, for the mock's address and what small programs answer.
work="$build/walks-$$"
mkdir -p "$work"
mock_pid=
simulator=
running=
appearance=
text_size=
bundle=io.github.sokolcloud.rustket
# The folder in which a walk of the notifications asks for what only the Mac can do, while such a pass runs.
pushes=
pushes_pid=

# Puts the simulator's look back. The values are forgotten only then: when a signal comes in
# between, `finish` does it again.
put_back() {
    [ -n "$appearance$text_size" ] || return 0
    local failed=
    xcrun simctl ui "$simulator" appearance "$appearance" || failed=1
    xcrun simctl ui "$simulator" content_size "$text_size" || failed=1
    if [ -n "$failed" ]; then
        echo "walks.sh: could not put back the simulator's appearance $appearance and text size $text_size" >&2
        return 1
    fi
    appearance=
    text_size=
}

# Sends $1 to the programs still running, except the mock server to their whole groups. The ids come
# from bash's own jobs: one that has ended may belong to somebody else by now.
stop_programs() {
    local pid
    for pid in $(jobs -rp); do
        if [ "$pid" = "$mock_pid" ]; then
            # In the background without a group of its own it ignores INT.
            kill "-${1/INT/TERM}" "$pid" 2>/dev/null || true
        else
            kill "-$1" -- "-$pid" 2>/dev/null || true
        fi
    done
}

# Waits for them at most $1 tenths of a second.
wait_programs() {
    local left="$1"
    while [ -n "$(jobs -rp)" ] && [ "$left" -gt 0 ]; do
        left=$((left - 1))
        sleep 0.1
    done
}

finish() {
    trap '' HUP INT TERM
    stop_programs INT
    put_back || true
    end_pushes || true
    # From here a second signal ends the script at once.
    trap - HUP INT TERM
    # Without bash's lines about the programs that a signal ended.
    {
        wait_programs 100
        # A script started with INT ignored hands that on to its programs.
        stop_programs TERM
        wait_programs 50
        stop_programs KILL
        wait
    } 2>/dev/null
    rm -rf "$work" ${running:+"$running"}
}
trap finish EXIT
# A signal cuts off what runs in the simulator: its file stays for the next run (boot_simulator).
trap 'running=; exit 129' HUP
trap 'running=; exit 130' INT
trap 'running=; exit 143' TERM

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

# Runs a short program and puts its output into `answer`.
answer=
ask() {
    answer=
    run "$@" >"$work/answer" || return 1
    answer="$(cat "$work/answer")"
}

simctl() {
    exec xcrun simctl "$@"
}

# The requests of the tests go to 127.0.0.1.
without_proxies() {
    exec env -u HTTP_PROXY -u HTTPS_PROXY -u ALL_PROXY -u NO_PROXY \
        -u http_proxy -u https_proxy -u all_proxy -u no_proxy "$@"
}

cargo_build() {
    cd "$root"
    exec cargo build --profile dev --target-dir "$target_dir" ${cargo_flags[@]+"${cargo_flags[@]}"} \
        -p rustket-mock-rc
}

start_mock() {
    [ -z "$mock_pid" ] || return 0
    local program="${RUSTKET_MOCK_BIN:-}" url_file="$work/mock-url" waited=0
    if [ -z "$program" ]; then
        command -v cargo >/dev/null 2>&1 || die "cargo not found on PATH (or set RUSTKET_MOCK_BIN)"
        cargo_flags=()
        if [ -n "${RUSTKET_CARGO_FLAGS:-}" ]; then
            case "$RUSTKET_CARGO_FLAGS" in
            *$'\n'*) die "RUSTKET_CARGO_FLAGS must be a single line" ;;
            esac
            read -r -a cargo_flags <<<"$RUSTKET_CARGO_FLAGS"
        fi
        # A build for a named target goes to another folder.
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
        echo "==> cargo build -p rustket-mock-rc"
        run cargo_build || die "the mock server does not build"
        program="$target_dir/debug/rustket-mock-rc"
    fi
    [ -x "$program" ] || die "no program $program"
    mock_server "$program" "$url_file" >"$build/walks-mock.log" 2>&1 &
    mock_pid=$!
    while [ ! -s "$url_file" ]; do
        kill -0 "$mock_pid" 2>/dev/null || die "the mock server ended at once, see $build/walks-mock.log"
        [ "$waited" -lt 200 ] || die "the mock server wrote no address within 10 s, see $build/walks-mock.log"
        waited=$((waited + 1))
        sleep 0.05
    done
    mock_url="$(cat "$url_file")"
}

mock_server() {
    # Every server it starts keeps files open.
    ulimit -n 4096 2>/dev/null || true
    without_proxies "$1" --url-file "$2"
}

pick_simulator() {
    [ -z "$simulator" ] || return 0
    if [ -n "${RUSTKET_SIMULATOR:-}" ]; then
        simulator="$RUSTKET_SIMULATOR"
    else
        ask "$ios/pick-simulator.sh" || die "no simulator"
        simulator="$answer"
    fi
}

# Boots the simulator. With $1 = afresh it is shut down before, and so it is when the last run on it was cut off:
# what that run had started in there may still be at work. A run ended by a signal leaves its file `running`.
boot_simulator() {
    pick_simulator
    echo "==> Simulator $simulator"
    local file="$build/walks-running-$simulator" cut=
    if [ "${1:-}" != afresh ] && [ -z "$running" ] && [ -e "$file" ]; then
        echo "==> The last run on it was cut off: it is booted afresh"
        set -- afresh
        cut=1
    fi
    [ "${1:-}" != afresh ] || run simctl shutdown "$simulator" || true
    running="$file"
    : >"$running"
    # -b boots it when it is shut down.
    run simctl bootstatus "$simulator" -b >"$build/walks-boot.log" 2>&1 || {
        tail -n 20 "$build/walks-boot.log" >&2
        die "the simulator does not boot, see $build/walks-boot.log"
    }
    # It may have the permission of a walk of the notifications. What such a run gave to launchd went with the boot.
    [ -z "$cut" ] || delete_app || echo "walks.sh: could not delete the app of that run" >&2
    # A new simulator would show the introduction of "slide to type" over the first keyboard.
    run simctl spawn "$simulator" defaults write com.apple.keyboard.preferences \
        DidShowContinuousPathIntroduction -bool true ||
        echo "walks.sh: could not switch off the keyboard's introduction" >&2
    # With a hardware keyboard, the Mac's, the simulator would put its own one away.
    run simctl spawn "$simulator" defaults write com.apple.keyboard.preferences \
        AutomaticMinimizationEnabled -bool false &&
        run simctl spawn "$simulator" defaults write com.apple.keyboard.preferences \
            HardwareKeyboardLastSeen -bool false ||
        echo "walks.sh: could not keep the keyboard on screen" >&2
}

# Lines of a log once each, without the path of the checkout and the tool that finds no AppIntents.
lines() {
    grep -E "$1" "$2" | grep -v 'appintentsmetadataprocessor' | sed "s|$ios/||g" | awk '!seen[$0]++' || true
}

xcode() {
    cd "$ios"
    without_proxies xcodebuild -project Rustket.xcodeproj -scheme Rustket \
        -destination "platform=iOS Simulator,id=$simulator" -derivedDataPath build/derived "$@"
}

generate() {
    cd "$ios"
    exec xcodegen generate
}

# The app builds and runs with the library of an earlier commit too.
check_library() {
    [ -d "$build/RustketCoreFFI.xcframework" ] || die "no Rust library: run mobile/ios/build-rust.sh first"
    local built
    built="$(cat "$build/generated/core-sources.sha256" 2>/dev/null || true)"
    [ "$built" = "$("$ios/core-sources.sh")" ] ||
        die "the Rust library was not built from the sources as they are now: run mobile/ios/build-rust.sh, then walks.sh build"
}

build_app() {
    local log="$build/walks-build.log"
    command -v xcodegen >/dev/null 2>&1 || die "xcodegen not found on PATH"
    pick_simulator
    echo "==> xcodegen generate"
    run generate >"$log" 2>&1 || {
        cat "$log" >&2
        die "xcodegen failed"
    }
    echo "==> xcodebuild build-for-testing"
    local code=0
    run xcode build-for-testing >>"$log" 2>&1 || code=$?
    lines '(warning|error): ' "$log"
    [ "$code" -eq 0 ] || die "the app does not build, see $log"
    echo "==> The app and its tests are built"
}

# Runs built tests under a name for the log and the result bundle, and tells what they gave.
# Further arguments go to xcodebuild; `extra` goes to its environment.
extra=()
run_tests() {
    local name="$1" code=0 ran failed skipped
    shift
    local log="$build/walks-$name.log" result="$build/walks-$name.xcresult"
    rm -rf "$result"
    echo "==> $name"
    # Its diagnostics of a failed test take minutes, and nobody reads them.
    run with_extra xcode test-without-building -parallel-testing-enabled NO \
        -collect-test-diagnostics never -resultBundlePath "$result" "$@" >"$log" 2>&1 || code=$?
    ran="$(grep -cE "^Test Case '.*' (passed|failed) \(" "$log" || true)"
    failed="$(grep -cE "^Test Case '.*' failed \(" "$log" || true)"
    skipped="$(grep -cE "^Test Case '.*' skipped \(" "$log" || true)"
    lines ' : Test skipped - ' "$log" | sed 's/^.*: -\[/    skipped: -[/'
    lines ': error: ' "$log" | sed 's/^/    /'
    if [ "$ran" -eq 0 ] || { [ "$code" -ne 0 ] && ! grep -q ': error: ' "$log"; }; then
        echo "    no failed check tells why; the end of the log:"
        # The sed of macOS 27 aborts on some lines of it.
        tail -n 60 "$log" | awk '{ print "    | " $0 }'
    fi
    echo "==> $name: $ran tests ran, $failed failed, $skipped skipped ($log, $result)"
    if [ "$code" -ne 0 ]; then
        echo "walks.sh: $name: xcodebuild failed ($code)" >&2
        return 1
    elif [ "$ran" -eq 0 ]; then
        echo "walks.sh: $name: no test ran" >&2
        return 1
    elif [ "$failed" -ne 0 ]; then
        return 1
    fi
}

with_extra() {
    export "TEST_RUNNER_RUSTKET_MOCK=$mock_url" ${extra[@]+"${extra[@]}"}
    "$@"
}

# The hosted tests about writing in a room. A class that is not here runs with the others.
writing="ComposedWord ComposerFit FailedRow KeptText LeaveDialogs QuestionGate RoomComposer RoomEndCovered
    RoomGrownField SecondTap WritingBound WritingComposer WritingEar WritingField WritingHeights WritingPage WritingTrial
    WritingWay"
# About a room, its messages and its threads: with the ones above about half of all the time. A new class that takes
# minutes goes where the sum is smaller.
room="KeysRoom Reaction RoomCovered RoomEdit RoomEnd RoomJump RoomPlace RoomQuoteBars RoomReading RoomReadingRandom
    RoomSlide RoomStack RoomThread RoomWay RowChange RowMenu SaveSheet SecretComposer TextPage ThreadListPage
    Timeline"

# $1: the part, empty for all of them.
unit_tests() {
    local name names how=-only-testing chosen=()
    extra=()
    case "$1" in
    "") chosen=(-only-testing:RustketKitTests -only-testing:RustketTests) ;;
    kit) chosen=(-only-testing:RustketKitTests) ;;
    others) chosen=(-only-testing:RustketTests) how=-skip-testing ;;
    esac
    case "$1" in
    writing) names=$writing ;;
    room) names=$room ;;
    others) names="$writing $room" ;;
    *) names= ;;
    esac
    for name in $names; do
        [ -f "$ios/RustketTests/${name}Tests.swift" ] || die "no tests called ${name}Tests"
        chosen+=("$how:RustketTests/${name}Tests")
    done
    tell_failure "tests${1:+-$1}" "${chosen[@]}"
}

# Does what the walks of the notifications ask for, each once, until it is stopped: files in the folder $1, answered by
# <name>.done with the exit code. It ends too when the script was killed. A notification's words are never told.
#   <name>.apns   a notification for the app
#   <name>.again  the app deleted and installed again, its environment taken back: the system asks for its permission anew
#   <name>.env    lines NAME=value, the environment of an app that the system starts from now on, in place of the last
serve_pushes() {
    local file name code
    while kill -0 "$$" 2>/dev/null && [ -d "$1" ]; do
        for file in "$1"/*.apns "$1"/*.again "$1"/*.env; do
            [ -e "$file" ] || continue
            name="${file%.*}"
            code=0
            case "$file" in
            *.apns) xcrun simctl push "$simulator" "$bundle" "$file" >/dev/null 2>&1 || code=$? ;;
            *.again) { take_environment "$1/names" && install_again; } >/dev/null 2>&1 || code=$? ;;
            *.env) give_environment "$file" "$1/names" >/dev/null 2>&1 || code=$? ;;
            esac
            [ "$code" -eq 0 ] || echo "walks.sh: ${file##*.} of a walk failed ($code)" >&2
            rm -f "$file"
            echo "$code" >"$name.part"
            mv "$name.part" "$name.done"
        done
        sleep 0.1
    done
}

install_again() {
    xcrun simctl uninstall "$simulator" "$bundle" &&
        xcrun simctl install "$simulator" "$build/derived/Build/Products/Debug-iphonesimulator/Rustket.app"
}

# From the file $1; the names are kept in $2. An app that a tap on a notification starts gets the environment of the
# simulator's launchd, and none from the test.
give_environment() {
    local line name
    take_environment "$2" || return 1
    # Not cut by `read`: it would drop a "=" at the very end of a value.
    while IFS= read -r line; do
        name="${line%%=*}"
        case "$line" in
        RUSTKET_UI_*=*) ;;
        *) return 1 ;;
        esac
        echo "$name" >>"$2"
        xcrun simctl spawn "$simulator" launchctl setenv "$name" "${line#*=}" </dev/null || return 1
    done <"$1"
}

# Takes back what `give_environment` has given, by the names in the file $1.
take_environment() {
    local name
    [ -e "$1" ] || return 0
    while read -r name; do
        xcrun simctl spawn "$simulator" launchctl unsetenv "$name" </dev/null || return 1
    done <"$1"
    rm -f "$1"
}

# Without the app there is no permission, no notification and no number on an icon.
delete_app() {
    xcrun simctl uninstall "$simulator" "$bundle" >/dev/null 2>&1 &&
        ! xcrun simctl get_app_container "$simulator" "$bundle" >/dev/null 2>&1
}

begin_pushes() {
    pushes="$work/pushes"
    rm -rf "$pushes"
    mkdir "$pushes" && delete_app || return 1
    set -m
    serve_pushes "$pushes" </dev/null &
    pushes_pid=$!
    set +m
}

# No other pass meets the permission or the environment. The folder is forgotten only then: when a signal comes in
# between, `finish` does it again.
end_pushes() {
    [ -n "$pushes" ] || return 0
    local failed=
    if [ -n "$pushes_pid" ]; then
        # Without bash's line about it.
        {
            kill -TERM -- "-$pushes_pid" || true
            wait "$pushes_pid" || true
        } 2>/dev/null
        pushes_pid=
    fi
    take_environment "$pushes/names" >/dev/null 2>&1 || failed=1
    delete_app || failed=1
    if [ -n "$failed" ]; then
        echo "walks.sh: could not take the app and its environment from the simulator" >&2
        return 1
    fi
    pushes=
}

# The simulator's present value of a setting, into `answer`.
setting() {
    ask simctl ui "$simulator" "$1" || return 1
    case "$answer" in
    "" | unknown | unsupported | *[!a-z-]*) return 1 ;;
    esac
}

# Whether the simulator shows the appearance $1 and the text size $2.
has_look() {
    local now
    setting appearance && now="$answer" && setting content_size && now="$now $answer" || now="an unknown look"
    [ "$now" = "$1 $2" ] || {
        echo "walks.sh: the simulator has $now, not $1 $2" >&2
        return 1
    }
}

# Gives the simulator the appearance $1 and the text size $2.
take_look() {
    run simctl ui "$simulator" appearance "$1" && run simctl ui "$simulator" content_size "$2" && has_look "$1" "$2"
}

# Whether the last run of the pass $1 ended before any test began, because the system did not start the program
# that holds the tests, or that program waited in vain for the simulator's accessibility, or it hung before it
# answered to Xcode. The app is not started then either, so this tells nothing about it.
runner_did_not_start() {
    local log="$build/walks-$1.log"
    local reasons='Failed to install or launch the test runner|The test runner failed to initialize for UI testing'
    reasons="$reasons|The test runner hung before establishing connection"
    ! grep -q "^Test Case '" "$log" && grep -qE "$reasons" "$log"
}

# The simulator's home screen: its process, how the one before it ended (0: none did since the boot, -11: by a crash) and
# its name, into `answer`.
home_screen() {
    ask simctl spawn "$simulator" launchctl list || return 1
    answer="$(awk '$3 == "com.apple.SpringBoard" { print $1, $2, $3 }' <<<"$answer")"
}

# Whether it has crashed since the boot. On iOS 26.5 Apple's automation for tests takes it down at times when a pass
# begins (`XCTAutomationSession`). The one that comes in its place is told of a turn and does not carry it out.
home_screen_crashed() {
    home_screen || return 1
    case "$answer" in
    *' -'[0-9]*' '*) ;;
    *) return 1 ;;
    esac
}

# As `run_tests`; after a failure with the home screen's line, which tells a phone that could not turn from an app that
# did not.
tell_failure() {
    run_tests "$@" && return 0
    home_screen || answer="no answer"
    echo "    home screen: $answer"
    return 1
}

# The tests in the log $1 that failed, by $2: `turn`: for no other reason than that the window did not turn, `else`: the
# others. As xcodebuild takes them.
failed_tests() {
    awk -v which="$2" '
        /: error: -\[/ {
            test = $0; sub(/^.*: error: -\[/, "", test); sub(/\].*$/, "", test)
            if (index($0, "the window does not turn")) turn[test] = 1; else other[test] = 1
        }
        /^Test Case .* failed \(/ {
            test = $0; sub(/^Test Case .-\[/, "", test); sub(/\].*$/, "", test); failed[test] = 1
        }
        END {
            for (test in failed) if ((which == "turn") == (test in turn && !(test in other))) {
                name = test; sub(/\./, "/", name); sub(/ /, "/", name); print name
            }
        }' "$1" | sort
}

# After a pass with an audit that did not end: the simulator's `testmanagerd` still counts at it, on a core of its
# own, and would do so until the simulator is shut down. The next test starts that program anew.
end_audits() {
    local pid
    grep -qE '\| (contrast|audit|a second try) \| .*(did not end|no answer in time)' "$1/audit.txt" 2>/dev/null || return 0
    ask simctl spawn "$simulator" launchctl list || return 0
    pid="$(awk '$3 == "com.apple.testmanagerd" { print $1 }' <<<"$answer")"
    case "$pid" in
    '' | *[!0-9]*) ;;
    *) kill -9 "$pid" 2>/dev/null || true ;;
    esac
}

pass() {
    local name look size walk one language folder old_appearance again only=()
    case "$1" in
    1) name=1-light-en look=light size=large walk=FirstStartWalk language=en ;;
    2) name=2-dark-ru look=dark size=large walk=GalleryWalk language=ru ;;
    3) name=3-largest-th look=light size=accessibility-extra-extra-extra-large walk=GalleryWalk language=th ;;
    4) name=4-signin-light-en look=light size=large walk=SignInWalk language=en ;;
    5) name=5-signin-dark-ru look=dark size=large walk=SignInGalleryWalk language=ru ;;
    6)
        name=6-signin-largest-th look=light size=accessibility-extra-extra-extra-large
        walk=SignInGalleryWalk language=th
        ;;
    7) name=7-browser-light-en look=light size=large walk=BrowserWalk language=en ;;
    8) name=8-rooms-light-en look=light size=large walk=RoomsWalk language=en ;;
    9) name=9-rooms-dark-ru look=dark size=large walk=RoomsGalleryWalk language=ru ;;
    10)
        name=10-rooms-largest-th look=light size=accessibility-extra-extra-extra-large
        walk=RoomsGalleryWalk language=th
        ;;
    11) name=11-find-light-en look=light size=large walk=FindWalk language=en ;;
    12) name=12-room-light-en look=light size=large walk=RoomWalk language=en ;;
    13)
        name=13-room-dark-ru look=dark size=large
        walk="RoomGalleryWalk RoomBlocksWalk" language=ru
        ;;
    14)
        name=14-room-largest-th look=light size=accessibility-extra-extra-extra-large
        walk=RoomGalleryWalk language=th
        ;;
    15)
        name=15-room-taps-light-en look=light size=large walk="RoomTapsWalk RoomQuotesWalk"
        language=en
        ;;
    16)
        name=16-blocks-largest-th look=light size=accessibility-extra-extra-extra-large
        walk="RoomBlocksWalk RoomQuotesWalk" language=th
        ;;
    17) name=17-reading-light-en look=light size=large walk=ReadingWalk language=en ;;
    18) name=18-write-light-en look=light size=large walk="WriteWalk WriteClosedWalk" language=en ;;
    19) name=19-write-dark-ru look=dark size=large walk=WriteGalleryWalk language=ru ;;
    20)
        name=20-write-largest-th look=light size=accessibility-extra-extra-extra-large
        walk=WriteGalleryWalk language=th
        ;;
    21) name=21-drafts-light-en look=light size=large walk=DraftWalk language=en ;;
    22) name=22-quote-light-en look=light size=large walk=QuoteWalk language=en ;;
    23) name=23-push-light-en look=light size=large walk=PushWalk language=en ;;
    24) name=24-push-dark-ru look=dark size=large walk=PushGalleryWalk language=ru ;;
    25)
        name=25-push-largest-th look=light size=accessibility-extra-extra-extra-large
        walk=PushGalleryWalk language=th
        ;;
    26) name=26-change-light-en look=light size=large walk=ChangeWalk language=en ;;
    27) name=27-left-dark-ru look=dark size=large walk=LeftWalk language=ru ;;
    28)
        name=28-change-largest-ru look=dark size=accessibility-extra-extra-extra-large
        walk=ChangeGalleryWalk language=ru
        ;;
    29) name=29-edit-light-en look=light size=large walk=EditWalk language=en ;;
    30)
        name=30-edit-largest-ru look=dark size=accessibility-extra-extra-extra-large
        walk=EditGalleryWalk language=ru
        ;;
    31) name=31-thread-light-en look=light size=large walk="ThreadWalk ThreadListWalk" language=en ;;
    32) name=32-people-light-en look=light size=large walk=PersonWalk language=en ;;
    33) name=33-pictures-light-en look=light size=large walk=PictureWalk language=en ;;
    34)
        name=34-pictures-largest-ru look=dark size=accessibility-extra-extra-extra-large
        walk=PictureGalleryWalk language=ru
        ;;
    35)
        name=35-thread-largest-ru look=dark size=accessibility-extra-extra-extra-large
        walk=ThreadGalleryWalk language=ru
        ;;
    36)
        name=36-people-largest-ru look=dark size=accessibility-extra-extra-extra-large
        walk=PersonGalleryWalk language=ru
        ;;
    37) name=37-viewer-light-en look=light size=large walk=ViewerWalk language=en ;;
    38)
        name=38-viewer-largest-ru look=dark size=accessibility-extra-extra-extra-large
        walk=ViewerGalleryWalk language=ru
        ;;
    39) name=39-files-light-en look=light size=large walk=FileWalk language=en ;;
    40) name=40-send-light-en look=light size=large walk=SendWalk language=en ;;
    41)
        name=41-files-largest-ru look=dark size=accessibility-extra-extra-extra-large
        walk=FilesGalleryWalk language=ru
        ;;
    42) name=42-keys-light-en look=light size=large walk=KeysWalk language=en ;;
    43) name=43-password-light-en look=light size=large walk=PasswordWalk language=en ;;
    44)
        name=44-keys-gallery-largest-ru look=dark size=accessibility-extra-extra-extra-large
        walk=KeysGalleryWalk language=ru
        ;;
    45)
        name=45-password-largest-ru look=dark size=accessibility-extra-extra-extra-large
        walk=PasswordGalleryWalk language=ru
        ;;
    46) name=46-secret-light-en look=light size=large walk=SecretWalk language=en ;;
    47) name=47-secret-gallery-dark-ru look=dark size=large walk=SecretGalleryWalk language=ru ;;
    esac
    folder="$shots/$name"
    if [ -L "$folder" ] || { [ -e "$folder" ] && [ ! -d "$folder" ]; }; then
        echo "walks.sh: $folder is not a folder of pictures" >&2
        return 1
    fi
    # What the last pass could not put back is not the simulator's own look.
    put_back || return 1
    end_pushes || return 1
    rm -rf "$folder" "$build/walks-$name-first.log" "$build/walks-$name-again".*
    mkdir -p "$folder" || return 1

    if home_screen_crashed; then
        echo "==> The home screen crashed before this pass: the simulator is booted afresh"
        boot_simulator afresh
    fi
    if ! setting appearance; then
        echo "walks.sh: the simulator does not tell its appearance" >&2
        return 1
    fi
    old_appearance="$answer"
    if ! setting content_size; then
        echo "walks.sh: the simulator does not tell its text size" >&2
        return 1
    fi
    appearance="$old_appearance"
    text_size="$answer"

    local code=0
    case "$1" in
    2[3-5])
        begin_pushes || {
            echo "walks.sh: $name: the app cannot be deleted from the simulator" >&2
            put_back || true
            return 1
        }
        ;;
    esac
    if take_look "$look" "$size"; then
        extra=("TEST_RUNNER_RUSTKET_SHOTS=$shots" "TEST_RUNNER_RUSTKET_PASS=$name"
            "TEST_RUNNER_RUSTKET_LANGUAGE=$language" ${pushes:+"TEST_RUNNER_RUSTKET_PUSHES=$pushes"})
        for one in $walk; do only+=("-only-testing:RustketUITests/$one"); done
        tell_failure "$name" "${only[@]}" || code=1
        if [ "$code" -ne 0 ] && runner_did_not_start "$name"; then
            echo "==> $name: a second start, the test runner did not start"
            echo "$name | a second start | the test runner did not start" >>"$folder/audit.txt"
            mv "$build/walks-$name.log" "$build/walks-$name-first.log"
            boot_simulator afresh
            if take_look "$look" "$size" && tell_failure "$name" "${only[@]}"; then code=0; fi
        elif [ "$code" -ne 0 ]; then
            again="$(failed_tests "$build/walks-$name.log" turn)"
            if [ -n "$again" ] && home_screen_crashed; then
                echo "==> $name: the home screen crashed in this pass, once more:" $again
                echo "$name | once more, the home screen crashed | $answer |" $again >>"$folder/audit.txt"
                only=()
                for one in $again; do only+=("-only-testing:$one"); done
                boot_simulator afresh
                if take_look "$look" "$size" && tell_failure "$name-again" "${only[@]}" &&
                    [ -z "$(failed_tests "$build/walks-$name.log" else)" ]; then code=0; fi
            fi
        fi
        end_audits "$folder"
        # Pictures and checks of another look are worth nothing.
        has_look "$look" "$size" || code=1
        echo "    pictures: $folder"
    else
        echo "walks.sh: $name: the simulator does not take the appearance or the text size" >&2
        code=1
    fi
    end_pushes || code=1
    put_back || code=1
    return "$code"
}

prepare() {
    start_mock
    boot_simulator
}

check_library
case "$command" in
build) build_app ;;
tests)
    prepare
    unit_tests "$part"
    ;;
pass)
    prepare
    pass "$number"
    ;;
all)
    build_app
    prepare
    failures=
    unit_tests "" || failures="tests"
    for number in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47; do
        pass "$number" || failures="${failures:+$failures, }pass $number"
    done
    [ -z "$failures" ] || die "failed: $failures"
    echo "==> All passed; the pictures are in $shots"
    ;;
esac
