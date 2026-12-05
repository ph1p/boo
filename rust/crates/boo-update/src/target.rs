//! Which release asset fits this build. `rust/scripts/package.sh` names the
//! archives `boo-<version>-<target triple>.tar.gz`, `.zip` on Windows.

/// The archive format of an asset, from its file name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveKind {
    TarGz,
    Zip,
}

impl ArchiveKind {
    pub fn of(name: &str) -> Option<Self> {
        if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            Some(Self::TarGz)
        } else if name.ends_with(".zip") {
            Some(Self::Zip)
        } else {
            None
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::TarGz => ".tar.gz",
            Self::Zip => ".zip",
        }
    }
}

/// A target triple split into the parts that decide compatibility.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub triple: String,
    /// `x86_64`, `aarch64`, ... (`arm64` and `amd64` normalized).
    pub arch: String,
    /// `macos`, `linux`, `windows`, or the raw OS part.
    pub os: String,
    /// `gnu`, `musl`, `msvc`, or `""`.
    pub env: String,
}

impl Target {
    /// Splits `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`,
    /// `x86_64-pc-windows-msvc`, `aarch64-unknown-linux-musl`, ...
    pub fn parse(triple: &str) -> Option<Self> {
        let parts: Vec<&str> = triple.split('-').collect();
        if parts.len() < 3 || parts.iter().any(|p| p.is_empty()) {
            return None;
        }
        let arch = match parts[0] {
            "arm64" => "aarch64",
            "amd64" | "x64" => "x86_64",
            other => other,
        };
        let rest = &parts[1..];
        let os = if rest.iter().any(|p| p.starts_with("darwin") || *p == "macos") {
            "macos"
        } else if rest.contains(&"linux") {
            "linux"
        } else if rest.contains(&"windows") {
            "windows"
        } else {
            rest[rest.len() - 1]
        };
        let last = rest[rest.len() - 1];
        let env = ["gnu", "musl", "msvc", "gnullvm"].into_iter().find(|e| last.starts_with(e)).unwrap_or_default();
        Some(Self { triple: triple.to_string(), arch: arch.to_string(), os: os.to_string(), env: env.to_string() })
    }

    /// The archive format package.sh writes for this target.
    pub fn archive_kind(&self) -> ArchiveKind {
        if self.os == "windows" {
            ArchiveKind::Zip
        } else {
            ArchiveKind::TarGz
        }
    }

    /// The executable suffix on this target.
    pub fn exe_suffix(&self) -> &'static str {
        if self.os == "windows" {
            ".exe"
        } else {
            ""
        }
    }
}

/// An archive name split into version and target:
/// `boo-1.78.0-aarch64-apple-darwin.tar.gz` gives `("1.78.0",
/// "aarch64-apple-darwin", TarGz)`. `None` for any other file.
pub fn parse_asset_name(name: &str) -> Option<(String, String, ArchiveKind)> {
    let kind = ArchiveKind::of(name)?;
    let stem = name.strip_suffix(kind.extension()).or_else(|| name.strip_suffix(".tgz"))?;
    let rest = stem.strip_prefix("boo-")?;
    // The version holds no `-` before its pre-release; the target starts at
    // the first `-` followed by a known arch.
    let mut search = 0;
    while let Some(i) = rest[search..].find('-') {
        let at = search + i;
        let tail = &rest[at + 1..];
        if Target::parse(tail).is_some() && looks_like_arch(tail.split('-').next().unwrap_or("")) {
            return Some((rest[..at].to_string(), tail.to_string(), kind));
        }
        search = at + 1;
    }
    None
}

fn looks_like_arch(arch: &str) -> bool {
    matches!(
        arch,
        "x86_64"
            | "aarch64"
            | "arm64"
            | "amd64"
            | "i686"
            | "i586"
            | "armv7"
            | "arm"
            | "riscv64gc"
            | "powerpc64le"
            | "s390x"
            | "loongarch64"
            | "universal"
    )
}

/// How well an asset for `candidate` fits a build for `want`: `None` when it
/// cannot run, higher is better.
pub fn fitness(want: &Target, candidate: &Target) -> Option<u8> {
    if candidate.triple == want.triple {
        return Some(3);
    }
    if candidate.os != want.os {
        return None;
    }
    if candidate.arch != want.arch {
        // A universal macOS build runs on either arch.
        return (want.os == "macos" && candidate.arch == "universal").then_some(1);
    }
    match (want.os.as_str(), want.env.as_str(), candidate.env.as_str()) {
        // A static musl build lacks boo-gui; a gnu build may need a newer
        // glibc. Neither stands in for the other.
        ("linux", w, c) if w != c => None,
        _ => Some(2),
    }
}

