//! With the `ghostty` feature, builds libghostty-vt from the Ghostty sources
//! (`Vendor/ghostty`, or `GHOSTTY_SOURCE_DIR`) with zig and links it
//! statically. Without it there is nothing to do.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var_os("CARGO_FEATURE_GHOSTTY").is_none() {
        return;
    }
    for var in ["GHOSTTY_SOURCE_DIR", "BOO_GHOSTTY_OPTIMIZE", "TARGET", "HOST", "OPT_LEVEL"] {
        println!("cargo:rerun-if-env-changed={var}");
    }

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let source = env::var_os("GHOSTTY_SOURCE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("../../../Vendor/ghostty"));
    assert!(
        source.join("build.zig").exists(),
        "no Ghostty sources at {} (init the Vendor/ghostty submodule or set GHOSTTY_SOURCE_DIR)",
        source.display()
    );
    for path in ["build.zig", "build.zig.zon", "include", "src"] {
        println!("cargo:rerun-if-changed={}", source.join(path).display());
    }

    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let prefix = out.join("ghostty");
    let optimize = env::var("BOO_GHOSTTY_OPTIMIZE").unwrap_or_else(|_| optimize_mode());

    let mut zig = Command::new("zig");
    zig.current_dir(&source)
        .arg("build")
        .arg("-Demit-lib-vt=true")
        .arg(format!("-Doptimize={optimize}"))
        // Portable code: the library ships inside the app.
        .arg("-Dcpu=baseline")
        .arg("-Demit-xcframework=false")
        .arg("-Dapp-runtime=none")
        .arg("--prefix")
        .arg(&prefix)
        .arg("--cache-dir")
        .arg(out.join("zig-cache"));
    let target = env::var("TARGET").unwrap_or_default();
    let windows = target.contains("windows");
    // zig's native target on Windows is the GNU ABI; Rust's is MSVC.
    if windows || target != env::var("HOST").unwrap_or_default() {
        zig.arg(format!("-Dtarget={}", zig_target(&target)));
    }
    let status = zig.status().unwrap_or_else(|e| panic!("cannot run zig (needed by the ghostty feature): {e}"));
    assert!(status.success(), "zig build of libghostty-vt failed: {status}");

    // Ghostty names the static library for the target's linker.
    let (file, name) =
        if windows { ("ghostty-vt-static.lib", "ghostty-vt-static") } else { ("libghostty-vt.a", "ghostty-vt") };
    let lib = prefix.join("lib");
    assert!(lib.join(file).exists(), "zig built no {file} in {}", lib.display());
    println!("cargo:rustc-link-search=native={}", lib.display());
    println!("cargo:rustc-link-lib=static={name}");
    if windows {
        // The library's own system libraries: a static archive does not
        // carry them to the final link.
        println!("cargo:rustc-link-lib=ntdll");
        println!("cargo:rustc-link-lib=kernel32");
    }
}

/// ReleaseSmall for size-optimized builds, else ReleaseFast: even debug
/// builds of Boo get a fast emulator (set `BOO_GHOSTTY_OPTIMIZE=Debug` for
/// zig's safety checks).
fn optimize_mode() -> String {
    match env::var("OPT_LEVEL").as_deref() {
        Ok("s" | "z") => "ReleaseSmall".into(),
        _ => "ReleaseFast".into(),
    }
}

/// The zig name of a Rust target triple, for the few Boo builds for.
fn zig_target(target: &str) -> String {
    match target {
        "aarch64-apple-darwin" => "aarch64-macos".into(),
        "x86_64-apple-darwin" => "x86_64-macos".into(),
        "x86_64-unknown-linux-gnu" => "x86_64-linux-gnu".into(),
        "aarch64-unknown-linux-gnu" => "aarch64-linux-gnu".into(),
        "x86_64-pc-windows-msvc" => "x86_64-windows-msvc".into(),
        other => panic!("no zig target known for {other}"),
    }
}
