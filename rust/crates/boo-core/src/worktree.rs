//! Agent task worktrees (Swift `AgentWorktree`): a task runs on branch
//! `boo/<slug>` checked out under `~/.boo/worktrees/<repo>/<slug>`. Creating,
//! checking, merging and deleting one, all through the `git` on PATH.
//!
//! Paths are kept as strings (the socket speaks strings) but joined with
//! `std::path`, so they work on Windows too.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::rules::hash;

/// Every task branch starts with this.
pub const BRANCH_PREFIX: &str = "boo/";
/// Ref namespace for discarded tasks; `git branch <name> <ref>` restores one.
pub const TRASH_PREFIX: &str = "refs/boo/trash/";
/// Discarded tasks older than this are dropped from the trash (seconds).
pub const TRASH_MAX_AGE: u64 = 14 * 24 * 3600;
/// File in a worktree's private git directory naming the agent it started with.
pub const AGENT_KIND_FILE: &str = "boo-agent";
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

fn join(base: &str, component: &str) -> String {
    display(&Path::new(base).join(component))
}

fn parent_of(path: &str) -> String {
    Path::new(path).parent().map(display).unwrap_or_default()
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub is_dirty: bool,
    /// Commits on the task branch that the target lacks.
    pub ahead: u64,
    /// The branch the main checkout has checked out.
    pub target: Option<String>,
}

/// Everything that decides whether a task can merge, for `task_status`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeCheck {
    pub status: Status,
    /// Commits on the target that the task branch lacks.
    pub behind: u64,
    /// Uncommitted changes to tracked files in the main checkout.
    pub target_dirty: bool,
    /// Files a merge would conflict on; nil when git could not tell.
    pub conflicts: Option<Vec<String>>,
}

impl MergeCheck {
    /// Why the task cannot merge now, nil when it can.
    pub fn blocker(&self) -> Option<&'static str> {
        if self.status.target.is_none() {
            return Some("no_target");
        }
        if self.status.is_dirty {
            return Some("dirty");
        }
        if self.target_dirty {
            return Some("target_dirty");
        }
        if self.conflicts.as_ref().is_some_and(|files| !files.is_empty()) {
            return Some("conflicts");
        }
        if self.status.ahead == 0 {
            return Some("nothing_to_merge");
        }
        None
    }

    /// What to do about a task that cannot merge, nil when it can.
    pub fn blocker_message(&self, info: &Info, home: Option<&str>) -> Option<String> {
        let branch = info.branch.as_deref().unwrap_or("The worktree");
        let target = self.status.target.as_deref().unwrap_or("the target");
        Some(match self.blocker()? {
            "no_target" => "The main checkout is not on a branch, so there is nothing to merge into.".to_string(),
            "dirty" => format!("{branch} has uncommitted changes. Ask its agent to commit them."),
            "target_dirty" => format!(
                "{} has uncommitted changes. Ask the user to commit or stash them; never stash for them.",
                abbreviate(&info.main_root, home)
            ),
            "conflicts" => {
                let files = self.conflicts.clone().unwrap_or_default().join(", ");
                format!("{branch} conflicts with {target} in {files}. Ask its agent to rebase onto {target}.")
            }
            _ => format!("{branch} has no commits that {target} lacks."),
        })
    }
}

/// The worktree state a merge or discard was approved for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Commit checked out in the worktree.
    pub head: Option<String>,
    /// Tree of the whole working directory (tracked and untracked, not ignored).
    pub tree: Option<String>,
    /// Fallback fingerprint when the tree could not be written.
    pub status_digest: Option<String>,
}

fn non_empty(text: Result<String, GitError>) -> Option<String> {
    text.ok().filter(|text| !text.is_empty())
}

// MARK: - Queries

/// Top-level directory of the repository containing `path`.
pub fn repo_root(path: &str) -> Option<String> {
    non_empty(git(path, &["rev-parse", "--show-toplevel"]))
}

/// Main checkout of the repository containing `path`, also from inside a linked worktree.
pub fn main_root(path: &str) -> Option<String> {
    info(path).map(|info| info.main_root).or_else(|| repo_root(path).map(|root| standardized(&root)))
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
    let branch = non_empty(git(&top, &["symbolic-ref", "--short", "-q", "HEAD"]));
    Some(Info { path: top, main_root: parent_of(&common_dir), branch })
}

