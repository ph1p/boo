//! The theme files Ghostty bundles (several hundred), offered next to the
//! curated built-ins (Swift's `GhosttyThemeCatalog`). Names are listed
//! lazily from disk and each file is parsed on first use.

use super::import::parse_ghostty;
use super::{builtin, TerminalTheme};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Where the theme files live.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// One file per theme, as Ghostty's own build lays them out.
    Directory(PathBuf),
    /// Every theme in one file: a line of `\u{1E}` plus the name starts each.
    Pack(PathBuf),
}

#[derive(Default)]
struct Cache {
    names: Option<Vec<String>>,
    /// Parse results by name; None records a file that did not parse.
    parsed: HashMap<String, Option<TerminalTheme>>,
    pack_index: Option<HashMap<String, Range<usize>>>,
}

pub struct Catalog {
    source: Option<Source>,
    cache: Mutex<Cache>,
}

impl Catalog {
    pub fn new(source: Option<Source>) -> Self {
        Self { source, cache: Mutex::new(Cache::default()) }
    }

    /// The catalog of the Ghostty resources found on this machine.
    pub fn shared() -> &'static Catalog {
        static SHARED: OnceLock<Catalog> = OnceLock::new();
        SHARED.get_or_init(|| Catalog::new(default_source()))
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Every theme name in the catalog, sorted case-insensitively, without
    /// the curated built-ins.
    pub fn names(&self) -> Vec<String> {
        if let Some(names) = &self.cache().names {
            return names.clone();
        }
        let curated: HashSet<&str> = builtin::all().iter().map(|t| t.name.as_str()).collect();
        let all: Vec<String> = match &self.source {
            Some(Source::Directory(dir)) => std::fs::read_dir(dir)
                .map(|entries| entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
                .unwrap_or_default(),
            Some(Source::Pack(_)) => self.index().into_keys().collect(),
            None => Vec::new(),
        };
        let mut list: Vec<String> =
            all.into_iter().filter(|n| !n.starts_with('.') && !curated.contains(n.as_str())).collect();
        list.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)));
        self.cache().names = Some(list.clone());
        list
    }

    /// The catalog theme named `name`, parsed on first use; None when there
    /// is no such file or it does not parse.
    pub fn theme(&self, name: &str) -> Option<TerminalTheme> {
        if self.source.is_none() || name.is_empty() || name.contains('/') || name.starts_with('.') {
            return None;
        }
        if let Some(hit) = self.cache().parsed.get(name) {
            return hit.clone();
        }
        let theme = self.text(name).and_then(|text| parse_ghostty(&text, name).ok()).map(|data| data.to_theme(false));
        self.cache().parsed.insert(name.to_string(), theme.clone());
        theme
    }

    /// The catalog name `query` stands for, ignoring case and surrounding
    /// blanks.
    pub fn canonical_name(&self, query: &str) -> Option<String> {
        let query = query.trim();
        if query.is_empty() {
            return None;
        }
        let names = self.names();
        names
            .iter()
            .find(|n| n.as_str() == query)
            .or_else(|| names.iter().find(|n| n.to_lowercase() == query.to_lowercase()))
            .cloned()
    }

    /// Names containing `query` (case-insensitive), prefix matches first,
    /// at most `limit`. An empty query lists from the start.
    pub fn search(&self, query: &str, limit: usize) -> Vec<String> {
        let needle = query.trim().to_lowercase();
        let names = self.names();
        let (mut starts, mut contains) = (Vec::new(), Vec::new());
        for name in &names {
            let lower = name.to_lowercase();
            if lower.starts_with(&needle) {
                starts.push(name.clone());
            } else if lower.contains(&needle) {
                contains.push(name.clone());
            }
        }
        starts.extend(contains);
        starts.truncate(limit);
        starts
    }

    /// The raw theme file text of catalog theme `name` (exact name).
    pub fn file_text(&self, name: &str) -> Option<String> {
        if self.source.is_none() || name.is_empty() || name.contains('/') || name.starts_with('.') {
            return None;
        }
        self.text(name)
    }

    fn text(&self, name: &str) -> Option<String> {
        match self.source.as_ref()? {
            Source::Directory(dir) => std::fs::read_to_string(dir.join(name)).ok(),
            Source::Pack(path) => {
                let range = self.index().get(name)?.clone();
                let data = std::fs::read(path).ok()?;
                let bytes = data.get(range)?;
                Some(String::from_utf8_lossy(bytes).into_owned())
            }
        }
    }

    fn index(&self) -> HashMap<String, Range<usize>> {
        if let Some(index) = &self.cache().pack_index {
            return index.clone();
        }
        let index = match &self.source {
            Some(Source::Pack(path)) => std::fs::read(path).map(|data| parse_pack(&data)).unwrap_or_default(),
            _ => HashMap::new(),
        };
        self.cache().pack_index = Some(index.clone());
        index
    }
}

