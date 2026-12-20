//! With the `ghostty` feature (the default), builds libghostty-vt from the
//! Ghostty sources (`Vendor/ghostty`, or `GHOSTTY_SOURCE_DIR`) with zig, links
//! it statically and sets `ghostty_core`. The `alacritty` feature wins: with
//! it there is nothing to build, and no zig is needed.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(ghostty_core)");
    if env::var_os("CARGO_FEATURE_GHOSTTY").is_none() || env::var_os("CARGO_FEATURE_ALACRITTY").is_some() {
        return;
    }
    println!("cargo:rustc-cfg=ghostty_core");
    for var in ["GHOSTTY_SOURCE_DIR", "BOO_GHOSTTY_OPTIMIZE"] {
        println!("cargo:rerun-if-env-changed={var}");
    }

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let source =
        env::var_os("GHOSTTY_SOURCE_DIR").map(PathBuf::from).unwrap_or_else(|| manifest.join("../../Vendor/ghostty"));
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
    let optimize = env::var("BOO_GHOSTTY_OPTIMIZE").unwrap_or_else(|_| optimize_mode().into());

    #[allow(clippy::disallowed_methods)] // A build script: no GUI involved.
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
fn optimize_mode() -> &'static str {
    match env::var("OPT_LEVEL").as_deref() {
        Ok("s" | "z") => "ReleaseSmall",
        _ => "ReleaseFast",
    }
}

/// The zig name of a Rust target triple, for the few Boo builds for.
fn zig_target(target: &str) -> &'static str {
    match target {
        "aarch64-apple-darwin" => "aarch64-macos",
        "x86_64-apple-darwin" => "x86_64-macos",
        "x86_64-unknown-linux-gnu" => "x86_64-linux-gnu",
        "x86_64-unknown-linux-musl" => "x86_64-linux-musl",
        "aarch64-unknown-linux-gnu" => "aarch64-linux-gnu",
        "aarch64-unknown-linux-musl" => "aarch64-linux-musl",
        "x86_64-pc-windows-msvc" => "x86_64-windows-msvc",
        other => panic!("no zig target known for {other}"),
    }
}
