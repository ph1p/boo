//! The files under a folder, for a file picker: what `git ls-files` lists
//! (tracked and untracked, without ignored ones), or a bounded walk that
//! skips hidden and build folders and the root `.gitignore` patterns.
//!
//! Both run off the UI thread (see [`crate::poll::Task`]) and stop at a
//! file count and a time budget, so a home folder or a huge monorepo cannot
//! stall the picker.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Folders the walk never enters.
pub const SKIPPED: &[&str] =
    &["node_modules", "target", "build", "dist", "DerivedData", "__pycache__", "Pods", "vendor", "out", "coverage"];

/// The files under a folder, as paths relative to it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub root: PathBuf,
    /// Relative paths with `/` separators, shallow ones first.
    pub files: Vec<String>,
    /// Stopped at the limit or the time budget.
    pub truncated: bool,
}

/// Lists up to `limit` files under `root` within `budget`.
pub fn list(root: &Path, limit: usize, budget: Duration) -> Listing {
    let mut listing = git(root, limit, budget).unwrap_or_else(|| walk(root, limit, budget));
    listing.root = root.to_path_buf();
    sort(&mut listing.files);
    listing
}

/// Shallow paths first, then by path: the files near the root lead an
/// empty query.
pub fn sort(files: &mut [String]) {
    files.sort_by(|a, b| depth(a).cmp(&depth(b)).then_with(|| a.cmp(b)));
}

fn depth(path: &str) -> usize {
    path.bytes().filter(|b| *b == b'/').count()
}

/// `git ls-files` in a work tree: tracked and untracked files, minus the
/// ignored ones. `None` outside a repository or when git fails.
fn git(root: &Path, limit: usize, budget: Duration) -> Option<Listing> {
    let root_arg = root.to_string_lossy();
    let output = crate::process::run(
        "git",
        &["-C", &root_arg, "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        None,
        budget,
    )
    .ok()?;
    if output.status != Some(0) {
        return None;
    }
    Some(parse_ls_files(&output.stdout, limit))
}

/// The paths of `git ls-files -z` output, without duplicates (a file both
/// staged and modified shows once) and capped at `limit`.
pub fn parse_ls_files(stdout: &str, limit: usize) -> Listing {
    let mut files: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut truncated = false;
    for path in stdout.split('\0').filter(|p| !p.is_empty()) {
        if files.len() >= limit {
            truncated = true;
            break;
        }
        if seen.insert(path) {
            files.push(path.to_string());
        }
    }
    Listing { root: PathBuf::new(), files, truncated }
}

/// A root `.gitignore`'s simple patterns: names (`*.log`, `tmp`, `/out`,
/// `cache/`). Negations and nested patterns are skipped.
#[derive(Clone, Debug, Default)]
pub struct Ignore {
    patterns: Vec<(String, bool)>,
}

impl Ignore {
    pub fn parse(text: &str) -> Self {
        let patterns = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with('!'))
            .filter_map(|line| {
                let dir_only = line.ends_with('/');
                let line = line.trim_start_matches('/').trim_end_matches('/');
                (!line.is_empty() && !line.contains('/')).then(|| (line.to_string(), dir_only))
            })
            .collect();
        Self { patterns }
    }

    /// Whether an entry called `name` is ignored.
    pub fn matches(&self, name: &str, is_dir: bool) -> bool {
        self.patterns.iter().any(|(pattern, dir_only)| (is_dir || !dir_only) && glob(pattern, name))
    }
}

/// `*` and `?` wildcards over a whole name.
pub fn glob(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ni));
            pi += 1;
        } else if let Some((sp, sn)) = star {
            pi = sp + 1;
            ni = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// A breadth-first walk, for folders outside git.
fn walk(root: &Path, limit: usize, budget: Duration) -> Listing {
    let started = Instant::now();
    let ignore = std::fs::read_to_string(root.join(".gitignore")).map(|t| Ignore::parse(&t)).unwrap_or_default();
    let mut files = Vec::new();
    let mut queue: VecDeque<(PathBuf, String)> = VecDeque::from([(root.to_path_buf(), String::new())]);
    let mut truncated = false;
    'walk: while let Some((dir, prefix)) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            if files.len() >= limit || started.elapsed() > budget {
                truncated = true;
                break 'walk;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            // Symlinks are listed, never followed.
            let Ok(kind) = entry.file_type() else { continue };
            let is_dir = kind.is_dir();
            if name.starts_with('.') || ignore.matches(&name, is_dir) {
                continue;
            }
            let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            if is_dir {
                if !SKIPPED.contains(&name.as_str()) {
                    queue.push_back((entry.path(), path));
                }
            } else {
                files.push(path);
            }
        }
    }
    Listing { root: PathBuf::new(), files, truncated }
}

/// Splits a relative path into its folder and file name.
pub fn split(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some((dir, name)) => (dir, name),
        None => ("", path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ls_files_output_dedupes_and_caps() {
        let listing = parse_ls_files("a.rs\0src/b.rs\0a.rs\0c.rs\0", 2);
        assert_eq!(listing.files, ["a.rs", "src/b.rs"]);
        assert!(listing.truncated);
        let listing = parse_ls_files("a.rs\0a.rs\0", 10);
        assert_eq!(listing.files, ["a.rs"]);
        assert!(!listing.truncated);
    }

    #[test]
    fn shallow_paths_sort_first() {
        let mut files = vec!["src/z.rs".to_string(), "b.rs".into(), "a/b/c.rs".into(), "a.rs".into()];
        sort(&mut files);
        assert_eq!(files, ["a.rs", "b.rs", "src/z.rs", "a/b/c.rs"]);
    }

    #[test]
    fn globs_match_whole_names() {
        assert!(glob("*.log", "app.log"));
        assert!(!glob("*.log", "app.logs"));
        assert!(glob("tmp", "tmp"));
        assert!(glob("a?c", "abc"));
        assert!(glob("*", "x"));
        assert!(!glob("tmp", "tmp2"));
    }

    #[test]
    fn ignore_reads_simple_patterns() {
        let ignore = Ignore::parse("# comment\n*.log\n/out\ncache/\n!keep.log\nsrc/gen/x\n");
        assert!(ignore.matches("a.log", false));
        assert!(ignore.matches("out", true));
        assert!(ignore.matches("cache", true));
        assert!(!ignore.matches("cache", false));
        assert!(!ignore.matches("x", false));
    }

    #[test]
    fn walk_skips_hidden_build_and_ignored() {
        let root = std::env::temp_dir().join(format!("boo-picker-walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["src", ".git", "node_modules/x", "logs"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        for file in ["a.rs", "src/b.rs", ".hidden", "node_modules/x/y.js", "debug.log", "logs/z.txt"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        std::fs::write(root.join(".gitignore"), "*.log\nlogs/\n").unwrap();
        let listing = walk(&root, 100, Duration::from_secs(5));
        let mut files = listing.files.clone();
        sort(&mut files);
        assert_eq!(files, ["a.rs", "src/b.rs"]);
        let capped = walk(&root, 1, Duration::from_secs(5));
        assert_eq!(capped.files.len(), 1);
        assert!(capped.truncated);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn split_separates_folder_and_name() {
        assert_eq!(split("src/app/main.rs"), ("src/app", "main.rs"));
        assert_eq!(split("main.rs"), ("", "main.rs"));
    }
}
