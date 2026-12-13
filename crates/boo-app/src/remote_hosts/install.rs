//! Installs `boo-server` on a host that lacks it, and removes it again.
//!
//! The host needs no internet access and no `curl`: Boo picks the binary for
//! the host's system on this machine (its own copy when the systems match,
//! else the static build from the GitHub release, checked against the
//! release's SHA-256), streams it over ssh to `~/.local/bin/boo-server` and
//! runs it once to check that it works there.

use super::{run_ssh, Host, Status};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::time::Duration;

/// Where Boo installs `boo-server` on a host, for messages.
pub const INSTALL_PATH: &str = "~/.local/bin/boo-server";

/// The host's system and CPU, as `uname -sm` prints them.
const UNAME: &str = "uname -sm";

/// Writes stdin to `~/.local/bin/boo-server` through a temporary file, so a
/// broken copy never replaces a working one.
const UPLOAD: &str = concat!(
    "sh -c 'umask 022 && mkdir -p \"$HOME/.local/bin\" && ",
    "cat > \"$HOME/.local/bin/.boo-server.part\" && ",
    "chmod 755 \"$HOME/.local/bin/.boo-server.part\" && ",
    "mv -f \"$HOME/.local/bin/.boo-server.part\" \"$HOME/.local/bin/boo-server\"'"
);

/// Runs the copy once: a binary for the wrong system fails here.
const CHECK: &str = "sh -c '\"$HOME/.local/bin/boo-server\" --version'";

/// Runs `boo-server --uninstall` on the host: the copy Boo connects to, found
/// the same way the tunnel finds it.
pub(super) const UNINSTALL: &str =
    "sh -lc 'PATH=\"$PATH:$HOME/.local/bin:$HOME/.cargo/bin\" exec boo-server --uninstall'";

const STEP_TIMEOUT: Duration = Duration::from_secs(30);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// The Rust target triple of the `boo-server` that runs on a host whose
/// `uname -sm` printed `uname`; `None` for a system Boo has no build for.
pub fn target_for_uname(uname: &str) -> Option<&'static str> {
    let mut words = uname.split_whitespace();
    let system = words.next()?;
    let machine = words.next()?;
    Some(match (system, machine) {
        ("Linux", "x86_64" | "amd64") => "x86_64-unknown-linux-musl",
        ("Linux", "aarch64" | "arm64") => "aarch64-unknown-linux-musl",
        ("Darwin", "arm64" | "aarch64") => "aarch64-apple-darwin",
        ("Darwin", "x86_64") => "x86_64-apple-darwin",
        _ => return None,
    })
}

/// The name of the standalone `boo-server` of `version` for `target` in a release.
pub fn asset_name(version: &str, target: &str) -> String {
    format!("boo-server-{version}-{target}")
}

/// Whether this build's own `boo-server` runs on a host of `target`: the
/// same triple. A glibc Linux build never counts, the host may have an older
/// glibc; the static musl download always runs.
fn local_fits(target: &str) -> bool {
    boo_update::TARGET == target
}

/// This app's own `boo-server`, beside the running executable.
fn local_binary() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.join("boo-server");
    path.is_file().then_some(path)
}

/// Installs `boo-server` on `host`, reporting each step in its status.
pub(super) fn install(host: &Host, scratch: &Path) -> Result<(), String> {
    host.set(Status::Installing("Checking the host".into()));
    let uname = run_ssh(host, UNAME, None, STEP_TIMEOUT)?;
    if !uname.status.success() {
        return Err(format!("cannot reach {}: {}", host.name, uname.detail()));
    }
    let uname = uname.out.trim().to_string();
    let target = target_for_uname(&uname).ok_or_else(|| format!("Boo has no boo-server for {uname}"))?;

    let (binary, downloaded) = match local_binary().filter(|_| local_fits(target)) {
        Some(path) => (path, false),
        None => {
            let version = boo_update::current_version().to_string();
            host.set(Status::Installing(format!("Downloading boo-server {version}")));
            (download(&version, target, scratch)?, true)
        }
    };
    let bytes = std::fs::read(&binary).map_err(|error| format!("cannot read {}: {error}", binary.display()));
    if downloaded {
        let _ = std::fs::remove_file(&binary);
    }
    let bytes = bytes?;

    host.set(Status::Installing(format!("Copying to {INSTALL_PATH}")));
    let copied = run_ssh(host, UPLOAD, Some(bytes), UPLOAD_TIMEOUT)?;
    if !copied.status.success() {
        return Err(format!("cannot write {INSTALL_PATH}: {}", copied.detail()));
    }

    host.set(Status::Installing("Checking the copy".into()));
    let check = run_ssh(host, CHECK, None, STEP_TIMEOUT)?;
    if !check.status.success() || !check.out.starts_with("boo-server") {
        return Err(format!("the copied boo-server does not run on {uname}: {}", check.detail()));
    }
    Ok(())
}

/// Downloads the release's `boo-server` for `target` into `scratch` and checks
/// it against the release's SHA-256 file.
fn download(version: &str, target: &str, scratch: &Path) -> Result<PathBuf, String> {
    use boo_update::checksum::find_in_sums;
    use boo_update::fetch::{download, get_text};

    let asset = asset_name(version, target);
    let url = format!("{}/v{version}/{asset}", boo_update::DOWNLOADS);
    let sums = get_text(&format!("{url}.sha256"))
        .map_err(|error| format!("no boo-server {version} download for {target} ({error})"))?;
    let expected = find_in_sums(&sums, &asset).ok_or_else(|| format!("{asset}.sha256 holds no checksum"))?;
    std::fs::create_dir_all(scratch).map_err(|error| format!("cannot create {}: {error}", scratch.display()))?;
    let path = scratch.join(format!(".{asset}.part"));
    let got = download(&url, &path, &AtomicU64::new(0));
    let got = got.inspect_err(|_| {
        let _ = std::fs::remove_file(&path);
    })?;
    if got != expected {
        let _ = std::fs::remove_file(&path);
        return Err(format!("{asset} does not match its checksum"));
    }
    Ok(path)
}
