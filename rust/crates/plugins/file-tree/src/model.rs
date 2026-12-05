//! The tree state: directory listings, open folders and the rows they flatten
//! into. Pure: no egui and no I/O, so every rule here is unit-tested.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// Hands out tree revisions, unique across trees, so a tree made again for
/// the same root never repeats an old one.
static REVISIONS: AtomicU64 = AtomicU64::new(1);

/// One file or folder inside a listed directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// Built from the parent's path, never resolved, so every level of the
    /// tree keeps the same path form (`/var/...` stays `/var/...`).
    pub path: String,
    pub is_dir: bool,
}

impl Entry {
    pub fn new(name: impl Into<String>, path: impl Into<String>, is_dir: bool) -> Self {
        Self { name: name.into(), path: path.into(), is_dir }
    }
}

/// Folders first, then by name, ignoring case.
pub fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then(a.name.cmp(&b.name))
    });
}

/// Dot files are hidden unless the "Show hidden files" setting is on.
pub fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// The result of reading one directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listing {
    Loaded(Vec<Entry>),
    /// The directory could not be read (permissions, gone).
    Failed,
}

/// What one flattened row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowKind {
    Node(Entry),
    /// An open folder with nothing (visible) in it.
    Empty,
    /// An open folder that could not be read.
    Failed,
    /// An open folder whose listing is still on its way.
    Loading,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub kind: RowKind,
    /// 0 for the root's children.
    pub depth: usize,
    /// For a folder node: whether it is open.
    pub expanded: bool,
}

/// One root folder's tree. Listings are cached per directory and kept while
/// a folder is closed, so reopening it is instant; the periodic refresh keeps
/// the visible ones current.
#[derive(Clone, Debug, Default)]
pub struct Tree {
    root: String,
    listings: HashMap<String, Listing>,
    expanded: HashSet<String>,
    loading: HashSet<String>,
    /// Each listed folder's modification time when it was read: a refresh
    /// skips folders that did not change.
    mtimes: HashMap<String, SystemTime>,
    /// Bumped whenever the rows could change, so a view can cache them.
    revision: u64,
}

impl Tree {
    pub fn new(root: impl Into<String>) -> Self {
        let mut tree = Self { root: root.into(), ..Self::default() };
        tree.bump();
        tree
    }

    pub fn root(&self) -> &str {
        &self.root
    }