/// The worktree's private git directory, read from its `.git` file.
pub fn private_git_dir(path: &str) -> Option<String> {
    let text = std::fs::read_to_string(Path::new(path).join(".git")).ok()?;
    let line = text.lines().next()?;
    let dir = line.strip_prefix("gitdir:")?.trim();
    if dir.is_empty() {
        return None;
    }
    if Path::new(dir).is_absolute() {
        Some(dir.to_string())
    } else {
        Some(standardized(&join(path, dir)))
    }
}

/// Remembers which agent a task started with, in the worktree's private git directory.
pub fn record_agent_kind(ipc_name: &str, path: &str) {
    if let Some(dir) = private_git_dir(path) {
        let _ = std::fs::write(Path::new(&dir).join(AGENT_KIND_FILE), ipc_name);
    }
}

/// The agent a task started with, by its socket name.
pub fn agent_kind(path: &str) -> Option<String> {
    let dir = private_git_dir(path)?;
    let raw = std::fs::read_to_string(Path::new(&dir).join(AGENT_KIND_FILE)).ok()?;
    Some(raw.trim().to_string()).filter(|name| !name.is_empty())
}

pub fn status(info: &Info) -> Status {
    // A failed status counts as dirty: merge and discard must not run over
    // work git could not report.
    let is_dirty = git(&info.path, &["status", "--porcelain"]).map(|out| !out.is_empty()).unwrap_or(true);
    let target = non_empty(git(&info.main_root, &["symbolic-ref", "--short", "-q", "HEAD"]));
    let mut ahead = 0;
    if let (Some(branch), Some(target)) = (&info.branch, &target) {
        if let Ok(count) = git(&info.main_root, &["rev-list", "--count", &format!("{target}..{branch}")]) {
            ahead = count.parse().unwrap_or(0);
        }
    }
    Status { is_dirty, ahead, target }
}

/// A detached HEAD has nothing to merge, so it reports no target.
pub fn merge_check(info: &Info) -> MergeCheck {
    let mut status = status(info);
    if info.branch.is_none() {
        status.target = None;
    }
    let mut behind = 0;
    let mut conflicts = None;
    if let (Some(branch), Some(target)) = (&info.branch, &status.target) {
        if let Ok(count) = git(&info.main_root, &["rev-list", "--count", &format!("{branch}..{target}")]) {
            behind = count.parse().unwrap_or(0);
        }
        conflicts = merge_conflicts(branch, target, &info.main_root);
    }
    MergeCheck { status, behind, target_dirty: is_dirty_checkout(&info.main_root), conflicts }
}

/// Tracked files with uncommitted changes; untracked ones don't count.
pub fn is_dirty_checkout(path: &str) -> bool {
    git(path, &["status", "--porcelain", "--untracked-files=no"]).map(|out| !out.is_empty()).unwrap_or(true)
}

/// Files that conflict when `branch` merges into `target`, without touching
/// any checkout (git 2.38+). nil when git failed.
pub fn merge_conflicts(branch: &str, target: &str, repo: &str) -> Option<Vec<String>> {
    let result = run_git(repo, &["merge-tree", "--write-tree", "--name-only", "--no-messages", target, branch], &[])?;
    match result.status {
        0 => Some(Vec::new()),
        1 => Some(
            result
                .stdout
                .split('\n')
                .skip(1)
                .map(|line| line.trim_end_matches('\r'))
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect(),
        ),
        _ => None,
    }
}

// MARK: - Changes

/// `~/.boo/worktrees` unless the Agents setting "Worktree folder" names another.
pub fn default_root(setting: &str, built_in: &str, home: &str) -> String {
    let folder = setting.trim();
    if folder.is_empty() {
        built_in.to_string()
    } else {
        standardized(&crate::path::expanding_tilde(folder, home))
    }
}

/// `<root>/<repo folder name>`, unless a worktree of another repository with
/// the same name is there: then `<name>-<hash of the repo path>`.
pub fn parent_folder(repo_root: &str, root: &str) -> String {
    let name = file_name(repo_root);
    let plain = join(root, &name);
    let own = standardized(repo_root);
    let owner = std::fs::read_dir(&plain).ok().and_then(|entries| {
        let mut children: Vec<String> =
            entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        children.sort();
        children.into_iter().find_map(|child| main_root(&join(&plain, &child)))
    });
    match owner {
        Some(owner) if owner != own => {
            let digest = hash(&own);
            join(root, &format!("{name}-{}", &digest[..digest.len().min(6)]))
        }
        _ => plain,
    }
}

