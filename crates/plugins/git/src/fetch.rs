//! Runs git. Every function here blocks: call it from a `Poller` or `Task`
//! thread, never the UI thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use boo_plugin::process;

use crate::model::{self, Branch, Commit, Remote, Stash, Status};

const READ_TIMEOUT: Duration = Duration::from_secs(15);
const LOG_LIMIT: &str = "-n30";
/// Recent branches the branch picker lists.
const RECENT_LIMIT: usize = 8;

/// Counts fetches, so the plugin can tell a fetch that started after an
/// action from one that started before it.
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn current_generation() -> u64 {
    GENERATION.load(Ordering::SeqCst)
}

/// Everything the panel shows for one repository.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// From [`current_generation`] when the fetch started.
    pub generation: u64,
    pub root: String,
    pub status: Status,
    pub remotes: Vec<Remote>,
    pub branches: Vec<Branch>,
    pub stashes: Vec<Stash>,
    pub log: Vec<Commit>,
    /// Remote-tracking branches, `origin/main`.
    pub remote_branches: Vec<String>,
    /// Branches recently switched away from, newest first.
    pub recent: Vec<String>,
}

impl Snapshot {
    /// `abc1234 subject`, as Swift's last-commit line.
    pub fn last_commit(&self) -> Option<String> {
        self.log.first().map(|c| format!("{} {}", c.short, c.subject))
    }
}

/// The repository root above `cwd`: the nearest folder that holds `.git`
/// (a folder, or a file in worktrees and submodules).
pub fn find_repo_root(cwd: &str) -> Option<String> {
    if cwd.is_empty() {
        return None;
    }
    let mut dir: Option<&Path> = Some(Path::new(cwd));
    while let Some(d) = dir {
        if d.join(".git").exists() {
            return Some(d.to_string_lossy().into_owned());
        }
        dir = d.parent();
    }
    None
}

/// `git -C root args`: stdout on exit 0, else the last stderr line.
pub fn git(root: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut all = vec!["--no-optional-locks", "-C", root];
    all.extend_from_slice(args);
    let out = process::run("git", &all, None, timeout)?;
    if out.success() {
        Ok(out.stdout)
    } else {
        let err = out.stderr.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        Err(if err.is_empty() { format!("git {} failed ({:?})", args.join(" "), out.status) } else { err })
    }
}

/// Loads a [`Snapshot`], running the git reads side by side. Fails only when
/// `git status` does; the other parts are empty on error.
pub fn snapshot(root: &str) -> Result<Snapshot, String> {
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let read = |args: &[&str]| git(root, args, READ_TIMEOUT);
    let (status, remotes, branches, stashes, log, remote_branches, recent) = std::thread::scope(|s| {
        let status = s.spawn(|| read(&["status", "--porcelain=v2", "--branch", "--show-stash", "-z"]));
        let remotes = s.spawn(|| read(&["remote", "-v"]));
        let branches = s.spawn(|| read(&["for-each-ref", model::BRANCH_FORMAT, "refs/heads"]));
        let stashes = s.spawn(|| read(&["stash", "list", model::STASH_FORMAT]));
        let log = s.spawn(|| read(&["log", LOG_LIMIT, model::LOG_FORMAT]));
        let remote_branches = s.spawn(|| read(&["for-each-ref", model::REMOTE_BRANCH_FORMAT, "refs/remotes"]));
        let recent = s.spawn(|| read(&["reflog", "-n", "300", model::REFLOG_FORMAT]));
        let join = |h: std::thread::ScopedJoinHandle<'_, Result<String, String>>| {
            h.join().unwrap_or_else(|_| Err("git thread panicked".into()))
        };
        (join(status), join(remotes), join(branches), join(stashes), join(log), join(remote_branches), join(recent))
    });
    let status = model::parse_status(&status?);
    Ok(Snapshot {
        generation,
        root: root.to_string(),
        status,
        remotes: remotes.map(|o| model::parse_remotes(&o)).unwrap_or_default(),
        branches: branches.map(|o| model::parse_branches(&o)).unwrap_or_default(),
        stashes: stashes.map(|o| model::parse_stashes(&o)).unwrap_or_default(),
        log: log.map(|o| model::parse_log(&o)).unwrap_or_default(),
        remote_branches: remote_branches.map(|o| model::parse_remote_branches(&o)).unwrap_or_default(),
        recent: recent.map(|o| model::parse_recent_branches(&o, RECENT_LIMIT)).unwrap_or_default(),
    })
}

