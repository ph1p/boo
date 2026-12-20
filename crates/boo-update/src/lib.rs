//! Self-update for the Rust Boo, in layers you can take or leave:
//!
//! - **Core** (always, pure, no I/O): [`version`] parsing and ordering,
//!   [`target`] asset choice, the [`feed`] (GitHub Releases API JSON),
//!   [`checksum`]s and the automatic-check [`schedule`].
//! - **`net`**: [`fetch`] reads the feed and downloads over HTTPS (ureq with
//!   rustls).
//! - **`install`**: [`install`] unpacks an archive and swaps the binaries.
//!
//! With both, [`check_for_update`] and [`install_update`] run the whole
//! flow. They block: call them off the UI thread.

pub mod checksum;
pub mod feed;
pub mod schedule;
pub mod target;
pub mod version;

#[cfg(feature = "net")]
pub mod fetch;
#[cfg(feature = "install")]
pub mod install;

pub use checksum::{ChecksumSource, Sha256Hex};
pub use feed::{CheckResult, Query, Release, Update, DEFAULT_FEED};
pub use schedule::Schedule;
pub use target::{ArchiveKind, Target};
pub use version::Version;

/// The triple this crate was built for (from the build script).
pub const TARGET: &str = env!("BOO_UPDATE_TARGET");

/// The version a release build was stamped with (`BOO_VERSION` at build
/// time), `None` in a plain cargo build.
pub const RELEASE_VERSION: Option<&str> = option_env!("BOO_VERSION");

/// Where the release assets live: `{DOWNLOADS}/v{version}/{asset}`.
pub const DOWNLOADS: &str = "https://github.com/ph1p/boo/releases/download";

/// The running version: the release stamp, else the crate version.
pub fn current_version() -> Version {
    RELEASE_VERSION
        .and_then(Version::parse)
        .or_else(|| Version::parse(env!("CARGO_PKG_VERSION")))
        .unwrap_or(Version::new(0, 0, 0))
}

/// The target of this build.
pub fn current_target() -> Option<Target> {
    Target::parse(TARGET)
}

/// Whether this binary came from a release (stamped with `BOO_VERSION`);
/// plain cargo builds never check on their own.
pub fn is_release_build() -> bool {
    RELEASE_VERSION.is_some()
}

/// Reads `feed_url` and looks for a newer release for this build.
#[cfg(feature = "net")]
pub fn check_for_update(feed_url: &str, prereleases: bool) -> Result<CheckResult, String> {
    let target = current_target().ok_or_else(|| format!("unknown build target {TARGET}"))?;
    let current = current_version();
    let releases = fetch::fetch_releases(feed_url)?;
    Ok(feed::check(&releases, &Query { current: &current, target: &target, prereleases }))
}

/// What [`install_update`] did.
#[cfg(all(feature = "net", feature = "install"))]
#[derive(Clone, Debug)]
pub struct Installed {
    pub version: Version,
    /// The running exe, now replaced: relaunch this.
    pub exe: std::path::PathBuf,
    /// Every file replaced, and on Windows the retired ones removed.
    pub replaced: Vec<std::path::PathBuf>,
    /// How the archive was verified ("SHA-256 from GitHub", ...).
    pub verified: String,
}

/// Downloads `update`, verifies its checksum, unpacks it and replaces the
/// installed binaries next to the running exe, or the whole app bundle when
/// it runs from one. Without a published checksum
/// it installs only when `allow_unverified`. `progress` counts bytes.
#[cfg(all(feature = "net", feature = "install"))]
pub fn install_update(
    update: &Update,
    allow_unverified: bool,
    progress: &std::sync::atomic::AtomicU64,
) -> Result<Installed, String> {
    let (exe, dir) = install::current_exe()?;
    if target::is_cargo_build(&exe) {
        return Err(format!("{} is a cargo build; update it with cargo instead", exe.display()));
    }
    let target = current_target().ok_or_else(|| format!("unknown build target {TARGET}"))?;
    let kind = ArchiveKind::of(&update.asset.name).ok_or_else(|| format!("unknown archive {}", update.asset.name))?;
    let expected = fetch::resolve_checksum(&update.checksum, &update.asset.name)?;
    if expected.is_none() && !allow_unverified {
        return Err(format!("{} has no published checksum; not installing", update.asset.name));
    }

    let work = std::env::temp_dir().join(format!("boo-update-{}-{}", std::process::id(), update.version));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let result = (|| {
        let archive = work.join(&update.asset.name);
        let actual = fetch::download(&update.asset.url, &archive, progress)?;
        if let Some(expected) = &expected {
            if &actual != expected {
                return Err(format!("checksum mismatch for {}: expected {expected}, got {actual}", update.asset.name));
            }
        }
        let running = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let verified = if expected.is_some() { update.checksum.describe() } else { "not verified".into() };
        if let Some(bundle) = install::app_bundle(&exe) {
            let staging = install::bundle_staging(&bundle);
            let _ = std::fs::remove_dir_all(&staging);
            let swapped = install::extract_bundle(&archive, kind, &running, &staging)
                .and_then(|new| install::replace_bundle(&new, &bundle));
            let _ = std::fs::remove_dir_all(&staging);
            swapped?;
            return Ok(Installed {
                version: update.version.clone(),
                exe: exe.clone(),
                replaced: vec![bundle],
                verified,
            });
        }
        let suffix = target.exe_suffix();
        let wanted: Vec<String> = install::BINARIES.iter().map(|b| format!("{b}{suffix}")).collect();
        let extracted = install::extract_binaries(&archive, kind, &wanted, &work.join("bin"))?;
        let pairs = install::plan(&dir, &running, &extracted)?;
        install::replace(&pairs)?;
        let mut replaced: Vec<std::path::PathBuf> = pairs.into_iter().map(|(_, dest)| dest).collect();
        if target.os == "windows" {
            replaced.extend(install::retire(&dir, &wanted, &extracted));
        }
        Ok(Installed { version: update.version.clone(), exe: exe.clone(), replaced, verified })
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_its_build() {
        let target = current_target().expect("build script sets the target");
        assert!(!target.arch.is_empty());
        assert!(current_version() >= Version::new(0, 1, 0));
    }
}