fn branch_exists(branch: &str, repo: &str) -> bool {
    git(repo, &["rev-parse", "--verify", "-q", &format!("refs/heads/{branch}")]).is_ok()
}

/// Creates branch `boo/<slug>` from `base` (default HEAD), checked out in
/// `<root>/<repo name>/<slug>`; picks a free suffix when either is taken.
pub fn create(repo: &str, name: &str, base: Option<&str>, root: &str, home: Option<&str>) -> Result<Info, GitError> {
    let Some(repo_root) = main_root(repo) else {
        return Err(GitError(format!("{} is not a git repository.", abbreviate(repo, home))));
    };
    let start = base.filter(|base| !base.is_empty()).unwrap_or("HEAD");
    let stem = slug(name);
    let parent = parent_folder(&repo_root, root);
    std::fs::create_dir_all(&parent).map_err(|error| GitError(error.to_string()))?;
    for attempt in 1..=50 {
        let candidate = if attempt == 1 { stem.clone() } else { format!("{stem}-{attempt}") };
        let path = join(&parent, &candidate);
        let branch = format!("{BRANCH_PREFIX}{candidate}");
        if Path::new(&path).exists() || branch_exists(&branch, &repo_root) {
            continue;
        }
        git(&repo_root, &["worktree", "add", "-b", &branch, &path, start])?;
        copy_included_files(&repo_root, &path);
        return Ok(Info { path, main_root: repo_root, branch: Some(branch) });
    }
    Err(GitError(format!("No free worktree name for \"{stem}\".")))
}

/// Copies the untracked files `.worktreeinclude` lists (such as `.env`) into a new worktree.
pub fn copy_included_files(repo_root: &str, worktree: &str) {
    if !Path::new(repo_root).join(".worktreeinclude").exists() {
        return;
    }
    let Ok(files) = git(repo_root, &["ls-files", "--others", "--ignored", "--exclude-from=.worktreeinclude"]) else {
        return;
    };
    for file in files.split('\n').map(str::trim_end).filter(|file| !file.is_empty()) {
        let source = Path::new(repo_root).join(file);
        let target = Path::new(worktree).join(file);
        if target.exists() {
            continue;
        }
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::copy(source, target);
    }
}

/// Merges the task branch into whatever the main checkout has checked out.
/// Never stashes; a conflicting merge is aborted. With `approved_head`,
/// refuses when the branch moved since the user approved.
pub fn merge(info: &Info, approved_head: Option<&str>, home: Option<&str>) -> Result<(), GitError> {
    let Some(branch) = &info.branch else {
        return Err(GitError("The worktree is not on a branch.".into()));
    };
    if let Some(approved_head) = approved_head {
        if let Ok(head) = git(&info.main_root, &["rev-parse", "-q", "--verify", branch]) {
            if head != approved_head {
                let approved = Snapshot { head: Some(approved_head.to_string()), ..Default::default() };
                let current = Snapshot { head: Some(head), ..Default::default() };
                let change = changes(&approved, &current, info).unwrap_or_else(|| "its branch moved".into());
                return Err(GitError(format!(
                    "The task changed since you approved merging it: {change}. Nothing was merged."
                )));
            }
        }
    }
    if status(info).is_dirty {
        return Err(GitError("The worktree has uncommitted changes. Commit or discard them first.".into()));
    }
    if is_dirty_checkout(&info.main_root) {
        return Err(GitError(format!(
            "{} has uncommitted changes. Commit or stash them first.",
            abbreviate(&info.main_root, home)
        )));
    }
    if let Err(error) = git(&info.main_root, &["merge", "--no-ff", "--no-edit", branch]) {
        let _ = git(&info.main_root, &["merge", "--abort"]);
        return Err(error);
    }
    Ok(())
}

/// Deletes the checkout and, when asked, its branch.
pub fn remove(info: &Info, delete_branch: bool) -> Result<(), GitError> {
    git(&info.main_root, &["worktree", "remove", "--force", &info.path])?;
    remove_empty_parent(&info.path);
    if let (true, Some(branch)) = (delete_branch, &info.branch) {
        git(&info.main_root, &["branch", "-D", branch])?;
    }
    Ok(())
}

