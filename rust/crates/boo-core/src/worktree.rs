//! Git helpers for agent folders: which repository and linked worktree a
//! folder sits in, and its branch, through the `git` on PATH. Boo does not
//! create, merge or delete worktrees; the user runs git for that.
//!
//! Paths are kept as strings (the socket speaks strings) but joined with
//! `std::path`, so they work on Windows too.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Each git call gets this long.
pub const GIT_TIMEOUT: Duration = Duration::from_secs(30);

/// A git failure, with git's own message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitError(pub String);

impl std::fmt::Display for GitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GitError {}

/// What a git run printed and how it exited.
#[derive(Clone, Debug)]
pub struct GitOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `git -C dir args`, any exit status; nil when it timed out or could
/// not start. No prompts, no editor.
pub fn run_git(dir: &str, args: &[&str], env: &[(&str, &str)]) -> Option<GitOutput> {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(args);
    command.env("GIT_TERMINAL_PROMPT", "0").env("GIT_EDITOR", "true");
    for (key, value) in env {
        command.env(key, value);
    }
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().ok()?;
    let stdout = child.stdout.take().map(spawn_reader);
    let stderr = child.stderr.take().map(spawn_reader);
    let deadline = Instant::now() + GIT_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(2)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let collect = |reader: Option<std::thread::JoinHandle<Vec<u8>>>| {
        reader.and_then(|handle| handle.join().ok()).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    };
    Some(GitOutput {
        status: status.code().unwrap_or(-1),
        stdout: collect(stdout).unwrap_or_default(),
        stderr: collect(stderr).unwrap_or_default(),
    })
}

fn spawn_reader<R: Read + Send + 'static>(mut source: R) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = source.read_to_end(&mut bytes);
        bytes
    })
}

/// Runs git and returns trimmed stdout; fails with git's message.
pub fn git(dir: &str, args: &[&str]) -> Result<String, GitError> {
    git_with_env(dir, args, &[])
}

pub fn git_with_env(dir: &str, args: &[&str], env: &[(&str, &str)]) -> Result<String, GitError> {
    let first = args.first().copied().unwrap_or("");
    let Some(output) = run_git(dir, args, env) else {
        return Err(GitError(format!("git {first} timed out.")));
    };
    if output.status != 0 {
        let message = [output.stderr.trim(), output.stdout.trim()].into_iter().find(|text| !text.is_empty());
        return Err(GitError(message.map(str::to_string).unwrap_or_else(|| format!("git {first} failed."))));
    }
    Ok(output.stdout.trim().to_string())
}

/// realpath(3): symlinks resolved (keeps `/private` on macOS, like git), the
/// path unchanged when it does not exist. No `\\?\` prefix on Windows.
pub fn standardized(path: &str) -> String {
    match std::fs::canonicalize(path) {
        Ok(resolved) => display(&resolved),
        Err(_) => path.to_string(),
    }
}

fn display(path: &Path) -> String {
    let text = path.to_string_lossy().into_owned();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => rest.to_string(),
        _ => text,
    }
}

#[cfg(test)]
pub(crate) fn join(base: &str, component: &str) -> String {
    display(&Path::new(base).join(component))
}

fn parent_of(path: &str) -> String {
    Path::new(path).parent().map(display).unwrap_or_default()
}

/// `path` with the home folder written as `~` (either separator).
pub fn abbreviate(path: &str, home: Option<&str>) -> String {
    let Some(home) = home.map(|home| home.trim_end_matches(['/', '\\'])).filter(|home| !home.is_empty()) else {
        return path.to_string();
    };
    if path == home {
        return "~".to_string();
    }
    match path.strip_prefix(home) {
        Some(rest) if rest.starts_with('/') || rest.starts_with('\\') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

// MARK: - Model

/// A linked worktree: where it is, the main checkout it hangs off, and its branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub path: String,
    pub main_root: String,
    pub branch: Option<String>,
}

fn non_empty(result: Result<String, GitError>) -> Option<String> {
    result.ok().filter(|text| !text.is_empty())
}

// MARK: - Queries

/// Top-level directory of the repository containing `path`.
pub fn repo_root(path: &str) -> Option<String> {
    non_empty(git(path, &["rev-parse", "--show-toplevel"]))
}

/// The branch checked out in `path`; nil when HEAD is detached or outside git.
pub fn branch(path: &str) -> Option<String> {
    non_empty(git(path, &["symbolic-ref", "--short", "-q", "HEAD"]))
}

/// Worktree details when `path` is inside a linked worktree; nil for a main
/// checkout or a folder outside git.
pub fn info(path: &str) -> Option<Info> {
    if !Path::new(path).is_dir() {
        return None;
    }
    let out =
        git(path, &["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-dir", "--git-common-dir"]).ok()?;
    let lines: Vec<&str> = out.split('\n').map(|line| line.trim_end_matches('\r')).collect();
    if lines.len() != 3 {
        return None;
    }
    let (top, git_dir, common_dir) = (standardized(lines[0]), standardized(lines[1]), standardized(lines[2]));
    if git_dir == common_dir {
        return None;
    }
    let branch = branch(&top);
    Some(Info { path: top, main_root: parent_of(&common_dir), branch })
}
/// The branch the main checkout has checked out: what a linked worktree's
/// branch would usually go back into.
pub fn target(info: &Info) -> Option<String> {
    branch(&info.main_root)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A throwaway repository with one commit, under the system temp folder.
    pub(crate) struct TempRepo {
        pub root: String,
        pub repo: String,
    }

    impl TempRepo {
        pub(crate) fn new(label: &str) -> Self {
            let root = std::env::temp_dir().join(format!("boo-core-{label}-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(root.join("repo")).unwrap();
            let root = standardized(&display(&root));
            let repo = join(&root, "repo");
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.name", "Test"],
                &["config", "user.email", "test@example.com"],
                &["config", "commit.gpgsign", "false"],
                &["config", "core.autocrlf", "false"],
            ] {
                git(&repo, args).unwrap();
            }
            std::fs::write(Path::new(&repo).join("a.txt"), "one\n").unwrap();
            git(&repo, &["add", "."]).unwrap();
            git(&repo, &["commit", "-q", "-m", "first"]).unwrap();
            TempRepo { root, repo }
        }

        pub(crate) fn worktrees(&self) -> String {
            join(&self.root, "worktrees")
        }
    }

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
    #[test]
    fn abbreviates_home() {
        assert_eq!(abbreviate("/Users/a/x", Some("/Users/a")), "~/x");
        assert_eq!(abbreviate("/Users/ab", Some("/Users/a")), "/Users/ab");
        assert_eq!(abbreviate("/Users/a", Some("/Users/a/")), "~");
    }

    #[test]
    fn reads_linked_worktree_and_branch() {
        let temp = TempRepo::new("info");
        assert!(info(&temp.repo).is_none());
        assert_eq!(branch(&temp.repo).as_deref(), Some("main"));
        let path = join(&temp.worktrees(), "side");
        git(&temp.repo, &["worktree", "add", "-q", "-b", "side", &path]).unwrap();
        let linked = info(&path).unwrap();
        assert_eq!(
            (linked.path.as_str(), linked.main_root.as_str()),
            (standardized(&path).as_str(), temp.repo.as_str())
        );
        assert_eq!(linked.branch.as_deref(), Some("side"));
        assert_eq!(target(&linked).as_deref(), Some("main"));
        assert!(repo_root("/").is_none());
    }
}
