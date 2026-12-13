//! Background work: git and transcript reads that must stay off the UI
//! thread. Each function is a `Poller` job: plain inputs in, owned data out.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use boo_core::agents::timeline::{AgentTimeline, TimelineStore};
use boo_core::path::expanding_tilde;
use boo_core::review::{self, Changes};
use boo_core::worktree;

use crate::model::TaskCandidate;

/// `$HOME`, or `%USERPROFILE%` on Windows.
pub fn home() -> Option<String> {
    std::env::var("HOME").ok().or_else(|| std::env::var("USERPROFILE").ok()).filter(|home| !home.is_empty())
}

/// A workspace whose folder is in a git repository.
#[derive(Clone, Debug)]
pub struct Task {
    pub candidate: TaskCandidate,
    /// The repository's top folder.
    pub root: String,
    /// The branch checked out; None when detached.
    pub branch: Option<String>,
}

/// The candidates whose folder is in a git repository, one per repository.
pub fn load_tasks(candidates: Vec<TaskCandidate>) -> Vec<Task> {
    let mut tasks: Vec<Task> = Vec::new();
    for candidate in candidates {
        let Some(root) = worktree::repo_root(&candidate.folder) else { continue };
        if tasks.iter().any(|task| task.root == root) {
            continue;
        }
        let branch = worktree::branch(&root);
        tasks.push(Task { candidate, root, branch });
    }
    tasks
}

/// What the review shows for one task.
#[derive(Clone, Debug)]
pub struct Review {
    pub changes: Result<Changes, String>,
}

/// The folder's changes: against the merge base on a linked worktree, else
/// against HEAD.
pub fn load_review(folder: &str) -> Review {
    let home = home();
    Review { changes: review::changes(folder, home.as_deref()).map_err(|error| error.0) }
}

/// How many files differ from HEAD in the work tree at `root`, untracked
/// ones included: the status item's "3 files".
pub fn changed_files(root: &str) -> usize {
    worktree::git(root, &["status", "--porcelain"])
        .map_or(0, |out| out.lines().filter(|l| !l.trim().is_empty()).count())
}

/// The transcript of a Claude session, as `agent_timeline` finds it.
pub fn transcript(session: &str, home: &str) -> Option<PathBuf> {
    if session.is_empty() || session.contains('/') || session.contains('\\') {
        return None;
    }
    let config = std::env::var("CLAUDE_CONFIG_DIR")
        .ok()
        .map(|dir| expanding_tilde(&dir, home))
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(home).join(".claude"));
    let file = format!("{session}.jsonl");
    std::fs::read_dir(config.join("projects"))
        .ok()?
        .flatten()
        .map(|entry| entry.path().join(&file))
        .find(|path| path.is_file())
}

/// The session's timeline; the store reads only what was appended since
/// the last load.
pub fn load_timeline(store: &Arc<Mutex<TimelineStore>>, session: &str) -> Result<AgentTimeline, String> {
    let home = home().ok_or("HOME is not set")?;
    let path = transcript(session, &home).ok_or_else(|| format!("No transcript for session {session}."))?;
    let mut store = store.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    store.load(&path).ok_or_else(|| format!("Could not read {}.", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_rejects_paths() {
        assert_eq!(transcript("../x", "/nonexistent-home"), None);
        assert_eq!(transcript("", "/nonexistent-home"), None);
        assert_eq!(transcript("abc", "/nonexistent-home"), None);
    }

    #[test]
    fn folders_outside_git_are_not_tasks() {
        let candidate = TaskCandidate {
            tab_id: "A".into(),
            workspace_id: "W".into(),
            workspace: "tmp".into(),
            folder: "/nonexistent-folder".into(),
            agent: None,
        };
        assert!(load_tasks(vec![candidate]).is_empty());
        let review = load_review("/nonexistent-folder");
        assert!(review.changes.is_err());
        assert_eq!(changed_files("/nonexistent-folder"), 0);
    }
}