/// Where each theme's text sits in a pack, by name.
pub fn parse_pack(bytes: &[u8]) -> HashMap<String, Range<usize>> {
    const SEPARATOR: u8 = 0x1E;
    const NEWLINE: u8 = 0x0A;
    let starts: Vec<usize> =
        (0..bytes.len()).filter(|&i| bytes[i] == SEPARATOR && (i == 0 || bytes[i - 1] == NEWLINE)).collect();
    let mut index = HashMap::new();
    for (k, &start) in starts.iter().enumerate() {
        let end = starts.get(k + 1).copied().unwrap_or(bytes.len());
        let name_end = bytes[start..end].iter().position(|&b| b == NEWLINE).map_or(end, |p| start + p);
        let name = String::from_utf8_lossy(&bytes[start + 1..name_end]).into_owned();
        if name.is_empty() {
            continue;
        }
        index.insert(name, (name_end + 1).min(end)..end);
    }
    index
}

/// The packed file when Ghostty's resources have one, else the themes
/// folder; None without Ghostty resources. `BOO_GHOSTTY_RESOURCES_DIR`
/// (or Ghostty's own `GHOSTTY_RESOURCES_DIR`) overrides the search.
pub fn default_source() -> Option<Source> {
    let resources = resources_dir()?;
    let pack = resources.join("themes.pack");
    Some(if pack.is_file() { Source::Pack(pack) } else { Source::Directory(resources.join("themes")) })
}

fn resources_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for var in ["BOO_GHOSTTY_RESOURCES_DIR", "GHOSTTY_RESOURCES_DIR"] {
        if let Some(dir) = std::env::var_os(var) {
            candidates.push(PathBuf::from(dir));
        }
    }
    if let Some(exe_dir) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
        // Inside an app bundle: Contents/MacOS/<exe> next to Contents/Resources.
        if let Some(contents) = exe_dir.parent() {
            candidates.push(contents.join("Resources/ghostty"));
        }
        candidates.push(exe_dir.join("ghostty-resources/ghostty"));
    }
    candidates.push(PathBuf::from("Vendor/ghostty/zig-out/share/ghostty"));
    candidates.push(PathBuf::from("/Applications/Boo.app/Contents/Resources/ghostty"));
    candidates.push(PathBuf::from("/Applications/Ghostty.app/Contents/Resources/ghostty"));
    candidates.push(PathBuf::from("/usr/share/ghostty"));
    candidates.into_iter().find(|dir| dir.join("themes.pack").is_file() || dir.join("themes").is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-theme-catalog-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const ZETA: &str = "background = #1e2127\nforeground = #abb2bf\npalette = 1=#e06c75\n";

    #[test]
    fn lists_and_parses_a_directory() {
        let dir = scratch("dir");
        std::fs::write(dir.join("Zeta Test"), ZETA).unwrap();
        std::fs::write(dir.join("Boo Dark"), ZETA).unwrap();
        std::fs::write(dir.join(".hidden"), ZETA).unwrap();
        let catalog = Catalog::new(Some(Source::Directory(dir.clone())));
        assert_eq!(catalog.names(), vec!["Zeta Test".to_string()]);
        let theme = catalog.theme("Zeta Test").unwrap();
        assert!(!theme.is_custom);
        assert_eq!(crate::themes::hex(theme.background), "#1E2127");
        assert!(catalog.theme("Missing").is_none());
        assert!(catalog.theme("../etc/passwd").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reads_a_pack() {
        let dir = scratch("pack");
        let pack = dir.join("themes.pack");
        // The last body has no trailing newline.
        let text = format!("\u{1E}Zeta Test\n{ZETA}\u{1E}Alpha (Light)\nbackground = #fafafa\nforeground = #383a42");
        std::fs::write(&pack, text).unwrap();
        let catalog = Catalog::new(Some(Source::Pack(pack)));
        assert_eq!(catalog.names(), vec!["Alpha (Light)".to_string(), "Zeta Test".to_string()]);
        assert_eq!(crate::themes::hex(catalog.theme("Alpha (Light)").unwrap().background), "#FAFAFA");
        assert_eq!(catalog.theme("Zeta Test").unwrap().ansi[1], (0xE0, 0x6C, 0x75));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn no_source_is_empty() {
        let catalog = Catalog::new(None);
        assert!(catalog.names().is_empty());
        assert!(catalog.theme("Zeta Test").is_none());
    }

    #[test]
    fn finds_names_ignoring_case_and_searches() {
        let dir = scratch("search");
        for name in ["Zeta Test", "Alpha Zed", "Beta"] {
            std::fs::write(dir.join(name), ZETA).unwrap();
        }
        let catalog = Catalog::new(Some(Source::Directory(dir.clone())));
        assert_eq!(catalog.canonical_name("zeta test").as_deref(), Some("Zeta Test"));
        assert_eq!(catalog.canonical_name(" BETA "), Some("Beta".to_string()));
        assert_eq!(catalog.canonical_name("missing"), None);
        assert_eq!(catalog.canonical_name(""), None);
        assert_eq!(catalog.search("ze", 10), vec!["Zeta Test".to_string(), "Alpha Zed".to_string()]);
        assert_eq!(catalog.search("", 2).len(), 2);
        assert!(catalog.file_text("../x").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
