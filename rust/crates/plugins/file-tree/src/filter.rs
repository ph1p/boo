//! The filter bar's search: an index of every file under the root and a
//! fuzzy ranking over it (Swift's `FileTreeIndex` and `FileTreeFuzzy`). Pure.

use std::collections::HashSet;

/// Folders the index walk never enters.
pub const SKIPPED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    ".build",
    ".swiftpm",
    "DerivedData",
    "Pods",
    ".next",
    ".venv",
    "venv",
    "__pycache__",
    ".gradle",
    ".cache",
];

/// The most entries one index holds.
pub const INDEX_LIMIT: usize = 50_000;
/// The most results the filter shows.
pub const RESULT_LIMIT: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexEntry {
    /// Path relative to the root, joined by `/`.
    pub rel: String,
    pub is_dir: bool,
}

impl IndexEntry {
    pub fn name(&self) -> &str {
        self.rel.rsplit('/').next().unwrap_or(&self.rel)
    }
}

fn has_hidden_component(rel: &str) -> bool {
    rel.split('/').any(|c| c.starts_with('.'))
}

/// Index entries from `git ls-files -z --cached --others --exclude-standard`
/// output: the files plus every folder they imply.
pub fn parse_ls_files(output: &str, show_hidden: bool, limit: usize) -> Vec<IndexEntry> {
    let mut seen_dirs = HashSet::new();
    let mut seen_files = HashSet::new();
    let mut out = Vec::new();
    for rel in output.split('\0').map(|p| p.trim_end_matches('/')).filter(|p| !p.is_empty()) {
        if out.len() >= limit {
            break;
        }
        if !show_hidden && has_hidden_component(rel) {
            continue;
        }
        let mut end = 0;
        while let Some(i) = rel[end..].find('/') {
            let dir = &rel[..end + i];
            if seen_dirs.insert(dir.to_string()) {
                out.push(IndexEntry { rel: dir.to_string(), is_dir: true });
            }
            end += i + 1;
        }
        if seen_files.insert(rel.to_string()) {
            out.push(IndexEntry { rel: rel.to_string(), is_dir: false });
        }
    }
    out
}

/// One ranked result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub entry: IndexEntry,
    pub score: i32,
    /// Character indices of the matched letters, in the name or, when
    /// `in_path`, in the relative path.
    pub highlights: Vec<usize>,
    pub in_path: bool,
}

fn is_separator(c: char) -> bool {
    "/._- ".contains(c)
}

/// How well `query` matches `text` as an in-order subsequence, ignoring
/// case, with the matched character indices; `None` when it does not.
pub fn score(query: &str, text: &str) -> Option<(i32, Vec<usize>)> {
    let query: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    if query.is_empty() {
        return Some((0, Vec::new()));
    }
    let text: Vec<char> = text.chars().collect();
    let mut qi = 0;
    let mut total = 0;
    let mut hits = Vec::new();
    for (i, &c) in text.iter().enumerate() {
        if qi == query.len() {
            break;
        }
        if c.to_lowercase().next() != Some(query[qi]) {
            continue;
        }
        total += 1;
        if i == 0 {
            total += 8;
        } else {
            let prev = text[i - 1];
            if is_separator(prev) || (prev.is_lowercase() && c.is_uppercase()) {
                total += 5;
            }
            if hits.last() == Some(&(i - 1)) {
                total += 4;
            }
        }
        hits.push(i);
        qi += 1;
    }
    if qi < query.len() {
        return None;
    }
    if query.len() == text.len() {
        total += 10;
    }
    Some((total, hits))
}

/// One entry against `query`: a query with `/` matches the relative path;
/// otherwise the name, weighted over depth, with the path as a fallback.
pub fn match_entry(entry: &IndexEntry, query: &str) -> Option<Match> {
    let query = query.trim();
    if !query.contains('/') {
        if let Some((s, highlights)) = score(query, entry.name()) {
            let depth = entry.rel.matches('/').count() as i32;
            return Some(Match { entry: entry.clone(), score: s * 4 - depth, highlights, in_path: false });
        }
    }
    let (s, highlights) = score(query, &entry.rel)?;
    Some(Match { entry: entry.clone(), score: s, highlights, in_path: true })
}

/// The best `limit` matches for `query`, best first, ties by path.
pub fn rank(entries: &[IndexEntry], query: &str, limit: usize) -> Vec<Match> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let mut matches: Vec<Match> = entries.iter().filter_map(|e| match_entry(e, query)).collect();
    matches.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.entry.rel.cmp(&b.entry.rel)));
    matches.truncate(limit);
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(rel: &str) -> IndexEntry {
        IndexEntry { rel: rel.into(), is_dir: false }
    }

    #[test]
    fn ls_files_adds_folders_and_hides_dot_paths() {
        let got = parse_ls_files("src/a.rs\0src/b/c.rs\0.github/ci.yml\0README.md\0", false, 100);
        let rels: Vec<&str> = got.iter().map(|e| e.rel.as_str()).collect();
        assert_eq!(rels, ["src", "src/a.rs", "src/b", "src/b/c.rs", "README.md"]);
        assert!(got[0].is_dir && !got[1].is_dir);
        assert_eq!(parse_ls_files(".env\0", true, 100), [file(".env")]);
        assert_eq!(parse_ls_files("a\0b\0c\0", false, 2).len(), 2);
    }

    #[test]
    fn scores_reward_starts_boundaries_and_runs() {
        assert_eq!(score("abc", "xyz"), None);
        let (s, hits) = score("fb", "FooBar").unwrap();
        assert_eq!(hits, [0, 3]);
        assert_eq!(s, 1 + 8 + 1 + 5);
        let (exact, _) = score("main", "main").unwrap();
        let (prefix, _) = score("main", "main.rs").unwrap();
        assert!(exact > prefix);
        let (run, _) = score("ab", "ab_x").unwrap();
        let (gap, _) = score("ab", "a_xb").unwrap();
        assert!(run > gap);
    }

    #[test]
    fn ranks_names_over_depth_and_paths() {
        let entries = [file("deep/dir/main.rs"), file("main.rs"), file("src/other.rs"), file("mainly/x.txt")];
        let got = rank(&entries, "main", 10);
        assert_eq!(got[0].entry.rel, "main.rs");
        assert_eq!(got[1].entry.rel, "deep/dir/main.rs");
        assert!(!got[0].in_path);
        assert!(got.iter().any(|m| m.entry.rel == "mainly/x.txt" && m.in_path));
        let by_path = rank(&entries, "src/oth", 10);
        assert_eq!(by_path.len(), 1);
        assert!(by_path[0].in_path);
        assert!(rank(&entries, "  ", 10).is_empty());
    }
}