/// A change the panel makes, run in the background.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// `git <args>`.
    Git { args: Vec<String>, label: String },
    /// Appends `entry` to the repository's `.gitignore`.
    Ignore { entry: String },
}

impl Action {
    pub fn git(label: &str, args: &[&str]) -> Self {
        Action::Git { args: args.iter().map(|a| a.to_string()).collect(), label: label.to_string() }
    }

    /// `git switch …`: checks out or creates a branch.
    pub fn switches_branch(&self) -> bool {
        matches!(self, Action::Git { args, .. } if args.first().is_some_and(|a| a == "switch"))
    }

    pub fn label(&self) -> &str {
        match self {
            Action::Git { label, .. } => label,
            Action::Ignore { .. } => "Add to .gitignore",
        }
    }

    pub fn is_commit(&self) -> bool {
        matches!(self, Action::Git { args, .. } if args.first().map(String::as_str) == Some("commit"))
    }
}

/// Runs `action` in `root`. Commits may run hooks, so they get longer.
pub fn run_action(root: &str, action: &Action) -> Result<(), String> {
    match action {
        Action::Git { args, .. } => {
            let timeout = if action.is_commit() { Duration::from_secs(120) } else { Duration::from_secs(30) };
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            git(root, &args, timeout).map(|_| ())
        }
        Action::Ignore { entry } => append_gitignore(Path::new(root), entry),
    }
}

fn append_gitignore(root: &Path, entry: &str) -> Result<(), String> {
    use std::io::Write;
    let path: PathBuf = root.join(".gitignore");
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let mut file =
        std::fs::OpenOptions::new().create(true).append(true).open(&path).map_err(|e| format!(".gitignore: {e}"))?;
    let sep = if existing.is_empty() || existing.ends_with('\n') { "" } else { "\n" };
    writeln!(file, "{sep}{entry}").map_err(|e| format!(".gitignore: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.to_str().unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "T"],
            &["config", "commit.gpgsign", "false"],
        ] {
            git(root, args, READ_TIMEOUT).unwrap();
        }
        dir
    }

    #[test]
    fn finds_root_from_a_subfolder() {
        let dir = temp_repo("root");
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        let root = find_repo_root(dir.join("a/b").to_str().unwrap());
        assert_eq!(root.as_deref(), dir.to_str());
        assert_eq!(find_repo_root(""), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn snapshot_and_actions_round_trip() {
        if !process::exists("git") {
            return;
        }
        let dir = temp_repo("snap");
        let root = dir.to_str().unwrap();
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        let snap = snapshot(root).unwrap();
        assert_eq!(snap.status.branch, "main");
        assert_eq!(snap.status.files, vec![model::FileChange::new("a.txt", '?', '?')]);
        assert!(snap.log.is_empty());

        run_action(root, &Action::git("Stage", &["add", "--", "a.txt"])).unwrap();
        run_action(root, &Action::git("Commit", &["commit", "-q", "-m", "first"])).unwrap();
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        run_action(root, &Action::Ignore { entry: "build/".into() }).unwrap();
        let snap = snapshot(root).unwrap();
        assert_eq!(snap.last_commit().map(|c| c.ends_with(" first")), Some(true));
        assert_eq!(snap.branches.len(), 1);
        assert!(snap.branches[0].current);
        let paths: Vec<_> = snap.status.files.iter().map(|f| (f.path.as_str(), f.x, f.y)).collect();
        assert_eq!(paths, vec![("a.txt", ' ', 'M'), (".gitignore", '?', '?')]);

        run_action(root, &Action::git("Stash", &["stash", "push"])).unwrap();
        let snap = snapshot(root).unwrap();
        assert_eq!(snap.stashes.len(), 1);
        assert_eq!(snap.status.stash_count, 1);

        run_action(root, &Action::git("Branch", &["switch", "-c", "feature"])).unwrap();
        let snap = snapshot(root).unwrap();
        assert_eq!(snap.status.branch, "feature");
        assert!(snap.generation > 0);

        let err = run_action(root, &Action::git("Switch", &["switch", "nope"])).unwrap_err();
        assert!(!err.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