/// The repo's folder under the worktree root goes once its last task is gone.
pub fn remove_empty_parent(path: &str) {
    let parent = parent_of(path);
    if std::fs::read_dir(&parent).is_ok_and(|mut entries| entries.next().is_none()) {
        let _ = std::fs::remove_dir(&parent);
    }
}

/// "Fix the login bug!" gives "fix-the-login-bug". Never empty.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = true;
    for character in name.to_lowercase().chars() {
        if character.is_ascii_alphanumeric() {
            out.push(character);
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 40 {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "task".into()
    } else {
        out
    }
}

// MARK: - Removal

pub fn snapshot(info: &Info) -> Snapshot {
    let head = git(&info.path, &["rev-parse", "-q", "--verify", "HEAD"]).ok();
    let status = git(&info.path, &["status", "--porcelain", "-uall"]).ok();
    Snapshot {
        tree: working_tree(&info.path, head.as_deref()),
        head,
        status_digest: status.map(|status| hash(&status)),
    }
}

/// Writes the working directory as a tree object through a scratch index,
/// so the real index and the files stay untouched.
pub fn working_tree(path: &str, head: Option<&str>) -> Option<String> {
    let index = std::env::temp_dir().join(format!("boo-index-{}", uuid::Uuid::new_v4()));
    let index_text = display(&index);
    let env = [("GIT_INDEX_FILE", index_text.as_str())];
    let result = (|| {
        if head.is_some() {
            git_with_env(path, &["read-tree", "HEAD"], &env)?;
        }
        git_with_env(path, &["add", "-A", "--", "."], &env)?;
        git_with_env(path, &["write-tree"], &env)
    })();
    let _ = std::fs::remove_file(&index);
    result.ok()
}

/// What changed between the approved state and now, e.g. "2 new commits";
/// nil when nothing did.
pub fn changes(approved: &Snapshot, current: &Snapshot, info: &Info) -> Option<String> {
    if approved == current {
        return None;
    }
    if approved.head != current.head {
        let (Some(old), Some(new)) = (&approved.head, &current.head) else {
            return Some("its HEAD changed".into());
        };
        let is_ancestor = git(&info.path, &["merge-base", "--is-ancestor", old, new]).is_ok();
        let count = git(&info.path, &["rev-list", "--count", &format!("{old}..{new}")]);
        return Some(match (is_ancestor, count) {
            (true, Ok(count)) => {
                let n: u64 = count.parse().unwrap_or(0);
                format!("{n} new commit{}", if n == 1 { "" } else { "s" })
            }
            _ => "its branch moved (rebased or reset)".into(),
        });
    }
    Some("new uncommitted changes".into())
}

/// Deletes the worktree and branch when nothing changed since `approved`.
/// Saves the work first under `refs/boo/trash/<name>` and returns the
/// command that restores it.
pub fn discard(info: &Info, approved: Option<&Snapshot>, now: SystemTime) -> Result<Option<String>, GitError> {
    let current = snapshot(info);
    if let Some(change) = approved.and_then(|approved| changes(approved, &current, info)) {
        return Err(GitError(format!(
            "The task changed since you approved discarding it: {change}. Nothing was deleted."
        )));
    }
    let restore = trash(info, &current);
    remove(info, true)?;
    prune_trash(&info.main_root, now);
    Ok(restore)
}

/// Commits the working tree on top of HEAD and points a trash ref at it.
pub fn trash(info: &Info, snapshot: &Snapshot) -> Option<String> {
    let tree = snapshot.tree.as_deref()?;
    let base = match &info.branch {
        Some(branch) => branch.strip_prefix(BRANCH_PREFIX).unwrap_or(branch).to_string(),
        None => file_name(&info.path),
    };
    let stem = slug(&base);
    let mut name = stem.clone();
    for attempt in 2..=100 {
        if git(&info.main_root, &["rev-parse", "-q", "--verify", &format!("{TRASH_PREFIX}{name}")]).is_err() {
            break;
        }
        name = format!("{stem}-{attempt}");
    }
    let restore_branch = info.branch.clone().unwrap_or_else(|| format!("{BRANCH_PREFIX}{name}"));
    let message = format!("boo: discarded {name}\n\nRestore: git branch {restore_branch} {TRASH_PREFIX}{name}");
    let mut args = vec!["-c", "user.name=Boo", "-c", "user.email=boo@localhost", "commit-tree", tree, "-m", &message];
    if let Some(head) = &snapshot.head {
        args.extend(["-p", head.as_str()]);
    }
    let commit = git(&info.main_root, &args).ok()?;
    git(&info.main_root, &["update-ref", &format!("{TRASH_PREFIX}{name}"), &commit]).ok()?;
    Some(format!("git branch {restore_branch} {TRASH_PREFIX}{name}"))
}

/// Drops trash refs older than `TRASH_MAX_AGE`.
pub fn prune_trash(repo: &str, now: SystemTime) {
    let Ok(list) = git(repo, &["for-each-ref", "--format=%(committerdate:unix) %(refname)", TRASH_PREFIX]) else {
        return;
    };
    let now = now.duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs()).unwrap_or(0);
    let cutoff = now.saturating_sub(TRASH_MAX_AGE);
    for line in list.lines() {
        let Some((time, reference)) = line.split_once(' ') else { continue };
        if time.parse::<u64>().is_ok_and(|time| time < cutoff) {
            let _ = git(repo, &["update-ref", "-d", reference.trim()]);
        }
    }
}

