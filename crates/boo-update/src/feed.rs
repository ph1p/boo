//! The update feed: the GitHub Releases API of the Boo repository. Swift
//! Boo reads a Sparkle appcast built for its signed `Boo.app` zip; the Rust
//! build reads the same releases through the API and picks its own archive.

use serde_json::Value;

use crate::checksum::{ChecksumSource, Sha256Hex};
use crate::target::{parse_asset_name, pick_asset, Target};
use crate::version::Version;

/// The repository releases are published to.
pub const REPOSITORY: &str = "ph1p/boo";

/// The default feed: the newest releases of [`REPOSITORY`], newest first.
pub const DEFAULT_FEED: &str = "https://api.github.com/repos/ph1p/boo/releases?per_page=30";

/// One downloadable file of a release.
#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// GitHub's `sha256:<hex>` digest, when it reports one.
    pub digest: Option<Sha256Hex>,
}

/// One release of the feed.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    /// The version from the tag; `None` for tags that are not versions.
    pub version: Option<Version>,
    pub name: String,
    /// The release notes (markdown).
    pub notes: String,
    /// The release's web page.
    pub page_url: String,
    pub prerelease: bool,
    pub draft: bool,
    pub assets: Vec<Asset>,
}

/// Parses a Releases API reply: a list (`/releases`) or one release
/// (`/releases/latest`). Entries that are not objects are skipped.
pub fn parse_releases(json: &str) -> Result<Vec<Release>, String> {
    let value: Value = serde_json::from_str(json).map_err(|e| format!("feed is not JSON: {e}"))?;
    let items = match value {
        Value::Array(items) => items,
        Value::Object(_) if value.get("tag_name").is_some() => vec![value],
        Value::Object(_) => {
            let message = value.get("message").and_then(Value::as_str).unwrap_or("unexpected reply");
            return Err(format!("feed error: {message}"));
        }
        _ => return Err("feed is not a release list".into()),
    };
    Ok(items.iter().filter_map(parse_release).collect())
}

