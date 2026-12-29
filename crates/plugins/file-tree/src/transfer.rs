//! Copying and moving files into a folder of the tree: dropped from another
//! app, pasted, or dragged from one folder to another.

use std::fs;
use std::path::{Path, PathBuf};

use crate::{fetch, model};

/// Files to put into a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    pub sources: Vec<String>,
    /// The folder they go in.
    pub dest: String,
    /// Moves the files instead of copying them.
    pub moves: bool,
}

/// What a finished [`Transfer`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Each item's old and new path.
    pub done: Vec<(String, String)>,
    /// Why it stopped early.
    pub error: Option<String>,
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn quoted(name: &str) -> String {
    format!("\u{201C}{name}\u{201D}")
}

/// `path` with its folder resolved but not itself, so a symlink stays one.
fn resolved(path: &Path) -> PathBuf {
    match (path.parent().and_then(|p| fs::canonicalize(p).ok()), path.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => path.to_path_buf(),
    }
}

/// Whether `source` already lies in the canonical folder `dest`.
fn in_place(source: &Path, dest: &Path) -> bool {
    resolved(source).parent() == Some(dest)
}

impl Transfer {
    /// Drops the sources that need no work, and returns the names already
    /// taken in the folder. Fails when the transfer makes no sense, like a
    /// folder into itself.
    pub fn check(&mut self) -> Result<Vec<String>, String> {
        let dest = fs::canonicalize(&self.dest).map_err(|e| e.to_string())?;
        if self.moves {
            self.sources.retain(|s| !in_place(Path::new(s), &dest));
        }
        let mut names: Vec<String> = Vec::new();
        let mut taken = Vec::new();
        for source in self.sources.iter().map(Path::new) {
            let name = name(source);
            if name.is_empty() || !exists(source) {
                return Err(format!("{} does not exist", source.display()));
            }
            let from = resolved(source);
            if dest.starts_with(&from) {
                return Err(format!("{} cannot go into itself", quoted(&name)));
            }
            if names.contains(&name) {
                return Err(format!("Two of the items are named {}", quoted(&name)));
            }
            let target = dest.join(&name);
            if from.parent() != Some(&*dest) && exists(&target) {
                if from.starts_with(&target) {
                    return Err(format!("{} is inside the folder it would replace", quoted(&name)));
                }
                taken.push(name.clone());
            }
            names.push(name);
        }
        Ok(taken)
    }

    /// Carries the transfer out, overwriting only the names in `replace`.
    /// Copying into the folder a file is in makes a "copy" beside it.
    pub fn run(&self, replace: &[String]) -> Outcome {
        let mut outcome = Outcome::default();
        let dest = fs::canonicalize(&self.dest).ok();
        for source in &self.sources {
            let result = if dest.as_deref().is_some_and(|dest| in_place(Path::new(source), dest)) {
                if self.moves {
                    continue;
                }
                fetch::duplicate(source)
            } else {
                let name = name(Path::new(source));
                let target = model::join(&self.dest, &name);
                put(Path::new(source), Path::new(&target), self.moves, replace.contains(&name)).map(|()| target)
            };
            match result {
                Ok(target) => outcome.done.push((source.clone(), target)),
                Err(e) => {
                    outcome.error = Some(e);
                    break;
                }
            }
        }
        outcome
    }
}

/// A free hidden name beside `target`, for work in progress.
fn beside(target: &Path) -> PathBuf {
    target.with_file_name(format!(".boo-{}", boo_plugin::Id::new()))
}

