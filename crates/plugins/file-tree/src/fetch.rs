//! File-system and git work. Listing, git and index calls run on a
//! background [`boo_plugin::Task`]; create, rename and duplicate are quick
//! enough for the UI thread.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use boo_plugin::process;

use crate::filter::{self, IndexEntry};
use crate::git::{self, GitStatusMap};
use crate::model::{self, Entry, NameTarget};

const GIT_TIMEOUT: Duration = Duration::from_secs(5);
const TRASH_TIMEOUT: Duration = Duration::from_secs(20);

/// The entries of `dir`, sorted; `None` when it cannot be read. Symlinks to
/// folders count as folders.
pub fn list_dir(dir: &str) -> Option<Vec<Entry>> {
    let mut entries: Vec<Entry> = fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|item| {
            let name = item.file_name().to_string_lossy().into_owned();
            let path = model::join(dir, &name);
            let is_dir = fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false);
            Entry { name, path, is_dir }
        })
        .collect();
    model::sort_entries(&mut entries);
    Some(entries)
}

/// What reading one folder found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fetched {
    /// Its modification time matches the one passed in: the listing held
    /// is still current, so the folder was not read.
    Unchanged,
    /// The entries (`None`: unreadable) and the modification time.
    Listed(Option<Vec<Entry>>, Option<SystemTime>),
}

/// A folder's modification time, which changes when an entry is added,
/// removed or renamed.
pub fn mtime(dir: &str) -> Option<SystemTime> {
    fs::metadata(dir).and_then(|m| m.modified()).ok()
}

/// [`list_dir`] for every folder in `dirs`, skipping those whose
/// modification time still equals the one given.
pub fn list_many(dirs: Vec<(String, Option<SystemTime>)>) -> Vec<(String, Fetched)> {
    dirs.into_iter()
        .map(|(dir, known)| {
            let now = mtime(&dir);
            if known.is_some() && now == known {
                return (dir, Fetched::Unchanged);
            }
            let listing = list_dir(&dir);
            (dir, Fetched::Listed(listing, now))
        })
        .collect()
}

/// Shows `path` in Quick Look (macOS); `false` where there is none.
pub fn quick_look(path: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::process::{Command, Stdio};
        let child = Command::new("qlmanage")
            .args(["-p", path])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match child {
            Ok(mut child) => {
                // Reap it when the preview closes.
                std::thread::spawn(move || child.wait());
                true
            }
            Err(_) => false,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        false
    }
}

/// The git status of the repository holding `root`; `None` outside one.
pub fn git_status(root: &str) -> Option<GitStatusMap> {
    let cwd = Path::new(root);
    let prefix = process::run("git", &["rev-parse", "--show-prefix"], Some(cwd), GIT_TIMEOUT).ok()?;
    if !prefix.success() {
        return None;
    }
    let repo = git::repo_root(root, &prefix.stdout);
    let status = process::run(
        "git",
        &["--no-optional-locks", "status", "--porcelain=v1", "-z", "--ignored=matching", "--", "."],
        Some(cwd),
        GIT_TIMEOUT,
    )
    .ok()?;
    status.success().then(|| GitStatusMap::parse(&repo, &status.stdout))
}

/// Every file and folder under `root` for the filter: from git when `root`
/// is in a repository (respecting `.gitignore`), else a bounded walk.
pub fn build_index(root: &str, show_hidden: bool) -> Vec<IndexEntry> {
    let git = process::run(
        "git",
        &["ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        Some(Path::new(root)),
        GIT_TIMEOUT,
    );
    if let Ok(out) = git {
        if out.success() {
            return filter::parse_ls_files(&out.stdout, show_hidden, filter::INDEX_LIMIT);
        }
    }
    walk(root, show_hidden, filter::INDEX_LIMIT)
}

/// A breadth-first walk of `root`, skipping build and dependency folders.
pub fn walk(root: &str, show_hidden: bool, limit: usize) -> Vec<IndexEntry> {
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::from([String::new()]);
    while let Some(rel) = queue.pop_front() {
        let dir = if rel.is_empty() { root.to_string() } else { model::join(root, &rel) };
        let Some(entries) = list_dir(&dir) else { continue };
        for entry in entries {
            if out.len() >= limit {
                return out;
            }
            if !show_hidden && model::is_hidden(&entry.name) {
                continue;
            }
            if entry.is_dir && filter::SKIPPED_DIRS.contains(&entry.name.as_str()) {
                continue;
            }
            let child = if rel.is_empty() { entry.name.clone() } else { format!("{rel}/{}", entry.name) };
            if entry.is_dir && !is_symlink(&entry.path) {
                queue.push_back(child.clone());
            }
            out.push(IndexEntry { rel: child, is_dir: entry.is_dir });
        }
    }
    out
}

fn is_symlink(path: &str) -> bool {
    fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(false)
}

/// Whether `path` is an existing folder.
pub fn is_dir(path: &str) -> bool {
    Path::new(path).is_dir()
}

/// The user's home folder, `""` when unknown.
pub fn home_dir() -> String {
    std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default()
}

/// Whether deleting goes to the trash on this system (else it is permanent).
pub fn has_trash() -> bool {
    cfg!(any(target_os = "macos", target_os = "linux"))
}

/// Moves `path` to the trash; on systems without one, deletes it.
pub fn trash(path: &str) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        if process::exists("trash") {
            if let Ok(out) = process::run("trash", &[path], None, TRASH_TIMEOUT) {
                if out.success() {
                    return Ok(());
                }
            }
        }
        // The path goes in as an argument, never into the script text.
        let script = "on run argv\ntell application \"Finder\" to delete (POSIX file (item 1 of argv))\nend run";
        let out = process::run("osascript", &["-e", script, path], None, TRASH_TIMEOUT)?;
        return if out.success() { Ok(()) } else { Err(out.stderr.trim().to_string()) };
    }
    if cfg!(target_os = "linux") {
        let mut last = String::from("no trash tool found (gio or trash-put)");
        for (program, args) in [("gio", vec!["trash", path]), ("trash-put", vec![path])] {
            if !process::exists(program) {
                continue;
            }
            match process::run(program, &args, None, TRASH_TIMEOUT) {
                Ok(out) if out.success() => return Ok(()),
                Ok(out) => last = out.stderr.trim().to_string(),
                Err(e) => last = e,
            }
        }
        return Err(last);
    }
    let p = Path::new(path);
    let result = if p.is_dir() && !is_symlink(path) { fs::remove_dir_all(p) } else { fs::remove_file(p) };
    result.map_err(|e| e.to_string())
}