/// The index of the asset in `names` that fits `want` best, ignoring files
/// that are not Boo archives.
pub fn pick_asset<'a>(names: impl IntoIterator<Item = &'a str>, want: &Target) -> Option<usize> {
    names
        .into_iter()
        .enumerate()
        .filter_map(|(i, name)| {
            let (_, triple, _) = parse_asset_name(name)?;
            let candidate = Target::parse(&triple)?;
            Some((fitness(want, &candidate)?, i))
        })
        // Best fit; among equals the first listed.
        .max_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)))
        .map(|(_, i)| i)
}

/// Whether `exe` lies in a cargo build folder (`target/release`,
/// `target/<triple>/debug`): updating it would overwrite a developer build.
pub fn is_cargo_build(exe: &std::path::Path) -> bool {
    let parts: Vec<String> = exe.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let n = parts.len();
    let profile = |i: usize| matches!(parts.get(i).map(String::as_str), Some("debug" | "release"));
    (n >= 3 && profile(n - 2) && parts[n - 3] == "target") || (n >= 4 && profile(n - 2) && parts[n - 4] == "target")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(triple: &str) -> Target {
        Target::parse(triple).unwrap()
    }

    #[test]
    fn splits_triples() {
        let mac = t("aarch64-apple-darwin");
        assert_eq!((mac.arch.as_str(), mac.os.as_str(), mac.env.as_str()), ("aarch64", "macos", ""));
        let linux = t("x86_64-unknown-linux-musl");
        assert_eq!((linux.os.as_str(), linux.env.as_str()), ("linux", "musl"));
        let win = t("x86_64-pc-windows-msvc");
        assert_eq!((win.os.as_str(), win.env.as_str()), ("windows", "msvc"));
        assert_eq!(win.archive_kind(), ArchiveKind::Zip);
        assert_eq!(win.exe_suffix(), ".exe");
        assert_eq!(t("arm64-apple-darwin").arch, "aarch64");
        assert_eq!(Target::parse("linux"), None);
        assert_eq!(Target::parse("x86_64--linux"), None);
    }

    #[test]
    fn parses_package_sh_names() {
        assert_eq!(
            parse_asset_name("boo-1.78.0-aarch64-apple-darwin.tar.gz"),
            Some(("1.78.0".into(), "aarch64-apple-darwin".into(), ArchiveKind::TarGz))
        );
        assert_eq!(
            parse_asset_name("boo-1.78.0-beta.1-x86_64-pc-windows-msvc.zip"),
            Some(("1.78.0-beta.1".into(), "x86_64-pc-windows-msvc".into(), ArchiveKind::Zip))
        );
        assert_eq!(parse_asset_name("Boo-1.77.0.zip"), None, "the Swift app's zip");
        assert_eq!(parse_asset_name("Boo-1.77.0.dSYM.zip"), None);
        assert_eq!(parse_asset_name("boo-1.78.0-aarch64-apple-darwin.tar.gz.sha256"), None);
    }

    #[test]
    fn picks_the_closest_asset() {
        let names = [
            "Boo-1.78.0.zip",
            "boo-1.78.0-x86_64-unknown-linux-musl.tar.gz",
            "boo-1.78.0-x86_64-unknown-linux-gnu.tar.gz",
            "boo-1.78.0-aarch64-apple-darwin.tar.gz",
            "boo-1.78.0-x86_64-pc-windows-msvc.zip",
            "boo-1.78.0-aarch64-pc-windows-gnullvm.zip",
        ];
        let pick = |triple: &str| pick_asset(names, &t(triple)).map(|i| names[i]);
        assert_eq!(pick("x86_64-unknown-linux-gnu"), Some(names[2]));
        assert_eq!(pick("x86_64-unknown-linux-musl"), Some(names[1]));
        assert_eq!(pick("aarch64-apple-darwin"), Some(names[3]));
        assert_eq!(pick("x86_64-apple-darwin"), None, "no Intel build, no universal");
        assert_eq!(pick("x86_64-pc-windows-gnu"), Some(names[4]), "msvc stands in for gnu");
        assert_eq!(pick("aarch64-pc-windows-msvc"), Some(names[5]));
        assert_eq!(pick("aarch64-unknown-linux-gnu"), None);
        let universal = ["boo-1.0.0-universal-apple-darwin.tar.gz"];
        assert_eq!(pick_asset(universal, &t("x86_64-apple-darwin")), Some(0));
    }

    #[test]
    fn spots_cargo_build_folders() {
        use std::path::Path;
        assert!(is_cargo_build(Path::new("/src/boo/rust/target/release/boo-gui")));
        assert!(is_cargo_build(Path::new("/src/boo/rust/target/aarch64-apple-darwin/debug/boo-gui")));
        assert!(!is_cargo_build(Path::new("/usr/local/bin/boo-gui")));
        assert!(!is_cargo_build(Path::new("/opt/boo/release/boo-gui")));
    }
}