    /// Changes whenever [`Tree::rows`] could return something else.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn bump(&mut self) {
        self.revision = REVISIONS.fetch_add(1, Ordering::Relaxed);
    }

    /// `dir`'s modification time when its listing was read.
    pub fn mtime(&self, dir: &str) -> Option<SystemTime> {
        self.mtimes.get(dir).copied()
    }

    pub fn set_mtime(&mut self, dir: &str, mtime: Option<SystemTime>) {
        match mtime {
            Some(t) => self.mtimes.insert(dir.to_string(), t),
            None => self.mtimes.remove(dir),
        };
    }

    pub fn listing(&self, dir: &str) -> Option<&Listing> {
        self.listings.get(dir)
    }

    pub fn is_expanded(&self, path: &str) -> bool {
        self.expanded.contains(path)
    }

    pub fn is_loading(&self, dir: &str) -> bool {
        self.loading.contains(dir)
    }

    /// Whether any listing is on its way.
    pub fn any_loading(&self) -> bool {
        !self.loading.is_empty()
    }

    pub fn expanded_paths(&self) -> HashSet<String> {
        self.expanded.clone()
    }

    /// Opens the folders in `paths` (a saved expansion).
    pub fn restore_expanded(&mut self, paths: HashSet<String>) {
        self.expanded.extend(paths);
        self.bump();
    }

    pub fn expand(&mut self, path: &str) {
        if self.expanded.insert(path.to_string()) {
            self.bump();
        }
    }

    pub fn collapse(&mut self, path: &str) {
        if self.expanded.remove(path) {
            self.bump();
        }
    }

    pub fn toggle(&mut self, path: &str) {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_string());
        }
        self.bump();
    }

    /// Closes every folder.
    pub fn collapse_all(&mut self) {
        self.expanded.clear();
        self.bump();
    }

    /// Closes every folder below `path`, leaving `path` itself as it is.
    pub fn collapse_below(&mut self, path: &str) {
        let prefix = format!("{}/", path.trim_end_matches('/'));
        self.expanded.retain(|p| !p.starts_with(&prefix));
        self.bump();
    }

    /// Opens every folder between the root and `path`, so `path` shows.
    pub fn reveal(&mut self, path: &str) {
        let Some(rel) = relative_path(path, &self.root) else { return };
        let mut current = self.root.trim_end_matches('/').to_string();
        let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            current = join(&current, part);
            self.expanded.insert(current.clone());
        }
        self.bump();
    }

    /// Stores a listing for `dir` (`None`: unreadable). Returns whether what
    /// the tree shows changed.
    pub fn apply(&mut self, dir: &str, entries: Option<Vec<Entry>>) -> bool {
        self.loading.remove(dir);
        let listing = match entries {
            Some(entries) => Listing::Loaded(entries),
            None => Listing::Failed,
        };
        if self.listings.get(dir) == Some(&listing) {
            return false;
        }
        self.listings.insert(dir.to_string(), listing);
        self.bump();
        true
    }

    /// Drops every listing, so the next frame reads the open folders again.
    pub fn invalidate(&mut self) {
        self.listings.clear();
        self.mtimes.clear();
        self.bump();
    }

    /// The root plus every open folder the user can currently see.
    pub fn visible_dirs(&self, show_hidden: bool) -> Vec<String> {
        let mut out = vec![self.root.clone()];
        let mut i = 0;
        while i < out.len() {
            if let Some(Listing::Loaded(entries)) = self.listings.get(&out[i]) {
                let open: Vec<String> = entries
                    .iter()
                    .filter(|e| e.is_dir && (show_hidden || !is_hidden(&e.name)) && self.expanded.contains(&e.path))
                    .map(|e| e.path.clone())
                    .collect();
                out.extend(open);
            }
            i += 1;
        }
        out
    }

    /// Visible directories without a listing that no load is reading yet.
    /// Marks them as loading: the caller must start a load for each.
    pub fn take_needed(&mut self, show_hidden: bool) -> Vec<String> {
        let needed: Vec<String> = self
            .visible_dirs(show_hidden)
            .into_iter()
            .filter(|d| !self.listings.contains_key(d) && !self.loading.contains(d))
            .collect();
        self.mark_loading(&needed);
        needed
    }

    /// Visible directories that have a listing and no load in flight: the
    /// ones a periodic refresh rereads. Marks them as loading.
    pub fn take_refresh(&mut self, show_hidden: bool) -> Vec<String> {
        let dirs: Vec<String> = self
            .visible_dirs(show_hidden)
            .into_iter()
            .filter(|d| self.listings.contains_key(d) && !self.loading.contains(d))
            .collect();
        self.mark_loading(&dirs);
        dirs
    }

    pub fn mark_loading(&mut self, dirs: &[String]) {
        self.loading.extend(dirs.iter().cloned());
    }

    /// A load for `dirs` was dropped without a result.
    pub fn cancel_loading(&mut self, dirs: &[String]) {
        for dir in dirs {
            self.loading.remove(dir);
        }
    }

    /// Moves open-folder state from `old` (and below) to `new` after a rename.
    pub fn renamed(&mut self, old: &str, new: &str) {
        let prefix = format!("{old}/");
        let moved: Vec<String> =
            self.expanded.iter().filter(|p| p.as_str() == old || p.starts_with(&prefix)).cloned().collect();
        for path in moved {
            self.expanded.remove(&path);
            self.expanded.insert(format!("{new}{}", &path[old.len()..]));
        }
        self.bump();
    }

    /// The tree as rows, top to bottom.
    pub fn rows(&self, show_hidden: bool) -> Vec<Row> {
        let mut rows = Vec::new();
        self.collect(&self.root, 0, show_hidden, &mut rows);
        rows
    }

    fn collect(&self, dir: &str, depth: usize, show_hidden: bool, rows: &mut Vec<Row>) {
        let placeholder = |kind| Row { kind, depth, expanded: false };
        match self.listings.get(dir) {
            None => rows.push(placeholder(RowKind::Loading)),
            Some(Listing::Failed) => rows.push(placeholder(RowKind::Failed)),
            Some(Listing::Loaded(entries)) => {
                let before = rows.len();
                for entry in entries.iter().filter(|e| show_hidden || !is_hidden(&e.name)) {
                    let expanded = entry.is_dir && self.expanded.contains(&entry.path);
                    rows.push(Row { kind: RowKind::Node(entry.clone()), depth, expanded });
                    if expanded {
                        self.collect(&entry.path, depth + 1, show_hidden, rows);
                    }
                }
                if rows.len() == before {
                    rows.push(placeholder(RowKind::Empty));
                }
            }
        }
    }
}

/// `child` joined onto `dir` with one `/`.
pub fn join(dir: &str, child: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{child}")
    } else {
        format!("{dir}/{child}")
    }
}