fn remove(path: &Path) -> std::io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Puts `source` at `target`. The new item is complete before it takes the
/// name, and what it replaces is only deleted after that, so a failure
/// leaves both as they were.
fn put(source: &Path, target: &Path, moves: bool, replace: bool) -> Result<(), String> {
    let label = quoted(&name(target));
    let failed = |e: std::io::Error| format!("{label}: {e}");
    let staged = beside(target);
    // Another disk cannot be renamed onto, only copied to.
    let renamed = moves && fs::rename(source, &staged).is_ok();
    if !renamed {
        if let Err(e) = fetch::copy_recursive(source, &staged) {
            let _ = remove(&staged);
            return Err(failed(e));
        }
    }
    let undo = || {
        if renamed {
            let _ = fs::rename(&staged, source);
        } else {
            let _ = remove(&staged);
        }
    };
    let mut old = None;
    if exists(target) {
        if !replace {
            undo();
            return Err(format!("{label} already exists"));
        }
        let aside = beside(target);
        if let Err(e) = fs::rename(target, &aside) {
            undo();
            return Err(failed(e));
        }
        old = Some(aside);
    }
    if let Err(e) = fs::rename(&staged, target) {
        if let Some(aside) = &old {
            let _ = fs::rename(aside, target);
        }
        undo();
        return Err(failed(e));
    }
    if let Some(aside) = &old {
        remove(aside).map_err(failed)?;
    }
    if moves && !renamed {
        remove(source).map_err(failed)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::tests::temp_dir;

    fn transfer(sources: &[String], dest: &str, moves: bool) -> Transfer {
        Transfer { sources: sources.to_vec(), dest: dest.to_string(), moves }
    }

    fn entries(dir: &str) -> Vec<String> {
        let mut names: Vec<String> =
            fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn copies_and_moves_into_a_folder() {
        let dir = temp_dir("transfer");
        fs::create_dir_all(format!("{dir}/a/sub")).unwrap();
        fs::create_dir(format!("{dir}/b")).unwrap();
        fs::write(format!("{dir}/a/sub/x.txt"), "x").unwrap();

        let mut copy = transfer(&[format!("{dir}/a")], &format!("{dir}/b"), false);
        assert_eq!(copy.check(), Ok(vec![]));
        let outcome = copy.run(&[]);
        assert_eq!(outcome.done, [(format!("{dir}/a"), format!("{dir}/b/a"))]);
        assert_eq!(fs::read_to_string(format!("{dir}/b/a/sub/x.txt")).unwrap(), "x");
        assert!(Path::new(&format!("{dir}/a/sub/x.txt")).exists());

        let mut moved = transfer(&[format!("{dir}/a/sub")], &dir, true);
        assert_eq!(moved.check(), Ok(vec![]));
        assert_eq!(moved.run(&[]).error, None);
        assert_eq!(entries(&dir), ["a", "b", "sub"]);
        assert!(entries(&format!("{dir}/a")).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn replaces_only_when_told_to() {
        let dir = temp_dir("replace");
        fs::create_dir(format!("{dir}/to")).unwrap();
        fs::write(format!("{dir}/f"), "new").unwrap();
        fs::write(format!("{dir}/to/f"), "old").unwrap();
        for moves in [false, true] {
            fs::write(format!("{dir}/to/f"), "old").unwrap();
            let mut t = transfer(&[format!("{dir}/f")], &format!("{dir}/to"), moves);
            assert_eq!(t.check(), Ok(vec!["f".to_string()]));
            assert!(t.run(&[]).error.is_some_and(|e| e.contains("already exists")));
            assert_eq!(fs::read_to_string(format!("{dir}/to/f")).unwrap(), "old");
            assert_eq!(fs::read_to_string(format!("{dir}/f")).unwrap(), "new", "the source is put back");
            assert_eq!(t.run(&["f".to_string()]).error, None);
            assert_eq!(fs::read_to_string(format!("{dir}/to/f")).unwrap(), "new");
            assert_eq!(entries(&format!("{dir}/to")), ["f"], "nothing is left behind");
        }
        assert!(!Path::new(&format!("{dir}/f")).exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refuses_what_would_lose_files() {
        let dir = temp_dir("refuse");
        fs::create_dir_all(format!("{dir}/a/a")).unwrap();
        for moves in [false, true] {
            assert!(transfer(&[format!("{dir}/a")], &format!("{dir}/a/a"), moves).check().is_err());
            assert!(transfer(&[format!("{dir}/a")], &format!("{dir}/a"), moves).check().is_err());
            assert!(transfer(&[format!("{dir}/a/a")], &dir, moves).check().is_err());
        }
        assert!(transfer(&[format!("{dir}/gone")], &dir, false).check().is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn its_own_folder_is_a_no_op_or_a_copy() {
        let dir = temp_dir("own");
        fs::write(format!("{dir}/f.txt"), "f").unwrap();
        let mut moved = transfer(&[format!("{dir}/f.txt")], &dir, true);
        assert_eq!(moved.check(), Ok(vec![]));
        assert!(moved.sources.is_empty());
        let mut copied = transfer(&[format!("{dir}/f.txt")], &dir, false);
        assert_eq!(copied.check(), Ok(vec![]));
        assert_eq!(copied.run(&[]).error, None);
        assert_eq!(entries(&dir), ["f copy.txt", "f.txt"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn copies_keep_symlinks() {
        let dir = temp_dir("links");
        fs::create_dir_all(format!("{dir}/a")).unwrap();
        fs::create_dir(format!("{dir}/b")).unwrap();
        std::os::unix::fs::symlink("nowhere", format!("{dir}/a/link")).unwrap();
        let outcome = transfer(&[format!("{dir}/a")], &format!("{dir}/b"), false).run(&[]);
        assert_eq!(outcome.error, None);
        assert_eq!(fs::read_link(format!("{dir}/b/a/link")).unwrap(), Path::new("nowhere"));
        fs::remove_dir_all(&dir).unwrap();
    }
}
