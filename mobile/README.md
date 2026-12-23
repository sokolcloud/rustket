# Rustket mobile apps

Native iOS and Android apps over the shared Rust core (`crates/rustket-core`), reached
through the UniFFI facade `crates/rustket-ffi`.

- [`android/`](android/README.md): Jetpack Compose app (Gradle). Builds on Linux and macOS;
  `android/build-rust.sh` builds the Rust library and the Kotlin bindings.
- [`ios/`](ios/README.md): SwiftUI app (XcodeGen spec). Builds on macOS with Xcode only;
  `ios/build-rust.sh` builds the XCFramework and the Swift bindings.
- `rules/`: tables of cases that rules written twice, in two languages, are tested with
  (`docs/mobile.md`, Rule tables).
- [`docs/mobile.md`](../docs/mobile.md): decisions, state, CI
  (`.github/workflows/mobile.yml` for Android, `ios.yml` for iOS) and the plans for push,
  localisation and lifecycle.