fn parse_release(item: &Value) -> Option<Release> {
    let text = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let tag = item.get("tag_name")?.as_str()?.to_string();
    let assets = item
        .get("assets")
        .and_then(Value::as_array)
        .map(|assets| {
            assets
                .iter()
                .filter_map(|a| {
                    Some(Asset {
                        name: a.get("name")?.as_str()?.to_string(),
                        url: a.get("browser_download_url")?.as_str()?.to_string(),
                        size: a.get("size").and_then(Value::as_u64).unwrap_or(0),
                        digest: a.get("digest").and_then(Value::as_str).and_then(Sha256Hex::parse),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Release {
        version: Version::parse(&tag),
        tag,
        name: text("name"),
        notes: text("body"),
        page_url: text("html_url"),
        prerelease: item.get("prerelease").and_then(Value::as_bool).unwrap_or(false),
        draft: item.get("draft").and_then(Value::as_bool).unwrap_or(false),
        assets,
    })
}

/// A newer release with an archive for this build.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: Version,
    pub tag: String,
    pub notes: String,
    pub page_url: String,
    /// The archive to install.
    pub asset: Asset,
    pub checksum: ChecksumSource,
}

impl Update {
    /// The notes as Markdown for a dialog, without a first heading that only
    /// repeats the version (release-please writes `## [1.2.3](compare) (date)`).
    pub fn notes_markdown(&self) -> String {
        let notes = self.notes.trim();
        let (first, rest) = notes.split_once('\n').unwrap_or((notes, ""));
        if first.starts_with('#') && first.contains(&self.version.to_string()) {
            rest.trim().to_string()
        } else {
            notes.to_string()
        }
    }
}

/// What a check found.
#[derive(Clone, Debug, PartialEq)]
pub enum CheckResult {
    /// A newer release fits this build.
    Available(Update),
    /// This build is the newest one with an archive for it.
    UpToDate,
    /// Newer releases exist, but none publish an archive for this build
    /// (the newest such version).
    NoBuildForTarget(Version),
}

/// What to look for in the feed.
#[derive(Clone, Debug)]
pub struct Query<'a> {
    pub current: &'a Version,
    pub target: &'a Target,
    /// Also offer pre-releases.
    pub prereleases: bool,
}

/// The newest release that is newer than `query.current` and has an archive
/// for `query.target`.
pub fn check(releases: &[Release], query: &Query) -> CheckResult {
    let mut newest_without_build: Option<&Version> = None;
    let mut best: Option<Update> = None;
    for release in releases {
        if release.draft {
            continue;
        }
        let Some(version) = &release.version else { continue };
        if (release.prerelease || version.is_prerelease()) && !query.prereleases {
            continue;
        }
        if version <= query.current {
            continue;
        }
        if best.as_ref().is_some_and(|b| &b.version >= version) {
            continue;
        }
        let Some(index) = pick_asset(release.assets.iter().map(|a| a.name.as_str()), query.target) else {
            if newest_without_build.is_none_or(|n| version > n) {
                newest_without_build = Some(version);
            }
            continue;
        };
        let asset = release.assets[index].clone();
        best = Some(Update {
            version: version.clone(),
            tag: release.tag.clone(),
            notes: release.notes.clone(),
            page_url: release.page_url.clone(),
            checksum: checksum_source(release, &asset),
            asset,
        });
    }
    match (best, newest_without_build) {
        (Some(update), _) => CheckResult::Available(update),
        (None, Some(version)) => CheckResult::NoBuildForTarget(version.clone()),
        (None, None) => CheckResult::UpToDate,
    }
}

/// Where `asset`'s checksum comes from: a sums file in the release (the
/// project's own), else GitHub's digest.
pub fn checksum_source(release: &Release, asset: &Asset) -> ChecksumSource {
    let own = format!("{}.sha256", asset.name);
    let sums = release.assets.iter().find(|a| a.name == own).or_else(|| {
        release
            .assets
            .iter()
            .find(|a| matches!(a.name.as_str(), "SHA256SUMS" | "SHA256SUMS.txt" | "sha256sums.txt" | "checksums.txt"))
    });
    match (sums, &asset.digest) {
        (Some(sums), _) => ChecksumSource::SumsFile { url: sums.url.clone(), name: sums.name.clone() },
        (None, Some(digest)) => ChecksumSource::Digest(digest.clone()),
        (None, None) => ChecksumSource::None,
    }
}

/// The version an asset's name carries, if it is a Boo archive.
pub fn asset_version(asset: &Asset) -> Option<Version> {
    parse_asset_name(&asset.name).and_then(|(v, _, _)| Version::parse(&v))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    fn feed() -> String {
        serde_json::json!([
            {
                "tag_name": "v1.79.0-beta.1", "name": "1.79.0-beta.1", "prerelease": true, "draft": false,
                "html_url": "https://github.com/ph1p/boo/releases/tag/v1.79.0-beta.1", "body": "beta",
                "assets": [{ "name": "boo-1.79.0-beta.1-aarch64-apple-darwin.tar.gz", "size": 10,
                             "browser_download_url": "https://example.invalid/beta.tar.gz" }]
            },
            {
                "tag_name": "v1.78.0", "name": "1.78.0", "prerelease": false, "draft": false,
                "html_url": "https://github.com/ph1p/boo/releases/tag/v1.78.0",
                "body": "## Features\n\n* one\n* two\n* three",
                "assets": [
                    { "name": "Boo-1.78.0.zip", "size": 1, "browser_download_url": "https://example.invalid/Boo.zip" },
                    { "name": "boo-1.78.0-aarch64-apple-darwin.tar.gz", "size": 1234, "digest": DIGEST,
                      "browser_download_url": "https://example.invalid/mac.tar.gz" },
                    { "name": "boo-1.78.0-x86_64-pc-windows-msvc.zip", "size": 99,
                      "browser_download_url": "https://example.invalid/win.zip" },
                    { "name": "boo-1.78.0-x86_64-pc-windows-msvc.zip.sha256", "size": 64,
                      "browser_download_url": "https://example.invalid/win.zip.sha256" }
                ]
            },
            { "tag_name": "v1.77.0", "prerelease": false, "draft": false, "assets": [] },
            { "tag_name": "v9.0.0", "draft": true, "assets": [] },
            "junk"
        ])
        .to_string()
    }

    fn query<'a>(current: &'a Version, target: &'a Target, prereleases: bool) -> Query<'a> {
        Query { current, target, prereleases }
    }

    #[test]
    fn parses_the_github_reply() {
        let releases = parse_releases(&feed()).unwrap();
        assert_eq!(releases.len(), 4);
        let r = &releases[1];
        assert_eq!(r.version, Some(Version::new(1, 78, 0)));
        assert_eq!(r.assets.len(), 4);
        assert_eq!(r.assets[1].digest.as_ref().map(|d| d.to_string()), Some(DIGEST[7..].to_string()));
        assert!(releases[3].draft);
        let latest = parse_releases(r#"{"tag_name":"v1.0.0","assets":[]}"#).unwrap();
        assert_eq!(latest.len(), 1);
        assert_eq!(
            parse_releases(r#"{"message":"API rate limit exceeded"}"#).unwrap_err(),
            "feed error: API rate limit exceeded"
        );
        assert!(parse_releases("<html>").is_err());
    }

    #[test]
    fn finds_the_newest_fitting_release() {
        let releases = parse_releases(&feed()).unwrap();
        let mac = Target::parse("aarch64-apple-darwin").unwrap();
        let current = Version::new(1, 77, 0);
        let CheckResult::Available(update) = check(&releases, &query(&current, &mac, false)) else { panic!() };
        assert_eq!(update.version, Version::new(1, 78, 0));
        assert_eq!(update.asset.name, "boo-1.78.0-aarch64-apple-darwin.tar.gz");
        assert!(matches!(update.checksum, ChecksumSource::Digest(_)));
        assert_eq!(update.notes_markdown(), "## Features\n\n* one\n* two\n* three");
        let mut headed = update.clone();
        headed.notes = "## [1.78.0](https://example.invalid/compare) (2026-12-19)\n\n\n### Bug Fixes\n\n* fix".into();
        assert_eq!(headed.notes_markdown(), "### Bug Fixes\n\n* fix");

        let CheckResult::Available(beta) = check(&releases, &query(&current, &mac, true)) else { panic!() };
        assert_eq!(beta.tag, "v1.79.0-beta.1");
        assert_eq!(beta.checksum, ChecksumSource::None);
    }

    #[test]
    fn reports_up_to_date_and_missing_builds() {
        let releases = parse_releases(&feed()).unwrap();
        let mac = Target::parse("aarch64-apple-darwin").unwrap();
        let linux = Target::parse("x86_64-unknown-linux-gnu").unwrap();
        let newest = Version::new(1, 78, 0);
        assert_eq!(check(&releases, &query(&newest, &mac, false)), CheckResult::UpToDate);
        let old = Version::new(1, 0, 0);
        assert_eq!(
            check(&releases, &query(&old, &linux, false)),
            CheckResult::NoBuildForTarget(Version::new(1, 78, 0))
        );
    }

    #[test]
    fn prefers_a_published_sums_file() {
        let releases = parse_releases(&feed()).unwrap();
        let win = Target::parse("x86_64-pc-windows-msvc").unwrap();
        let current = Version::new(1, 77, 0);
        let CheckResult::Available(update) = check(&releases, &query(&current, &win, false)) else { panic!() };
        assert_eq!(
            update.checksum,
            ChecksumSource::SumsFile {
                url: "https://example.invalid/win.zip.sha256".into(),
                name: "boo-1.78.0-x86_64-pc-windows-msvc.zip.sha256".into()
            }
        );
        assert_eq!(asset_version(&update.asset), Some(Version::new(1, 78, 0)));
    }
}