/// The folder that holds `path`; `path` itself for `/`.
pub fn parent(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) => "/".to_string(),
        Some(i) => trimmed[..i].to_string(),
        None => path.to_string(),
    }
}

/// The last path component.
pub fn file_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    trimmed.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(path)
}

/// `path` relative to `root` (`""` for the root itself), or `None` outside it.
pub fn relative_path<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    let root = root.trim_end_matches('/');
    if path == root {
        return Some("");
    }
    path.strip_prefix(root).and_then(|rest| rest.strip_prefix('/'))
}

/// `path` with the home folder written as `~`.
pub fn abbreviate(path: &str, home: &str) -> String {
    if home.is_empty() || home == "/" {
        return path.to_string();
    }
    match relative_path(path, home) {
        Some("") => "~".to_string(),
        Some(rest) => format!("~/{rest}"),
        None => path.to_string(),
    }
}

/// The navigation bar's label for `root`: its name when it is the terminal
/// folder, `./sub` inside it, else the `~`-abbreviated path.
pub fn display_path(root: &str, terminal_cwd: &str, home: &str) -> String {
    if root == terminal_cwd {
        return file_name(root).to_string();
    }
    if !terminal_cwd.is_empty() {
        if let Some(rel) = relative_path(root, terminal_cwd).filter(|r| !r.is_empty()) {
            return format!("./{rel}");
        }
    }
    abbreviate(root, home)
}

/// The `n`th name tried for a duplicate of `name`: `a copy.txt`, then
/// `a copy 2.txt`, `a copy 3.txt`, ...
pub fn duplicate_name(name: &str, n: usize) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    if n <= 1 {
        format!("{stem} copy{ext}")
    } else {
        format!("{stem} copy {n}{ext}")
    }
}

/// A name typed into the tree (create or rename), cleaned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameTarget {
    /// Path relative to the folder the name was typed in, joined by `/`.
    pub path: String,
    /// The input ended in `/`: create a folder even from "New File".
    pub forces_directory: bool,
}

/// Cleans a typed name. Surrounding blanks and empty components are dropped.
/// With `allow_nesting`, `a/b/c.txt` is a path whose missing folders get
/// created; without it any `/` is rejected. `None` for empty input and for
/// `.` or `..` components, so a name never leaves its folder.
pub fn name_target(input: &str, allow_nesting: bool) -> Option<NameTarget> {
    let trimmed = input.trim();
    if trimmed.is_empty() || (!allow_nesting && trimmed.contains('/')) {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('/').map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() || parts.iter().any(|p| *p == "." || *p == ".." || p.contains('\0')) {
        return None;
    }
    Some(NameTarget { path: parts.join("/"), forces_directory: trimmed.ends_with('/') })
}

/// Where one terminal's explorer is browsing, apart from the shell's cwd
/// (Swift's `FileTreeBrowseState`). Attached it shows the terminal's cwd;
/// browsing elsewhere detaches it until re-linked, or, with "follow
/// terminal" on, until the shell changes directory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowseState {
    detached: Option<String>,
    back: Vec<String>,
    forward: Vec<String>,
    last_terminal_cwd: Option<String>,
}

impl BrowseState {
    pub const HISTORY_LIMIT: usize = 50;