/// Creates a file or folder named by `target` inside `dir`, with any
/// missing folders on the way. Never overwrites. Returns the new path.
pub fn create_item(dir: &str, target: &NameTarget, folder: bool) -> Result<String, String> {
    let path = model::join(dir, &target.path);
    if fs::symlink_metadata(&path).is_ok() {
        return Err(format!("\u{201C}{}\u{201D} already exists", model::file_name(&path)));
    }
    if folder || target.forces_directory {
        fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    } else {
        fs::create_dir_all(model::parent(&path)).map_err(|e| e.to_string())?;
        fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| e.to_string())?;
    }
    Ok(path)
}

/// Renames `path` to `new_name` inside the same folder. Returns the new path.
pub fn rename(path: &str, new_name: &str) -> Result<String, String> {
    let target = model::name_target(new_name, false).ok_or("Invalid name")?;
    let dest = model::join(&model::parent(path), &target.path);
    if dest == path {
        return Ok(dest);
    }
    // A case-only rename on a case-insensitive disk finds itself: allow it.
    let case_only = dest.to_lowercase() == path.to_lowercase();
    if !case_only && fs::symlink_metadata(&dest).is_ok() {
        return Err(format!("\u{201C}{}\u{201D} already exists", target.path));
    }
    fs::rename(path, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

/// Copies `path` next to itself as `name copy`, `name copy 2`, ... Returns
/// the new path.
pub fn duplicate(path: &str) -> Result<String, String> {
    let dir = model::parent(path);
    let name = model::file_name(path);
    let dest = (1..1000)
        .map(|n| model::join(&dir, &model::duplicate_name(name, n)))
        .find(|p| fs::symlink_metadata(p).is_err())
        .ok_or("No free name for the copy")?;
    copy_recursive(Path::new(path), Path::new(&dest)).map_err(|e| e.to_string())?;
    Ok(dest)
}

fn copy_recursive(from: &Path, to: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(from)?;
    if meta.is_dir() {
        fs::create_dir(to)?;
        for item in fs::read_dir(from)? {
            let item = item?;
            copy_recursive(&item.path(), &to.join(item.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(from, to).map(|_| ())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A fresh empty folder under the system temp dir.
    pub(crate) fn temp_dir(tag: &str) -> String {
        let dir = std::env::temp_dir().join(format!("boo-file-tree-{tag}-{}", boo_plugin::Id::new()));
        fs::create_dir_all(&dir).unwrap();
        dir.to_string_lossy().trim_end_matches('/').to_string()
    }

    #[test]
    fn lists_folders_first() {
        let dir = temp_dir("list");
        fs::write(format!("{dir}/b.txt"), "b").unwrap();
        fs::create_dir(format!("{dir}/zz")).unwrap();
        let got = list_dir(&dir).unwrap();
        assert_eq!(got[0], Entry::new("zz", format!("{dir}/zz"), true));
        assert_eq!(got[1].name, "b.txt");
        assert!(list_dir(&format!("{dir}/missing")).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn creates_renames_and_duplicates() {
        let dir = temp_dir("edit");
        let target = model::name_target("a/b/c.txt", true).unwrap();
        let file = create_item(&dir, &target, false).unwrap();
        assert!(Path::new(&file).is_file());
        assert!(create_item(&dir, &target, false).is_err(), "never overwrites");
        let folder = create_item(&dir, &model::name_target("new/", true).unwrap(), false).unwrap();
        assert!(Path::new(&folder).is_dir());
        let renamed = rename(&file, "d.txt").unwrap();
        assert_eq!(renamed, format!("{dir}/a/b/d.txt"));
        assert!(rename(&renamed, "x/y").is_err());
        assert_eq!(duplicate(&renamed).unwrap(), format!("{dir}/a/b/d copy.txt"));
        assert_eq!(duplicate(&renamed).unwrap(), format!("{dir}/a/b/d copy 2.txt"));
        let copy = duplicate(&format!("{dir}/a")).unwrap();
        assert!(Path::new(&format!("{copy}/b/d.txt")).is_file());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn walk_skips_dependency_folders_and_hidden_files() {
        let dir = temp_dir("walk");
        fs::create_dir_all(format!("{dir}/node_modules/x")).unwrap();
        fs::create_dir_all(format!("{dir}/src")).unwrap();
        fs::write(format!("{dir}/src/main.rs"), "").unwrap();
        fs::write(format!("{dir}/.env"), "").unwrap();
        let rels: Vec<String> = walk(&dir, false, 100).into_iter().map(|e| e.rel).collect();
        assert_eq!(rels, ["src", "src/main.rs"]);
        assert_eq!(walk(&dir, true, 100).len(), 3);
        fs::remove_dir_all(&dir).unwrap();
    }
}
