# Rustket for iOS

SwiftUI app over the shared Rust core. The Rust facade (`crates/rustket-ffi`, UniFFI) is
built as a static library, wrapped in an XCFramework and called through generated Swift
bindings. For now the app is a diagnostic skeleton: it shows the facade's version, the
secrets backend and a ping with its connection states.

## Prerequisites

- macOS with Xcode 26 (`xcode-select -p` pointing at it).
- Rust (workspace MSRV, see the root `Cargo.toml`) with the iOS targets:
  `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`.
- XcodeGen 2.49.0 (`xcodegen` on `PATH`).

Minimum iOS: 17.0. Bundle identifier: `io.github.sokolcloud.rustket`.

## Build

```sh
mobile/ios/build-rust.sh                  # from any directory
cd mobile/ios
xcodegen generate                         # writes Rustket.xcodeproj and Rustket/Info.plist
xcodebuild -project Rustket.xcodeproj -scheme Rustket -configuration Debug \
  -destination 'generic/platform=iOS Simulator' build
```

`build-rust.sh` environment:

- `RUSTKET_MOBILE_PROFILE`: cargo profile, default `mobile` (root `Cargo.toml`).
- `RUSTKET_CARGO_FLAGS`: extra cargo flags, e.g. `--locked`.
- `CARGO_TARGET_DIR`: honoured.

It exports `IPHONEOS_DEPLOYMENT_TARGET=17.0` and `AWS_LC_SYS_CMAKE_BUILDER=0`, and prints
the system libraries the static library needs (`rustc --print native-static-libs`); the
app target links them as `sdk:` dependencies in `project.yml`.

The app version comes from build settings: `MARKETING_VERSION` (default `0.5.0`, the
workspace version; CI fails when it differs from `[workspace.package] version` in the root
`Cargo.toml`, so a release bumps both) and `CURRENT_PROJECT_VERSION` (default `1`). Override both on the
command line, e.g. `xcodebuild … MARKETING_VERSION=0.5.0 CURRENT_PROJECT_VERSION=7`.

No signing team, entitlements or capabilities are set yet; simulator builds use Xcode's
"Sign to Run Locally". Without a keychain entitlement the keychain may be unavailable, in
which case the app reports the memory-only secrets backend.

## Tests

`RustketTests` is a unit-test bundle hosted by the app and runs on a simulator. The picker
below takes the iPhone of the newest iOS runtime that the selected Xcode's simulator SDK
supports (simulator runtimes are shared by every Xcode on the Mac, so a beta Xcode can add
newer ones):

```sh
cd mobile/ios
sdk=$(xcrun --sdk iphonesimulator --show-sdk-version)
udid=$(xcrun simctl list devices available --json | python3 -I -c '
import json, sys
sdk = tuple(int(p) for p in sys.argv[1].split(".")[:2])
best = None
for runtime, devices in json.load(sys.stdin)["devices"].items():
    if ".SimRuntime.iOS-" not in runtime:
        continue
    version = tuple(int(p) for p in runtime.rsplit("iOS-", 1)[1].split("-") if p.isdigit())
    if version[:2] > sdk:
        continue
    for d in devices:
        if d["name"].startswith("iPhone") and (best is None or version > best[0]):
            best = (version, d["udid"])
if best is None:
    sys.exit("no available iPhone simulator for SDK " + sys.argv[1])
print(best[1])
' "$sdk")
xcodebuild -project Rustket.xcodeproj -scheme Rustket -configuration Debug \
  -destination "platform=iOS Simulator,id=$udid" test
```

What they cover: `FacadeTests` (bindings, ping, the secret stores, `serverInfo`) and
`AccountTests`: a workspace without servers (`start`, `accounts`, unknown ids, probe errors,
`handleUrl`, suspend, resume and network changes) and an account of a REST stub that the test
runs on 127.0.0.1 with Network.framework (`StubServer` in `TestSupport.swift`): probe,
`addServer`, an observer called on the facade's thread `rustket-cb`, a wrong password, an
observer that throws, `removeServer`. They need no server: the stub runs inside the test. The
stub tests skip themselves when a proxy variable of the test process's environment (the
scheme's environment, or a `TEST_RUNNER_`-prefixed variable given to `xcodebuild`; not the
shell's) would carry requests to 127.0.0.1. Android-only
cases, not covered here: a successful sign-in, two-factor, the lifecycle of a signed-in
account, assets, rooms and the dev-server walk (the Android JVM and live tests).

These tests compile only on a Mac: in CI (`.github/workflows/mobile.yml`, job "iOS
(simulator)") or locally with the commands above.

## Generated, not committed

- `build/`: static libraries' XCFramework (`RustketCoreFFI.xcframework`, headers with
  `module.modulemap`), the Swift bindings (`build/generated/RustketCore.swift`) and the
  `native-static-libs` log, all from `build-rust.sh`.
- `Rustket.xcodeproj` and `Rustket/Info.plist`, from `xcodegen generate`.