    pub fn is_detached(&self) -> bool {
        self.detached.is_some()
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn root(&self, terminal_cwd: &str) -> String {
        self.detached.clone().unwrap_or_else(|| terminal_cwd.to_string())
    }

    /// Shows `path`, detached from the terminal, and records it in history.
    pub fn browse(&mut self, path: &str, terminal_cwd: &str) {
        let current = self.root(terminal_cwd);
        if path == current {
            return;
        }
        push(&mut self.back, current);
        self.forward.clear();
        self.detached = Some(path.to_string());
    }

    pub fn go_back(&mut self, terminal_cwd: &str) {
        let Some(target) = self.back.pop() else { return };
        let current = self.root(terminal_cwd);
        push(&mut self.forward, current);
        self.detached = Some(target);
    }

    pub fn go_forward(&mut self, terminal_cwd: &str) {
        let Some(target) = self.forward.pop() else { return };
        let current = self.root(terminal_cwd);
        push(&mut self.back, current);
        self.detached = Some(target);
    }

    /// Re-links to the terminal's cwd; the folder left stays reachable by Back.
    pub fn attach(&mut self, terminal_cwd: &str) {
        let Some(current) = self.detached.take() else { return };
        if current != terminal_cwd {
            push(&mut self.back, current);
            self.forward.clear();
        }
    }

    /// The one per-frame step. When the shell moved since the last call and
    /// `follow` is on, a detached explorer re-attaches; a browsed folder that
    /// `exists` rejects is dropped without entering history. Returns whether
    /// the shown root changed.
    pub fn reconcile(&mut self, terminal_cwd: &str, follow: bool, exists: impl FnOnce(&str) -> bool) -> bool {
        let last = self.last_terminal_cwd.replace(terminal_cwd.to_string());
        let Some(shown) = self.detached.clone() else { return false };
        if follow && last.is_some_and(|l| l != terminal_cwd) {
            self.attach(terminal_cwd);
            return true;
        }
        if exists(&shown) {
            return false;
        }
        self.detached = None;
        true
    }
}

fn push(stack: &mut Vec<String>, path: String) {
    if stack.last() == Some(&path) {
        return;
    }
    stack.push(path);
    if stack.len() > BrowseState::HISTORY_LIMIT {
        let extra = stack.len() - BrowseState::HISTORY_LIMIT;
        stack.drain(..extra);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, dir: &str, is_dir: bool) -> Entry {
        Entry::new(name, join(dir, name), is_dir)
    }

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match &r.kind {
                RowKind::Node(e) => format!("{}{}", "  ".repeat(r.depth), e.name),
                other => format!("{}<{other:?}>", "  ".repeat(r.depth)),
            })
            .collect()
    }

    #[test]
    fn sorts_folders_first_ignoring_case() {
        let mut v =
            vec![e("b.txt", "/r", false), e("Zed", "/r", true), e("a.txt", "/r", false), e("alpha", "/r", true)];
        sort_entries(&mut v);
        let got: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(got, ["alpha", "Zed", "a.txt", "b.txt"]);
    }

    #[test]
    fn flattens_open_folders_and_hides_dot_files() {
        let mut t = Tree::new("/r");
        assert_eq!(names(&t.rows(false)), ["<Loading>"]);
        assert_eq!(t.take_needed(false), ["/r"]);
        assert!(t.take_needed(false).is_empty(), "a dir is only handed out once");
        t.apply("/r", Some(vec![e("src", "/r", true), e(".git", "/r", true), e("a.rs", "/r", false)]));
        assert_eq!(names(&t.rows(false)), ["src", "a.rs"]);
        assert_eq!(names(&t.rows(true)), ["src", ".git", "a.rs"]);
        t.toggle("/r/src");
        assert_eq!(names(&t.rows(false)), ["src", "  <Loading>", "a.rs"]);
        assert_eq!(t.take_needed(false), ["/r/src"]);
        t.apply("/r/src", Some(vec![]));
        assert_eq!(names(&t.rows(false)), ["src", "  <Empty>", "a.rs"]);
        t.toggle("/r/src");
        assert_eq!(names(&t.rows(false)), ["src", "a.rs"]);
    }

    #[test]
    fn hidden_open_folders_are_not_visible_dirs() {
        let mut t = Tree::new("/r");
        t.apply("/r", Some(vec![e(".git", "/r", true), e("src", "/r", true)]));
        t.expand("/r/.git");
        t.expand("/r/src");
        assert_eq!(t.visible_dirs(false), ["/r", "/r/src"]);
        assert_eq!(t.visible_dirs(true), ["/r", "/r/.git", "/r/src"]);
    }

    #[test]
    fn failed_listing_and_change_detection() {
        let mut t = Tree::new("/r");
        t.apply("/r", Some(vec![e("x", "/r", true)]));
        t.expand("/r/x");
        assert!(t.apply("/r/x", None));
        assert!(!t.apply("/r/x", None), "same listing is no change");
        assert_eq!(names(&t.rows(false)), ["x", "  <Failed>"]);
        assert_eq!(t.take_refresh(false), ["/r", "/r/x"]);
        assert!(t.is_loading("/r/x"));
    }

    #[test]
    fn revisions_track_visible_changes_and_mtimes_reset() {
        let mut t = Tree::new("/r");
        assert_ne!(Tree::new("/r").revision(), t.revision(), "a new tree never reuses a revision");
        let start = t.revision();
        assert!(t.apply("/r", Some(vec![e("x", "/r", true)])));
        let listed = t.revision();
        assert_ne!(listed, start);
        t.apply("/r", Some(vec![e("x", "/r", true)]));
        assert_eq!(t.revision(), listed, "an unchanged listing keeps the rows");
        t.expand("/r/x");
        let expanded = t.revision();
        assert_ne!(expanded, listed);
        t.expand("/r/x");
        assert_eq!(t.revision(), expanded);
        let now = SystemTime::now();
        t.set_mtime("/r", Some(now));
        assert_eq!(t.mtime("/r"), Some(now));
        t.invalidate();
        assert_eq!(t.mtime("/r"), None);
        assert_ne!(t.revision(), expanded);
    }

    #[test]
    fn collapse_below_and_reveal() {
        let mut t = Tree::new("/r");
        t.reveal("/r/a/b/c.txt");
        assert!(t.is_expanded("/r/a") && t.is_expanded("/r/a/b"));
        assert!(!t.is_expanded("/r/a/b/c.txt"));
        t.collapse_below("/r/a");
        assert!(t.is_expanded("/r/a") && !t.is_expanded("/r/a/b"));
        t.reveal("/elsewhere/x");
        assert_eq!(t.expanded_paths().len(), 1);
    }

    #[test]
    fn rename_moves_open_state() {
        let mut t = Tree::new("/r");
        t.expand("/r/a");
        t.expand("/r/a/b");
        t.expand("/r/ab");
        t.renamed("/r/a", "/r/z");
        assert!(t.is_expanded("/r/z") && t.is_expanded("/r/z/b") && t.is_expanded("/r/ab"));
        assert!(!t.is_expanded("/r/a"));
    }

    #[test]
    fn paths() {
        assert_eq!(parent("/a/b"), "/a");
        assert_eq!(parent("/a"), "/");
        assert_eq!(file_name("/a/b/"), "b");
        assert_eq!(relative_path("/a/b/c", "/a"), Some("b/c"));
        assert_eq!(relative_path("/ab", "/a"), None);
        assert_eq!(relative_path("/a", "/a/"), Some(""));
        assert_eq!(abbreviate("/Users/me/dev", "/Users/me"), "~/dev");
        assert_eq!(abbreviate("/Users/me", "/Users/me"), "~");
        assert_eq!(abbreviate("/Users/meow", "/Users/me"), "/Users/meow");
        assert_eq!(display_path("/p/x", "/p/x", "/h"), "x");
        assert_eq!(display_path("/p/x/y", "/p/x", "/h"), "./y");
        assert_eq!(display_path("/h/q", "/p/x", "/h"), "~/q");
    }

    #[test]
    fn duplicate_names() {
        assert_eq!(duplicate_name("a.txt", 1), "a copy.txt");
        assert_eq!(duplicate_name("a.txt", 3), "a copy 3.txt");
        assert_eq!(duplicate_name("Makefile", 2), "Makefile copy 2");
        assert_eq!(duplicate_name(".env", 1), ".env copy");
    }

    #[test]
    fn typed_names() {
        assert_eq!(name_target("  a.txt ", false), Some(NameTarget { path: "a.txt".into(), forces_directory: false }));
        assert_eq!(name_target("a/b", false), None);
        assert_eq!(name_target("a//b/", true), Some(NameTarget { path: "a/b".into(), forces_directory: true }));
        assert_eq!(name_target("a/../b", true), None);
        assert_eq!(name_target(".", false), None);
        assert_eq!(name_target("   ", true), None);
    }

    #[test]
    fn browse_history() {
        let mut s = BrowseState::default();
        assert_eq!(s.root("/cwd"), "/cwd");
        s.browse("/a", "/cwd");
        s.browse("/b", "/cwd");
        assert_eq!(s.root("/cwd"), "/b");
        s.go_back("/cwd");
        assert_eq!(s.root("/cwd"), "/a");
        assert!(s.can_go_forward());
        s.go_forward("/cwd");
        assert_eq!(s.root("/cwd"), "/b");
        s.attach("/cwd");
        assert!(!s.is_detached());
        assert_eq!(s.root("/cwd"), "/cwd");
        s.go_back("/cwd");
        assert_eq!(s.root("/cwd"), "/b");
    }

    #[test]
    fn reconcile_follows_the_shell_and_drops_gone_folders() {
        let mut s = BrowseState::default();
        s.reconcile("/cwd", true, |_| true);
        s.browse("/a", "/cwd");
        assert!(!s.reconcile("/cwd", true, |_| true), "shell did not move");
        assert!(s.reconcile("/next", true, |_| true));
        assert_eq!(s.root("/next"), "/next");

        let mut s = BrowseState::default();
        s.reconcile("/cwd", false, |_| true);
        s.browse("/a", "/cwd");
        assert!(!s.reconcile("/next", false, |_| true), "no follow");
        assert!(s.reconcile("/next", false, |_| false), "browsed folder gone");
        assert_eq!(s.root("/next"), "/next");
    }

    #[test]
    fn history_is_bounded() {
        let mut s = BrowseState::default();
        for i in 0..80 {
            s.browse(&format!("/{i}"), "/cwd");
        }
        assert_eq!(s.back.len(), BrowseState::HISTORY_LIMIT);
    }
}
