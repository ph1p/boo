//! What an agent folder changed (Swift `AgentReview`): `git diff` against the
//! point a linked worktree's branch left the main checkout's branch (or
//! against HEAD), untracked files included, parsed into files and hunks for
//! the review window.

use std::path::Path;

use crate::worktree::{self, abbreviate, git, GitError};

/// Untracked files larger than this are listed without content.
pub const MAX_UNTRACKED_BYTES: u64 = 512 * 1024;
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub header: String,
    pub lines: Vec<(LineKind, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
}

impl FileStatus {
    pub fn name(self) -> &'static str {
        match self {
            FileStatus::Modified => "modified",
            FileStatus::Added => "added",
            FileStatus::Deleted => "deleted",
            FileStatus::Renamed => "renamed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub is_binary: bool,
    pub hunks: Vec<Hunk>,
}

impl FileDiff {
    fn new(path: String) -> Self {
        FileDiff { path, old_path: None, status: FileStatus::Modified, is_binary: false, hunks: Vec::new() }
    }

    fn count(&self, kind: LineKind) -> usize {
        self.hunks.iter().map(|hunk| hunk.lines.iter().filter(|(line, _)| *line == kind).count()).sum()
    }

    pub fn additions(&self) -> usize {
        self.count(LineKind::Added)
    }

