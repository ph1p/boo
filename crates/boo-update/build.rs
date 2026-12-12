//! Bakes the target triple (and the release version, when the release build
//! sets `BOO_VERSION`) into the crate, so the updater knows which asset fits.

fn main() {
    let target = std::env::var("TARGET").unwrap_or_default();
    println!("cargo:rustc-env=BOO_UPDATE_TARGET={target}");
    println!("cargo:rerun-if-env-changed=BOO_VERSION");
    println!("cargo:rerun-if-changed=build.rs");
}
