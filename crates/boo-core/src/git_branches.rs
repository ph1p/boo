//! A repository's local branches, most recently committed first, and
//! switching between them, through the `git` on PATH. Both block on git:
//! callers run them off the UI thread.

use crate::worktree::{git, GitError};

/// A local branch, and whether it is checked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub current: bool,
}

/// `git for-each-ref` arguments listing local branches newest commit first,
/// each line `*` or a space for HEAD, then the short name.
pub const LIST_ARGS: [&str; 4] =
    ["for-each-ref", "--sort=-committerdate", "--format=%(HEAD)%(refname:short)", "refs/heads"];

/// The git arguments that check out the local branch `name`.
pub fn switch_args(name: &str) -> [&str; 2] {
    ["switch", name]
}

/// The branches [`LIST_ARGS`] printed, in git's order (newest commit first).
pub fn parse(output: &str) -> Vec<Branch> {
    output
        .lines()
        .filter_map(|line| {
            let current = line.starts_with('*');
            let name = line.get(1..).unwrap_or_default().trim();
            (!name.is_empty()).then(|| Branch { name: name.to_string(), current })
        })
        .collect()
}

/// The local branches of the repository holding `folder`.
pub fn list(folder: &str) -> Result<Vec<Branch>, GitError> {
    git(folder, &LIST_ARGS).map(|out| parse(&out))
}

/// Checks out `name` in the repository holding `folder`; fails with git's
/// message (local changes in the way, an unknown branch).
pub fn switch(folder: &str, name: &str) -> Result<(), GitError> {
    git(folder, &switch_args(name)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::{git_with_env, tests::TempRepo};

    #[test]
    fn parses_the_current_branch_and_keeps_gits_order() {
        let branches = parse("*main\n feat/auth\n\n release/1.78\n");
        let names: Vec<_> = branches.iter().map(|b| (b.name.as_str(), b.current)).collect();
        assert_eq!(names, [("main", true), ("feat/auth", false), ("release/1.78", false)]);
        assert!(parse("").is_empty());
    }

    #[test]
    fn switching_names_only_the_branch() {
        assert_eq!(switch_args("feat/x"), ["switch", "feat/x"]);
        assert_eq!(LIST_ARGS[1], "--sort=-committerdate");
    }

    #[test]
    fn lists_newest_first_and_switches() {
        let temp = TempRepo::new("branches");
        let repo = temp.repo.as_str();
        git(repo, &["branch", "old"]).unwrap();
        git(repo, &["switch", "-q", "-c", "fresh"]).unwrap();
        let date = [("GIT_COMMITTER_DATE", "2099-01-01 00:00:00 +0000")];
        git_with_env(repo, &["commit", "-q", "--allow-empty", "-m", "later"], &date).unwrap();
        let names: Vec<_> = list(repo).unwrap().into_iter().map(|b| (b.name, b.current)).collect();
        assert_eq!(names[0], ("fresh".to_string(), true));
        assert_eq!(names.len(), 3);
        switch(repo, "old").unwrap();
        assert!(list(repo).unwrap().iter().any(|b| b.name == "old" && b.current));
        assert!(switch(repo, "missing").is_err());
    }
}
