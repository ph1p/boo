//! Git status decorations: parses `git status --porcelain=v1 -z` and answers
//! "what status does this path show" (Swift's `FileTreeGitStatus`). Pure.

use std::collections::HashMap;

use crate::model::relative_path;

/// One path's status, weakest first: a folder shows its strongest child.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GitStatus {
    Ignored,
    Untracked,
    Renamed,
    Added,
    Deleted,
    Modified,
    Conflicted,
}

impl GitStatus {
    /// The letter shown at the end of a row; none for ignored files.
    pub fn badge(self) -> &'static str {
        match self {
            Self::Ignored => "",
            Self::Untracked => "U",
            Self::Renamed => "R",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Modified => "M",
            Self::Conflicted => "!",
        }
    }

    /// The status for a porcelain `XY` code; `None` for an unchanged path.
    pub fn from_code(x: char, y: char) -> Option<Self> {
        Some(match (x, y) {
            ('?', '?') => Self::Untracked,
            ('!', '!') => Self::Ignored,
            ('U', _) | (_, 'U') | ('D', 'D') | ('A', 'A') => Self::Conflicted,
            ('R', _) | ('C', _) => Self::Renamed,
            ('A', _) => Self::Added,
            ('D', _) | (_, 'D') => Self::Deleted,
            (' ', ' ') => return None,
            _ => Self::Modified,
        })
    }
}

/// The repository root for a folder `root` given `git rev-parse
/// --show-prefix` (`sub/dir/` when `root` is two levels inside the repo).
pub fn repo_root(root: &str, prefix: &str) -> String {
    let depth = prefix.trim().split('/').filter(|p| !p.is_empty()).count();
    let mut out = root.trim_end_matches('/').to_string();
    for _ in 0..depth {
        match out.rfind('/') {
            Some(0) => out = "/".to_string(),
            Some(i) => out.truncate(i),
            None => break,
        }
    }
    if out.is_empty() {
        "/".to_string()
    } else {
        out
    }
}

/// Every changed path of one repository.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitStatusMap {
    repo_root: String,
    /// Paths relative to the repo root, without a trailing `/`.
    entries: HashMap<String, GitStatus>,
    /// The strongest non-ignored status of each folder's contents.
    folders: HashMap<String, GitStatus>,
}

impl GitStatusMap {
    /// Parses `git status --porcelain=v1 -z` output run in `repo_root`'s tree.
    pub fn parse(repo_root: &str, output: &str) -> Self {
        let mut map = Self { repo_root: repo_root.trim_end_matches('/').to_string(), ..Self::default() };
        if map.repo_root.is_empty() {
            map.repo_root = "/".to_string();
        }
        let mut records = output.split('\0');
        while let Some(record) = records.next() {
            let mut chars = record.chars();
            let (Some(x), Some(y), Some(' ')) = (chars.next(), chars.next(), chars.next()) else { continue };
            let path = record[3..].trim_end_matches('/');
            // A rename or copy record is followed by its original path.
            if x == 'R' || x == 'C' {
                records.next();
            }
            let Some(status) = GitStatus::from_code(x, y) else { continue };
            if path.is_empty() {
                continue;
            }
            map.insert(path, status);
        }
        map
    }

    fn insert(&mut self, path: &str, status: GitStatus) {
        let slot = self.entries.entry(path.to_string()).or_insert(status);
        *slot = (*slot).max(status);
        if status == GitStatus::Ignored {
            return;
        }
        let mut folder = path;
        while let Some(i) = folder.rfind('/') {
            folder = &folder[..i];
            let slot = self.folders.entry(folder.to_string()).or_insert(status);
            *slot = (*slot).max(status);
        }
        let slot = self.folders.entry(String::new()).or_insert(status);
        *slot = (*slot).max(status);
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The status `path` shows: its own entry, else an untracked or ignored
    /// folder it is inside, else for a folder the strongest of its contents.
    pub fn status(&self, path: &str, is_dir: bool) -> Option<GitStatus> {
        let rel = relative_path(path, &self.repo_root)?;
        if let Some(status) = self.entries.get(rel) {
            return Some(*status);
        }
        let mut ancestor = rel;
        while let Some(i) = ancestor.rfind('/') {
            ancestor = &ancestor[..i];
            if let Some(status @ (GitStatus::Untracked | GitStatus::Ignored)) = self.entries.get(ancestor) {
                return Some(*status);
            }
        }
        if is_dir {
            return self.folders.get(rel).copied();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        assert_eq!(GitStatus::from_code('?', '?'), Some(GitStatus::Untracked));
        assert_eq!(GitStatus::from_code('!', '!'), Some(GitStatus::Ignored));
        assert_eq!(GitStatus::from_code('U', 'U'), Some(GitStatus::Conflicted));
        assert_eq!(GitStatus::from_code('A', 'A'), Some(GitStatus::Conflicted));
        assert_eq!(GitStatus::from_code('R', ' '), Some(GitStatus::Renamed));
        assert_eq!(GitStatus::from_code('A', 'M'), Some(GitStatus::Added));
        assert_eq!(GitStatus::from_code(' ', 'D'), Some(GitStatus::Deleted));
        assert_eq!(GitStatus::from_code(' ', 'M'), Some(GitStatus::Modified));
        assert_eq!(GitStatus::from_code('M', 'M'), Some(GitStatus::Modified));
        assert_eq!(GitStatus::from_code(' ', ' '), None);
        assert!(GitStatus::Conflicted > GitStatus::Modified && GitStatus::Untracked > GitStatus::Ignored);
    }

    #[test]
    fn finds_the_repo_root_from_the_prefix() {
        assert_eq!(repo_root("/r/a/b", "a/b/\n"), "/r");
        assert_eq!(repo_root("/r", "\n"), "/r");
        assert_eq!(repo_root("/a", "a/"), "/");
    }

    #[test]
    fn parses_and_rolls_up() {
        let out = " M src/main.rs\0?? notes/\0R  new.rs\0old.rs\0!! target/\0A  src/deep/x.rs\0";
        let map = GitStatusMap::parse("/r", out);
        assert_eq!(map.status("/r/src/main.rs", false), Some(GitStatus::Modified));
        assert_eq!(map.status("/r/new.rs", false), Some(GitStatus::Renamed));
        assert_eq!(map.status("/r/old.rs", false), None, "orig path is skipped");
        assert_eq!(map.status("/r/notes/a.txt", false), Some(GitStatus::Untracked));
        assert_eq!(map.status("/r/target/debug", true), Some(GitStatus::Ignored));
        assert_eq!(map.status("/r/src", true), Some(GitStatus::Modified));
        assert_eq!(map.status("/r/src/deep", true), Some(GitStatus::Added));
        assert_eq!(map.status("/r/clean.rs", false), None);
        assert_eq!(map.status("/elsewhere/x", false), None);
    }

    #[test]
    fn ignored_files_do_not_color_folders() {
        let map = GitStatusMap::parse("/r", "!! a/b.log\0");
        assert_eq!(map.status("/r/a", true), None);
        assert_eq!(map.status("/r/a/b.log", false), Some(GitStatus::Ignored));
    }
}