/// Cleanup after a merge, without force: keeps what has unmerged work.
/// Returns what it kept, nil when everything was removed.
pub fn remove_merged(info: &Info, home: Option<&str>) -> Option<String> {
    let path = abbreviate(&info.path, home);
    let Some(branch) = &info.branch else {
        return Some(format!("kept {path}: it is not on a branch"));
    };
    let is_merged = || git(&info.main_root, &["merge-base", "--is-ancestor", branch, "HEAD"]).is_ok();
    if !is_merged() {
        return Some(format!("kept {path}: {branch} has commits that are not merged"));
    }
    if let Err(error) = git(&info.main_root, &["worktree", "remove", &info.path]) {
        return Some(format!("kept {path}: {error}"));
    }
    remove_empty_parent(&info.path);
    if !is_merged() {
        return Some(format!("kept branch {branch}: it has commits that are not merged"));
    }
    if let Err(error) = git(&info.main_root, &["branch", "-D", branch]) {
        return Some(format!("kept branch {branch}: {error}"));
    }
    None
}

// MARK: - Approval cards

/// What a discard deletes, for its confirmation.
pub fn discard_summary(info: &Info, status: &Status) -> String {
    let mut losses = Vec::new();
    if status.ahead > 0 {
        losses.push(format!("{} unmerged commit{}", status.ahead, if status.ahead == 1 { "" } else { "s" }));
    }
    if status.is_dirty {
        losses.push("uncommitted changes".to_string());
    }
    let mut text = "Closes the workspace and deletes the worktree".to_string();
    if let Some(branch) = &info.branch {
        text += &format!(" and branch {branch}");
    }
    if losses.is_empty() {
        text += ".";
    } else {
        text += &format!(", losing {}. A copy stays restorable for 14 days.", losses.join(" and "));
    }
    text
}

