//! Release versions: semver with the tags Boo publishes (`v1.77.0`), plus
//! lenient forms (`1.78`, `rust-v1.78.0-beta.2`, `boo-1.78.0+build.5`).

use std::cmp::Ordering;
use std::fmt;

/// One dot-separated part of a pre-release (`beta`, `2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pre {
    Number(u64),
    Text(String),
}

impl Ord for Pre {
    /// Semver: numbers sort below text, numbers by value, text by bytes.
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Pre::Number(a), Pre::Number(b)) => a.cmp(b),
            (Pre::Number(_), Pre::Text(_)) => Ordering::Less,
            (Pre::Text(_), Pre::Number(_)) => Ordering::Greater,
            (Pre::Text(a), Pre::Text(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for Pre {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A parsed version. Build metadata (`+...`) is dropped: it never orders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// Empty for a final release.
    pub pre: Vec<Pre>,
}

impl Version {
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self { major, minor, patch, pre: Vec::new() }
    }

    /// Parses a version or a release tag. Skips any prefix before the first
    /// digit (`v`, `rust-v`, `boo-`); missing minor or patch read as 0.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let start = text.find(|c: char| c.is_ascii_digit())?;
        // A prefix must end in a letter, `-` or `_`: "1.2" inside "x1.2y" is
        // fine, but "10" in "a.10" is not a version start.
        if start > 0 && text[..start].ends_with('.') {
            return None;
        }
        let rest = &text[start..];
        let rest = rest.split('+').next().unwrap_or(rest);
        let (core, pre) = match rest.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (rest, None),
        };
        let mut numbers = core.split('.');
        let mut part = |required: bool| -> Option<u64> {
            match numbers.next() {
                Some(n) => n.parse().ok(),
                None if required => None,
                None => Some(0),
            }
        };
        let major = part(true)?;
        let minor = part(false)?;
        let patch = part(false)?;
        if numbers.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some("") => return None,
            Some(pre) => pre
                .split('.')
                .map(|id| match id.parse() {
                    Ok(n) if !id.is_empty() => Some(Pre::Number(n)),
                    _ if id.is_empty() => None,
                    _ => Some(Pre::Text(id.to_string())),
                })
                .collect::<Option<Vec<_>>>()?,
        };
        Some(Self { major, minor, patch, pre })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch)).then_with(|| {
            // A final release sorts above its pre-releases.
            match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        for (i, part) in self.pre.iter().enumerate() {
            f.write_str(if i == 0 { "-" } else { "." })?;
            match part {
                Pre::Number(n) => write!(f, "{n}")?,
                Pre::Text(t) => f.write_str(t)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|| panic!("parse {text}"))
    }

    #[test]
    fn parses_boo_tags_and_lenient_forms() {
        assert_eq!(v("v1.77.0"), Version::new(1, 77, 0));
        assert_eq!(v("1.77.0"), Version::new(1, 77, 0));
        assert_eq!(v("rust-v0.2.1"), Version::new(0, 2, 1));
        assert_eq!(v("boo-1.78"), Version::new(1, 78, 0));
        assert_eq!(v(" v2 "), Version::new(2, 0, 0));
        assert_eq!(v("1.2.3+build.7"), Version::new(1, 2, 3));
        let beta = v("v1.78.0-beta.2");
        assert_eq!(beta.pre, vec![Pre::Text("beta".into()), Pre::Number(2)]);
        assert!(beta.is_prerelease());
        assert_eq!(beta.to_string(), "1.78.0-beta.2");
    }

    #[test]
    fn rejects_garbage() {
        for bad in ["", "v", "latest", "1.2.3.4", "1.x.3", "1.2.3-", "1.2.3-a..b", "a.10"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn orders_like_semver() {
        let order = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
            "1.0.1",
            "1.9.0",
            "1.10.0",
            "1.77.0",
            "2.0.0",
        ];
        for pair in order.windows(2) {
            assert!(v(pair[0]) < v(pair[1]), "{} < {}", pair[0], pair[1]);
        }
        assert_eq!(v("v1.2.0"), v("1.2"));
        assert_eq!(v("1.2.0+a").cmp(&v("1.2.0+b")), Ordering::Equal);
    }
}
