//! Link settings of the mobile library.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    // A GNU build ID in the Android library: a crash report names it for every frame, and it
    // is how the report is matched to the symbol files. The NDK's linker adds none by itself.
    // Set here rather than in RUSTFLAGS: it holds however the library is built and rebuilds no
    // dependency (release-artifacts.sh check requires the ID).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo::rustc-cdylib-link-arg=-Wl,--build-id=sha1");
    }
}
