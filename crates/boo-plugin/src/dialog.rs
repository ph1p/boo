//! A request for the system's open panel ([`crate::Host::pick_path`]):
//! pure data, so plugins stay free of native dialog code and tests can
//! check what they asked for. The host shows it (boo-gui uses `rfd`).

use std::path::PathBuf;

/// What the open panel offers and where it starts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilePick {
    /// The panel's title ("Open Recording").
    pub title: String,
    /// `(name, extensions)` filters: `("Recording", ["cast"])`. Empty: any file.
    pub filters: Vec<(String, Vec<String>)>,
    /// The folder it opens in; the system's last one when `None`.
    pub directory: Option<PathBuf>,
    /// Pick a folder instead of a file.
    pub folder: bool,
}

impl FilePick {
    /// A file panel titled `title`.
    pub fn file(title: impl Into<String>) -> Self {
        Self { title: title.into(), ..Self::default() }
    }

    /// A folder panel titled `title`.
    pub fn folder(title: impl Into<String>) -> Self {
        Self { title: title.into(), folder: true, ..Self::default() }
    }

    /// Offers only files with one of `extensions` (no dot), named `name`.
    pub fn filter(mut self, name: impl Into<String>, extensions: &[&str]) -> Self {
        self.filters.push((name.into(), extensions.iter().map(|e| e.to_string()).collect()));
        self
    }

    /// Opens in `directory`.
    pub fn directory(mut self, directory: impl Into<PathBuf>) -> Self {
        self.directory = Some(directory.into());
        self
    }

    /// Whether `path` passes the filters (any path when there are none).
    pub fn accepts(&self, path: &std::path::Path) -> bool {
        if self.folder || self.filters.is_empty() {
            return true;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else { return false };
        self.filters.iter().flat_map(|(_, exts)| exts).any(|e| e.eq_ignore_ascii_case(ext))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn filters_match_extensions_case_insensitively() {
        let pick = FilePick::file("Open Recording").filter("Recording", &["cast"]);
        assert!(pick.accepts(Path::new("/r/a.cast")));
        assert!(pick.accepts(Path::new("/r/A.CAST")));
        assert!(!pick.accepts(Path::new("/r/a.txt")));
        assert!(!pick.accepts(Path::new("/r/cast")));
        assert!(FilePick::file("Any").accepts(Path::new("/r/a.txt")));
        assert!(FilePick::folder("Folder").filter("x", &["y"]).accepts(Path::new("/r")));
    }

    #[test]
    fn builds_the_request() {
        let pick = FilePick::folder("Choose").directory("/tmp");
        assert!(pick.folder);
        assert_eq!(pick.directory.as_deref(), Some(Path::new("/tmp")));
        assert_eq!(pick.title, "Choose");
    }
}
