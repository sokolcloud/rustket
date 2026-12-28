#!/usr/bin/env bash
# Prints one hash of the files that the Rust library and its Swift bindings are built from. build-rust.sh keeps it
# beside them, and walks.sh compares: an app with the core of an earlier commit builds and runs, and proves nothing
# about this one. A path that is added here belongs into the key of the library's cache in ios.yml, too.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."

paths=(.github/rust-version Cargo.toml Cargo.lock mobile/ios/build-rust.sh)
for crate in meteor-ddp rocketchat rustket-core rustket-ffi rustket-uniffi-bindgen; do
    paths+=("crates/$crate/Cargo.toml" "crates/$crate/src")
done
paths+=(crates/rustket-core/data crates/rustket-ffi/build.rs crates/rustket-ffi/uniffi.toml)

# Finder leaves .DS_Store behind.
find "${paths[@]}" -type f ! -name .DS_Store -print0 | LC_ALL=C sort -z | xargs -0 shasum -a 256 | shasum -a 256 |
    cut -d ' ' -f 1