/// The confirmation text for a merge, and the branch head it pins (nil when
/// the merge would fail anyway).
pub fn merge_card(info: &Info, cleanup: bool, home: Option<&str>) -> (String, Option<String>) {
    let check = merge_check(info);
    if let Some(blocker) = check.blocker_message(info, home) {
        return (format!("Will fail: {blocker}"), None);
    }
    let branch = info.branch.as_deref().unwrap_or("the worktree");
    let ahead = check.status.ahead;
    let text = format!(
        "Merges {ahead} commit{} from {branch} into {}{}",
        if ahead == 1 { "" } else { "s" },
        check.status.target.as_deref().unwrap_or("the main checkout"),
        if cleanup { ", then removes the worktree." } else { "." }
    );
    let head =
        info.branch.as_ref().and_then(|branch| git(&info.main_root, &["rev-parse", "-q", "--verify", branch]).ok());
    (text, head)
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

    fn commit(dir: &str, file: &str, text: &str) {
        std::fs::write(Path::new(dir).join(file), text).unwrap();
        git(dir, &["add", "."]).unwrap();
        git(dir, &["commit", "-q", "-m", file]).unwrap();
    }

    #[test]
    fn slug_matches_swift() {
        assert_eq!(slug("Fix the login bug!"), "fix-the-login-bug");
        assert_eq!(slug("  --Ünïcode ok"), "n-code-ok");
        assert_eq!(slug("!!!"), "task");
        assert_eq!(slug(&"a".repeat(60)).len(), 40);
        assert_eq!(slug("abc def-"), "abc-def");
    }

    #[test]
    fn abbreviates_home() {
        assert_eq!(abbreviate("/Users/a/x", Some("/Users/a")), "~/x");
        assert_eq!(abbreviate("/Users/ab", Some("/Users/a")), "/Users/ab");
        assert_eq!(abbreviate("/Users/a", Some("/Users/a/")), "~");
    }

    #[test]
    fn blockers_in_order() {
        let mut check = MergeCheck {
            status: Status { is_dirty: true, ahead: 0, target: None },
            behind: 0,
            target_dirty: true,
            conflicts: Some(vec!["a".into()]),
        };
        assert_eq!(check.blocker(), Some("no_target"));
        check.status.target = Some("main".into());
        assert_eq!(check.blocker(), Some("dirty"));
        check.status.is_dirty = false;
        assert_eq!(check.blocker(), Some("target_dirty"));
        check.target_dirty = false;
        assert_eq!(check.blocker(), Some("conflicts"));
        let info = Info { path: "/w".into(), main_root: "/m".into(), branch: Some("boo/x".into()) };
        assert_eq!(
            check.blocker_message(&info, None).unwrap(),
            "boo/x conflicts with main in a. Ask its agent to rebase onto main."
        );
        check.conflicts = Some(vec![]);
        assert_eq!(check.blocker(), Some("nothing_to_merge"));
        assert_eq!(check.blocker_message(&info, None).unwrap(), "boo/x has no commits that main lacks.");
        check.status.ahead = 2;
        assert_eq!(check.blocker(), None);
        assert_eq!(check.blocker_message(&info, None), None);
    }

    #[test]
    fn discard_summary_lists_losses() {
        let info = Info { path: "/w".into(), main_root: "/m".into(), branch: Some("boo/x".into()) };
        let clean = Status { is_dirty: false, ahead: 0, target: Some("main".into()) };
        assert_eq!(discard_summary(&info, &clean), "Closes the workspace and deletes the worktree and branch boo/x.");
        let lossy = Status { is_dirty: true, ahead: 1, target: None };
        assert_eq!(
            discard_summary(&info, &lossy),
            "Closes the workspace and deletes the worktree and branch boo/x, losing 1 unmerged commit and \
             uncommitted changes. A copy stays restorable for 14 days."
        );
    }

    #[test]
    fn create_status_merge_and_cleanup() {
        let temp = TempRepo::new("merge");
        let info = create(&temp.repo, "Fix the bug", None, &temp.worktrees(), None).unwrap();
        assert_eq!(info.branch.as_deref(), Some("boo/fix-the-bug"));
        assert!(info.path.ends_with("fix-the-bug"));
        assert_eq!(self::info(&info.path).unwrap(), Info { path: standardized(&info.path), ..info.clone() });
        assert_eq!(main_root(&info.path).as_deref(), Some(temp.repo.as_str()));
        assert_eq!(self::info(&temp.repo), None);

        // A second task with the same name gets a suffix.
        let second = create(&temp.repo, "Fix the bug", None, &temp.worktrees(), None).unwrap();
        assert_eq!(second.branch.as_deref(), Some("boo/fix-the-bug-2"));

        let check = merge_check(&info);
        assert_eq!(check.blocker(), Some("nothing_to_merge"));
        assert_eq!(check.status.target.as_deref(), Some("main"));

        commit(&info.path, "b.txt", "two\n");
        let check = merge_check(&info);
        assert_eq!((check.status.ahead, check.behind, check.blocker()), (1, 0, None));
        let (text, head) = merge_card(&info, true, None);
        assert_eq!(text, "Merges 1 commit from boo/fix-the-bug into main, then removes the worktree.");
        assert!(head.is_some());

        // Dirty worktree blocks.
        std::fs::write(Path::new(&info.path).join("c.txt"), "x").unwrap();
        assert_eq!(merge_check(&info).blocker(), Some("dirty"));
        std::fs::remove_file(Path::new(&info.path).join("c.txt")).unwrap();

        // A moved branch refuses an approved merge.
        let error = merge(&info, Some("0000000000000000000000000000000000000000"), None).unwrap_err();
        assert!(error.0.starts_with("The task changed since you approved merging it: "), "{error}");

        merge(&info, head.as_deref(), None).unwrap();
        assert!(Path::new(&temp.repo).join("b.txt").exists());
        assert_eq!(remove_merged(&info, None), None);
        assert!(!Path::new(&info.path).exists());
        assert!(!branch_exists("boo/fix-the-bug", &temp.repo));
    }

    #[test]
    fn conflicts_are_listed() {
        let temp = TempRepo::new("conflict");
        let info = create(&temp.repo, "edit a", None, &temp.worktrees(), None).unwrap();
        commit(&info.path, "a.txt", "task\n");
        commit(&temp.repo, "a.txt", "main\n");
        let check = merge_check(&info);
        // git < 2.38 has no merge-tree --write-tree: then conflicts is nil.
        if let Some(conflicts) = &check.conflicts {
            assert_eq!(conflicts, &vec!["a.txt".to_string()]);
            assert_eq!(check.blocker(), Some("conflicts"));
        }
        assert_eq!(check.behind, 1);
    }

    #[test]
    fn discard_keeps_a_restorable_copy() {
        let temp = TempRepo::new("discard");
        let info = create(&temp.repo, "throw away", None, &temp.worktrees(), None).unwrap();
        commit(&info.path, "b.txt", "two\n");
        std::fs::write(Path::new(&info.path).join("new.txt"), "draft").unwrap();
        let approved = snapshot(&info);
        assert!(approved.tree.is_some());
        assert_eq!(changes(&approved, &snapshot(&info), &info), None);

        // New work after approval stops the discard.
        std::fs::write(Path::new(&info.path).join("more.txt"), "x").unwrap();
        let error = discard(&info, Some(&approved), SystemTime::now()).unwrap_err();
        assert_eq!(
            error.0,
            "The task changed since you approved discarding it: new uncommitted changes. Nothing was deleted."
        );
        commit(&info.path, "more.txt", "x");
        assert_eq!(changes(&approved, &snapshot(&info), &info).as_deref(), Some("1 new commit"));

        let restore = discard(&info, None, SystemTime::now()).unwrap();
        assert_eq!(restore.as_deref(), Some("git branch boo/throw-away refs/boo/trash/throw-away"));
        assert!(!Path::new(&info.path).exists());
        assert!(git(&temp.repo, &["rev-parse", "-q", "--verify", "refs/boo/trash/throw-away"]).is_ok());

        // Old trash is pruned.
        let later = SystemTime::now() + Duration::from_secs(TRASH_MAX_AGE + 60);
        prune_trash(&temp.repo, later);
        assert!(git(&temp.repo, &["rev-parse", "-q", "--verify", "refs/boo/trash/throw-away"]).is_err());
    }

    #[test]
    fn parent_folder_avoids_other_repos() {
        let one = TempRepo::new("parent-a");
        let two = TempRepo::new("parent-b");
        let root = one.worktrees();
        let first = create(&one.repo, "x", None, &root, None).unwrap();
        assert_eq!(parent_of(&first.path), join(&root, "repo"));
        let other = create(&two.repo, "x", None, &root, None).unwrap();
        assert_ne!(parent_of(&other.path), join(&root, "repo"));
        assert!(file_name(&parent_of(&other.path)).starts_with("repo-"));
        let _ = remove(&other, true);
    }

    #[test]
    fn records_agent_kind_and_copies_includes() {
        let temp = TempRepo::new("include");
        std::fs::write(Path::new(&temp.repo).join(".gitignore"), ".env\n").unwrap();
        std::fs::write(Path::new(&temp.repo).join(".worktreeinclude"), ".env\n").unwrap();
        std::fs::write(Path::new(&temp.repo).join(".env"), "SECRET=1").unwrap();
        let info = create(&temp.repo, "inc", None, &temp.worktrees(), None).unwrap();
        assert!(Path::new(&info.path).join(".env").exists());
        record_agent_kind("codex", &info.path);
        assert_eq!(agent_kind(&info.path).as_deref(), Some("codex"));
    }

    #[test]
    fn create_outside_git_fails() {
        let temp = TempRepo::new("nogit");
        let plain = join(&temp.root, "plain");
        std::fs::create_dir_all(&plain).unwrap();
        let error = create(&plain, "x", None, &temp.worktrees(), None).unwrap_err();
        assert_eq!(error.0, format!("{plain} is not a git repository."));
    }
}
