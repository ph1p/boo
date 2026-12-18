//! The git branch a folder is on, read from `.git/HEAD` without spawning git.

use std::path::{Path, PathBuf};

/// The branch checked out in the repository holding `folder`, or a short
/// commit hash when HEAD is detached. None outside a repository.
pub fn branch_at(folder: &Path) -> Option<String> {
    read_head(folder).and_then(|head| parse_head(&head))
}

/// Reads HEAD of the repository containing `folder`, walking up to find
/// `.git`. A `.git` file (worktree, submodule) points at the real git dir.
pub fn read_head(folder: &Path) -> Option<String> {
    let mut dir = Some(folder);
    while let Some(current) = dir {
        let dot_git = current.join(".git");
        if dot_git.is_dir() {
            return std::fs::read_to_string(dot_git.join("HEAD")).ok();
        }
        if dot_git.is_file() {
            let link = std::fs::read_to_string(&dot_git).ok()?;
            let target = parse_gitdir(&link)?;
            let git_dir = if target.is_absolute() { target } else { current.join(target) };
            return std::fs::read_to_string(git_dir.join("HEAD")).ok();
        }
        dir = current.parent();
    }
    None
}

/// The path in a `.git` file's `gitdir: <path>` line.
pub fn parse_gitdir(contents: &str) -> Option<PathBuf> {
    let path = contents.lines().find_map(|line| line.strip_prefix("gitdir:"))?.trim();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// The branch named by a HEAD file: `ref: refs/heads/x` gives `x`; a
/// detached hash gives its first seven characters.
pub fn parse_head(head: &str) -> Option<String> {
    let head = head.trim();
    if let Some(reference) = head.strip_prefix("ref:") {
        let reference = reference.trim();
        let name = reference.strip_prefix("refs/heads/").unwrap_or(reference);
        return (!name.is_empty()).then(|| name.to_string());
    }
    let detached = head.len() >= 7 && head.chars().all(|c| c.is_ascii_hexdigit());
    detached.then(|| head[..7].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_names_the_branch_or_a_short_hash() {
        assert_eq!(parse_head("ref: refs/heads/main\n").as_deref(), Some("main"));
        assert_eq!(parse_head("ref: refs/heads/feat/sidebar").as_deref(), Some("feat/sidebar"));
        assert_eq!(parse_head("0d12eea9f00c0ffee0d12eea9f00c0ffee000000\n").as_deref(), Some("0d12eea"));
        assert_eq!(parse_head("ref: "), None);
        assert_eq!(parse_head("garbage"), None);
        assert_eq!(parse_head(""), None);
    }

    #[test]
    fn gitdir_files_point_at_the_real_git_dir() {
        assert_eq!(parse_gitdir("gitdir: /repo/.git/worktrees/x\n"), Some(PathBuf::from("/repo/.git/worktrees/x")));
        assert_eq!(parse_gitdir("gitdir:"), None);
        assert_eq!(parse_gitdir("nothing"), None);
    }

    #[test]
    fn folders_walk_up_to_their_repository() {
        let root = std::env::temp_dir().join(format!("boo-git-head-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("src/deep")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/topic\n").unwrap();
        assert_eq!(branch_at(&root.join("src/deep")).as_deref(), Some("topic"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