    pub fn deletions(&self) -> usize {
        self.count(LineKind::Removed)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changes {
    pub files: Vec<FileDiff>,
    /// What the diff compares against: the target branch, or "HEAD".
    pub base: String,
    pub branch: Option<String>,
}

/// Everything since the branch left its target (or since HEAD), committed or
/// not, untracked files included. Blocks.
pub fn changes(folder: &str, home: Option<&str>) -> Result<Changes, GitError> {
    let Some(root) = worktree::repo_root(folder) else {
        return Err(GitError(format!("{} is not a git repository.", abbreviate(folder, home))));
    };
    let info = worktree::info(&root);
    let mut base = "HEAD".to_string();
    let mut label = "HEAD".to_string();
    if let Some(target) = info.as_ref().and_then(worktree::target) {
        if let Ok(merge_base) = git(&root, &["merge-base", &target, "HEAD"]) {
            if !merge_base.is_empty() {
                base = merge_base;
                label = target;
            }
        }
    }
    if base == "HEAD" && git(&root, &["rev-parse", "--verify", "-q", "HEAD"]).is_err() {
        base = EMPTY_TREE.to_string();
    }
    let diff = git(&root, &["-c", "core.quotePath=false", "diff", "--no-color", "--no-ext-diff", "-M", "-U3", &base])?;
    let mut files = parse(&diff);
    let untracked = git(&root, &["ls-files", "--others", "--exclude-standard", "-z"]).unwrap_or_default();
    let mut paths: Vec<&str> = untracked.split('\0').filter(|path| !path.is_empty()).collect();
    paths.sort();
    for path in paths {
        files.push(untracked_file(path, &root));
    }
    Ok(Changes { files, base: label, branch: info.and_then(|info| info.branch) })
}

fn untracked_file(path: &str, root: &str) -> FileDiff {
    let mut file = FileDiff::new(path.to_string());
    file.status = FileStatus::Added;
    let full = Path::new(root).join(path);
    let size = std::fs::metadata(&full).map(|meta| meta.len()).unwrap_or(0);
    let text = (size <= MAX_UNTRACKED_BYTES)
        .then(|| std::fs::read(&full).ok())
        .flatten()
        .filter(|data| !data.contains(&0))
        .and_then(|data| String::from_utf8(data).ok());
    let Some(text) = text else {
        file.is_binary = true;
        return file;
    };
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    if lines.is_empty() {
        return file;
    }
    file.hunks = vec![Hunk {
        header: format!("@@ -0,0 +1,{} @@", lines.len()),
        lines: lines.into_iter().map(|line| (LineKind::Added, line.to_string())).collect(),
    }];
    file
}

/// Parses `git diff` output (unified, with `diff --git` headers).
pub fn parse(diff: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut file: Option<FileDiff> = None;
    let mut hunk: Option<Hunk> = None;

    fn flush_hunk(file: &mut Option<FileDiff>, hunk: &mut Option<Hunk>) {
        if let (Some(file), Some(done)) = (file.as_mut(), hunk.take()) {
            file.hunks.push(done);
        }
        *hunk = None;
    }
    fn flush_file(files: &mut Vec<FileDiff>, file: &mut Option<FileDiff>, hunk: &mut Option<Hunk>) {
        flush_hunk(file, hunk);
        let Some(done) = file.take() else { return };
        // A type change is a deletion then an addition of one path: list it once.
        if let Some(last) = files.last_mut() {
            if last.path == done.path && last.status == FileStatus::Deleted && done.status == FileStatus::Added {
                last.status = FileStatus::Modified;
                last.is_binary = last.is_binary || done.is_binary;
                last.hunks.extend(done.hunks);
                return;
            }
        }
        files.push(done);
    }

    for line in diff.split('\n') {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            flush_file(&mut files, &mut file, &mut hunk);
            let path = rest.rfind(" b/").map(|index| &rest[index + 3..]).unwrap_or(rest);
            file = Some(FileDiff::new(path.to_string()));
            continue;
        }
        let Some(current) = file.as_mut() else { continue };
        if let Some(open) = hunk.as_mut() {
            let kind = match line.chars().next() {
                Some(' ') => Some(LineKind::Context),
                Some('+') => Some(LineKind::Added),
                Some('-') => Some(LineKind::Removed),
                _ => None,
            };
            if let Some(kind) = kind {
                open.lines.push((kind, line[1..].to_string()));
                continue;
            }
        }
        if line.starts_with("@@") {
            flush_hunk(&mut file, &mut hunk);
            hunk = Some(Hunk { header: line.to_string(), lines: Vec::new() });
        } else if line.starts_with("new file mode") {
            current.status = FileStatus::Added;
        } else if line.starts_with("deleted file mode") {
            current.status = FileStatus::Deleted;
        } else if let Some(old) = line.strip_prefix("rename from ") {
            current.status = FileStatus::Renamed;
            current.old_path = Some(old.to_string());
        } else if let Some(new) = line.strip_prefix("rename to ") {
            current.path = new.to_string();
        } else if line.starts_with("Binary files ") {
            current.is_binary = true;
        } else if let Some(path) = line.strip_prefix("+++ b/") {
            current.path = path.to_string();
        } else if let Some(path) = line.strip_prefix("--- a/") {
            if current.status == FileStatus::Deleted {
                current.path = path.to_string();
            }
        }
    }
    flush_file(&mut files, &mut file, &mut hunk);
    files
}

/// The parsed diff back as text: one `--- path` block per file.
pub fn unified_text(files: &[FileDiff]) -> String {
    let mut out = String::new();
    for file in files {
        let old = file.old_path.as_ref().map(|old| format!("{old} \u{2192} ")).unwrap_or_default();
        out += &format!("--- {old}{} ({})\n", file.path, file.status.name());
        if file.is_binary {
            out += "Binary file\n";
        }
        for hunk in &file.hunks {
            out += &hunk.header;
            out.push('\n');
            for (kind, text) in &hunk.lines {
                out.push(match kind {
                    LineKind::Context => ' ',
                    LineKind::Added => '+',
                    LineKind::Removed => '-',
                });
                out += text;
                out.push('\n');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::join;
    use crate::worktree::tests::TempRepo;

    const SAMPLE: &str = "diff --git a/a.txt b/a.txt
index 1..2 100644
--- a/a.txt
+++ b/a.txt
@@ -1,2 +1,2 @@
 keep
-old
+new
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-bye
diff --git a/x.txt b/y.txt
similarity index 100%
rename from x.txt
rename to y.txt
diff --git a/img.png b/img.png
new file mode 100644
Binary files /dev/null and b/img.png differ";

    #[test]
    fn parses_files_and_hunks() {
        let files = parse(SAMPLE);
        assert_eq!(files.len(), 4);
        assert_eq!(
            (files[0].path.as_str(), files[0].status, files[0].additions(), files[0].deletions()),
            ("a.txt", FileStatus::Modified, 1, 1)
        );
        assert_eq!(
            (files[1].path.as_str(), files[1].status, files[1].deletions()),
            ("gone.txt", FileStatus::Deleted, 1)
        );
        assert_eq!(
            (files[2].path.as_str(), files[2].old_path.as_deref(), files[2].status),
            ("y.txt", Some("x.txt"), FileStatus::Renamed)
        );
        assert!(files[3].is_binary);
        assert_eq!(files[3].status, FileStatus::Added);
        let text = unified_text(&files);
        assert!(text.starts_with("--- a.txt (modified)\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\n"));
        assert!(text.contains("--- x.txt \u{2192} y.txt (renamed)\n"));
        assert!(text.ends_with("--- img.png (added)\nBinary file\n"));
    }

    #[test]
    fn type_change_merges_into_one_entry() {
        let diff = "diff --git a/l b/l\ndeleted file mode 100644\n--- a/l\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n\
                    diff --git a/l b/l\nnew file mode 120000\n--- /dev/null\n+++ b/l\n@@ -0,0 +1 @@\n+y";
        let files = parse(diff);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].status, FileStatus::Modified);
        assert_eq!((files[0].additions(), files[0].deletions()), (1, 1));
    }

    #[test]
    fn task_changes_include_commits_and_untracked() {
        let temp = TempRepo::new("review");
        let path = join(&temp.worktrees(), "review-me");
        git(&temp.repo, &["worktree", "add", "-q", "-b", "boo/review-me", &path]).unwrap();
        let info = worktree::info(&path).unwrap();
        std::fs::write(Path::new(&info.path).join("a.txt"), "one\ntwo\n").unwrap();
        git(&info.path, &["commit", "-qam", "edit"]).unwrap();
        std::fs::write(Path::new(&info.path).join("new.txt"), "fresh\n").unwrap();
        std::fs::write(Path::new(&info.path).join("empty.txt"), "").unwrap();
        let changes = changes(&info.path, None).unwrap();
        assert_eq!(changes.base, "main");
        assert_eq!(changes.branch.as_deref(), Some("boo/review-me"));
        let names: Vec<&str> = changes.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(names, ["a.txt", "empty.txt", "new.txt"]);
        assert_eq!(changes.files[0].additions(), 1);
        assert!(changes.files[1].hunks.is_empty());
        assert_eq!(changes.files[2].hunks[0].header, "@@ -0,0 +1,1 @@");
    }
}
