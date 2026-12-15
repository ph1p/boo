//! HTTP: reads the feed and downloads archives with ureq over rustls. Every
//! call blocks; run it off the UI thread.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::checksum::{find_in_sums, ChecksumSource, Hasher, Sha256Hex};
use crate::feed::{parse_releases, Release};

const USER_AGENT: &str = concat!("boo-updater/", env!("CARGO_PKG_VERSION"));
/// Largest archive accepted.
const MAX_DOWNLOAD: u64 = 1024 * 1024 * 1024;

// ring has no post-quantum key exchange; aws-lc (which does) needs a C
// toolchain the static release builds avoid.
#[allow(deprecated)]
fn agent(total: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(total))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .build(),
        )
        .build()
        .into()
}

/// The text at `url` (at most 10 MB).
pub fn get_text(url: &str) -> Result<String, String> {
    let mut response = agent(Duration::from_secs(30))
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("{url}: {e}"))?;
    response.body_mut().read_to_string().map_err(|e| format!("{url}: {e}"))
}

/// The releases at `feed_url` (a GitHub Releases API URL).
pub fn fetch_releases(feed_url: &str) -> Result<Vec<Release>, String> {
    parse_releases(&get_text(feed_url)?)
}

/// The expected hash for `asset_name`, fetching a sums file when that is the
/// source. `None` when the release publishes none.
pub fn resolve_checksum(source: &ChecksumSource, asset_name: &str) -> Result<Option<Sha256Hex>, String> {
    match source {
        ChecksumSource::Digest(hash) => Ok(Some(hash.clone())),
        ChecksumSource::SumsFile { url, name } => find_in_sums(&get_text(url)?, asset_name)
            .map(Some)
            .ok_or_else(|| format!("{name} lists no checksum for {asset_name}")),
        ChecksumSource::None => Ok(None),
    }
}

/// Downloads `url` to `dest`, hashing as it goes. `progress` holds the bytes
/// received so far, for a progress display.
pub fn download(url: &str, dest: &Path, progress: &AtomicU64) -> Result<Sha256Hex, String> {
    let response = agent(Duration::from_secs(15 * 60)).get(url).call().map_err(|e| format!("{url}: {e}"))?;
    let mut reader = response.into_body().into_reader().take(MAX_DOWNLOAD + 1);
    let mut file = File::create(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let mut hasher = Hasher::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buffer).map_err(|e| format!("download: {e}"))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_DOWNLOAD {
            return Err("download is larger than 1 GiB".into());
        }
        hasher.update(&buffer[..n]);
        file.write_all(&buffer[..n]).map_err(|e| format!("{}: {e}", dest.display()))?;
        progress.store(total, Ordering::Relaxed);
    }
    file.flush().map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(hasher.finish())
}

/// The SHA-256 that the release's `<url>.sha256` file lists for `asset`.
pub fn published_sha256(url: &str, asset: &str) -> Result<Sha256Hex, String> {
    find_in_sums(&get_text(&format!("{url}.sha256"))?, asset).ok_or_else(|| format!("{asset}.sha256 holds no checksum"))
}

/// Downloads `url` to `dest` and checks it against `expected`. `dest` is
/// removed when either fails.
pub fn download_checked(url: &str, dest: &Path, expected: &Sha256Hex) -> Result<(), String> {
    let result = match download(url, dest, &AtomicU64::new(0)) {
        Ok(got) if got == *expected => return Ok(()),
        Ok(_) => Err(format!("{} does not match its checksum", url.rsplit('/').next().unwrap_or(url))),
        Err(error) => Err(error),
    };
    let _ = std::fs::remove_file(dest);
    result
}
