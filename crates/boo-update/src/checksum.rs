//! SHA-256 checksums of release archives. GitHub reports one per asset
//! (`"digest": "sha256:<hex>"`); a release may also ship a sums file
//! (`SHA256SUMS`, `<asset>.sha256`) in the `sha256sum` format.

use sha2::{Digest, Sha256};

/// A SHA-256 hash as 64 lowercase hex digits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sha256Hex(String);

impl Sha256Hex {
    /// Accepts 64 hex digits, with or without a `sha256:` prefix.
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.trim();
        let hex = hex.strip_prefix("sha256:").unwrap_or(hex);
        (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| Self(hex.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Sha256Hex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Hashes a stream as it is read.
#[derive(Default)]
pub struct Hasher(Sha256);

impl Hasher {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub fn finish(self) -> Sha256Hex {
        let digest = self.0.finalize();
        Sha256Hex(digest.iter().map(|b| format!("{b:02x}")).collect())
    }
}

/// The hash of `bytes`.
pub fn sha256(bytes: &[u8]) -> Sha256Hex {
    let mut hasher = Hasher::new();
    hasher.update(bytes);
    hasher.finish()
}

/// The hash for `asset` in a `sha256sum` style file: lines of
/// `<hex>  <name>` (`*<name>` in binary mode). A file holding only a hash
/// (`<asset>.sha256`) applies to any asset.
pub fn find_in_sums(sums: &str, asset: &str) -> Option<Sha256Hex> {
    let mut lines = sums.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    let all: Vec<&str> = lines.by_ref().collect();
    if let [only] = all.as_slice() {
        if let Some(hash) = Sha256Hex::parse(only) {
            return Some(hash);
        }
    }
    all.iter().find_map(|line| {
        let (hash, name) = line.split_once(char::is_whitespace)?;
        let name = name.trim_start().trim_start_matches('*');
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        (base == asset).then(|| Sha256Hex::parse(hash)).flatten()
    })
}

/// Where the checksum of an asset comes from, best first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChecksumSource {
    /// GitHub's `digest` of the asset.
    Digest(Sha256Hex),
    /// A sums file asset to download, by URL and name.
    SumsFile { url: String, name: String },
    /// The release publishes none.
    None,
}

impl ChecksumSource {
    pub fn describe(&self) -> String {
        match self {
            Self::Digest(_) => "SHA-256 from GitHub".into(),
            Self::SumsFile { name, .. } => format!("SHA-256 from {name}"),
            Self::None => "no checksum published".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    #[test]
    fn hashes_known_vectors() {
        assert_eq!(sha256(b"").as_str(), EMPTY);
        assert_eq!(sha256(b"abc").as_str(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let mut streamed = Hasher::new();
        streamed.update(b"a");
        streamed.update(b"bc");
        assert_eq!(streamed.finish(), sha256(b"abc"));
    }

    #[test]
    fn parses_digests() {
        let upper = format!("sha256:{}", EMPTY.to_uppercase());
        assert_eq!(Sha256Hex::parse(&upper).unwrap().as_str(), EMPTY);
        assert_eq!(Sha256Hex::parse("sha256:abc"), None);
        assert_eq!(Sha256Hex::parse(&"g".repeat(64)), None);
    }

    #[test]
    fn reads_sums_files() {
        let other = "a".repeat(64);
        let sums = format!("# sums\n{other}  boo-1.0.0-x86_64-unknown-linux-gnu.tar.gz\n{EMPTY} *dist/boo-1.0.0-aarch64-apple-darwin.tar.gz\n");
        assert_eq!(find_in_sums(&sums, "boo-1.0.0-aarch64-apple-darwin.tar.gz").unwrap().as_str(), EMPTY);
        assert_eq!(find_in_sums(&sums, "boo-1.0.0-x86_64-unknown-linux-gnu.tar.gz").unwrap().as_str(), other);
        assert_eq!(find_in_sums(&sums, "missing.zip"), None);
        assert_eq!(find_in_sums(&format!("{EMPTY}\n"), "anything.zip").unwrap().as_str(), EMPTY);
    }
}
