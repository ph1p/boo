//! What the sidebar shows besides the crew: the agent config files and the
//! linked worktrees found for the terminal's folder, which agent CLIs are
//! installed, and the labels of the running agent (status item, title).
//!
//! The parsing and formatting are pure and tested; [`scan`] reads the file
//! system and git and runs off the UI thread.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use boo_core::agents::catalog::Catalog;
use boo_core::agents::AgentKind;
use boo_core::worktree;
use boo_plugin::style::Icon;

/// Markers of a project's root, walked up from the folder.
const PROJECT_MARKERS: [&str; 4] = [".git", ".claude", "AGENTS.md", "CLAUDE.md"];
/// How many parents the root search climbs.
const ROOT_DEPTH: usize = 20;

/// Where a config file lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Project,
    Global,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::Project => "project",
            Scope::Global => "global",
        }
    }
}

/// A config file an agent reads, relative to the project root or `$HOME`.
struct Spec {
    path: &'static str,
    name: &'static str,
    icon: Icon,
    scope: Scope,
}

const fn project(path: &'static str, name: &'static str, icon: Icon) -> Spec {
    Spec { path, name, icon, scope: Scope::Project }
}

const fn global(path: &'static str, name: &'static str, icon: Icon) -> Spec {
    Spec { path, name, icon, scope: Scope::Global }
}

/// Every agent's config files, in the order Swift's adapters list them.
const SPECS: [Spec; 29] = [
    project(".claude/CLAUDE.md", "CLAUDE.md", Icon::FileText),
    project("CLAUDE.md", "CLAUDE.md", Icon::FileText),
    project(".claude/settings.json", "Settings", Icon::Settings),
    project(".claude/settings.local.json", "Local Settings", Icon::Settings),
    project(".claude/mcp.json", "MCP Servers", Icon::Server),
    global(".claude/settings.json", "Global Settings", Icon::Settings),
    global(".claude.json", "Global MCP", Icon::Server),
    global(".claude/CLAUDE.md", "Global CLAUDE.md", Icon::FileText),
    project("AGENTS.md", "AGENTS.md", Icon::Users),
    project(".codex/config.toml", "Codex Config", Icon::Settings),
    global(".codex/config.toml", "Global Codex Config", Icon::Settings),
    project("opencode.json", "OpenCode Config", Icon::Settings),
    project("opencode.jsonc", "OpenCode Config", Icon::Settings),
    project(".opencode", "OpenCode Plugins", Icon::Puzzle),
    global(".config/opencode/opencode.json", "Global OpenCode Config", Icon::Settings),
    project(".github/copilot-instructions.md", "Copilot Instructions", Icon::FileText),
    project(".github/copilot/settings.json", "Copilot Settings", Icon::Settings),
    project(".github/hooks", "Copilot Hooks", Icon::Puzzle),
    global(".copilot/settings.json", "Global Copilot Settings", Icon::Settings),
    global(".copilot/mcp-config.json", "Copilot MCP", Icon::Server),
    global(".copilot/copilot-instructions.md", "Global Copilot Instructions", Icon::FileText),
    project(".pi/settings.json", "pi Settings", Icon::Settings),
    project(".pi/extensions", "pi Extensions", Icon::Puzzle),
    global(".pi/agent/settings.json", "Global pi Settings", Icon::Settings),
    global(".pi/agent/AGENTS.md", "Global pi AGENTS.md", Icon::FileText),
    project(".hermes.md", ".hermes.md", Icon::FileText),
    project("HERMES.md", "HERMES.md", Icon::FileText),
    global(".hermes/config.yaml", "Global Hermes Config", Icon::Settings),
    global(".hermes/SOUL.md", "Hermes SOUL.md", Icon::FileText),
];

/// One config file found on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigFile {
    pub name: String,
    pub path: String,
    pub icon: Icon,
    pub scope: Scope,
}

/// A linked worktree of the project (not the main checkout).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    pub path: String,
    /// The branch, or `detached @ <sha>`.
    pub branch: String,
}

impl Worktree {
    /// The folder's name.
    pub fn name(&self) -> &str {
        self.path.trim_end_matches('/').rsplit('/').next().unwrap_or(&self.path)
    }
}

/// Everything found for one folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scan {
    pub root: String,
    pub config: Vec<ConfigFile>,
    pub worktrees: Vec<Worktree>,
    /// The agent CLIs on `PATH`.
    pub installed: Vec<AgentKind>,
    /// The crew and agent files of `root`, with the global ones of `~/.boo`.
    pub crews: Catalog,
}

/// The first folder at or above `start` holding a project marker.
pub fn find_project_root(start: &str, markers: &[&str]) -> Option<String> {
    let mut dir = Path::new(start);
    for _ in 0..ROOT_DEPTH {
        if markers.iter().any(|marker| dir.join(marker).exists()) {
            return Some(dir.to_string_lossy().into_owned());
        }
        dir = dir.parent()?;
    }
    None
}

/// The config files that exist under `root` and `home`, each path once.
pub fn detect_config(root: &str, home: Option<&str>) -> Vec<ConfigFile> {
    let mut files: Vec<ConfigFile> = Vec::new();
    for spec in &SPECS {
        // Skill folders are listed by their SKILL.md files, not as one row.
        if spec.path.ends_with("skills") {
            continue;
        }
        let base = match spec.scope {
            Scope::Project => Some(root),
            Scope::Global => home,
        };
        let Some(base) = base else { continue };
        let path = Path::new(base).join(spec.path);
        let path = path.to_string_lossy().into_owned();
        if Path::new(&path).exists() && !files.iter().any(|file| file.path == path) {
            files.push(ConfigFile { name: spec.name.to_string(), path, icon: spec.icon, scope: spec.scope });
        }
    }
    files
}

/// Parses `git worktree list --porcelain`: the linked worktrees, skipping
/// the entry for `project_root` and bare records. Records are separated by
/// blank lines and start with `worktree <path>`.
pub fn parse_worktrees(output: &str, project_root: &str) -> Vec<Worktree> {
    let mut out = Vec::new();
    let (mut path, mut branch, mut head, mut bare) = (None::<String>, None::<String>, None::<String>, false);
    let mut flush =
        |path: &mut Option<String>, branch: &mut Option<String>, head: &mut Option<String>, bare: &mut bool| {
            let (p, b, h, was_bare) = (path.take(), branch.take(), head.take(), std::mem::take(bare));
            let Some(p) = p.filter(|p| !was_bare && p != project_root) else { return };
            let name = p.trim_end_matches('/').rsplit('/').next().unwrap_or(&p).to_string();
            out.push(Worktree { branch: b.or(h.map(|sha| format!("detached @ {sha}"))).unwrap_or(name), path: p });
        };
    for line in output.lines() {
        if line.is_empty() {
            flush(&mut path, &mut branch, &mut head, &mut bare);
        } else if let Some(rest) = line.strip_prefix("worktree ") {
            flush(&mut path, &mut branch, &mut head, &mut bare);
            path = Some(rest.to_string());
        } else if let Some(rest) = line.strip_prefix("branch refs/heads/") {
            branch = Some(rest.to_string());
        } else if let Some(rest) = line.strip_prefix("HEAD ") {
            head = Some(rest.chars().take(7).collect());
        } else if line == "bare" {
            bare = true;
        }
    }
    flush(&mut path, &mut branch, &mut head, &mut bare);
    out
}

fn created(path: &str) -> SystemTime {
    std::fs::metadata(path).and_then(|meta| meta.created()).unwrap_or(SystemTime::UNIX_EPOCH)
}

/// The project's linked worktrees, newest first. Blocks on git.
pub fn detect_worktrees(root: &str) -> Vec<Worktree> {
    let Ok(output) = worktree::git(root, &["--no-optional-locks", "worktree", "list", "--porcelain"]) else {
        return Vec::new();
    };
    let mut worktrees = parse_worktrees(&output, root);
    worktrees.sort_by_key(|tree| std::cmp::Reverse(created(&tree.path)));
    worktrees
}

/// The task agents whose command is a file in one of `path`'s folders.
pub fn installed_in(path: &std::ffi::OsStr) -> Vec<AgentKind> {
    let dirs: Vec<PathBuf> = std::env::split_paths(path).collect();
    AgentKind::TASK_KINDS
        .into_iter()
        .filter(|kind| {
            let Some(binary) = kind.binary() else { return false };
            dirs.iter().any(|dir| dir.join(binary).is_file() || dir.join(format!("{binary}.exe")).is_file())
        })
        .collect()
}

/// Reads config, worktrees and installed CLIs for `cwd`. Blocks.
/// The project folder of `cwd`: the nearest folder up with a marker like
/// `.git`, else `cwd`. Crew files are read, and crews started, there.
pub fn project_root(cwd: &str) -> String {
    find_project_root(cwd, &PROJECT_MARKERS).unwrap_or_else(|| cwd.to_string())
}

pub fn scan(cwd: &str, home: Option<&str>) -> Scan {
    let root = project_root(cwd);
    Scan {
        config: detect_config(&root, home),
        worktrees: detect_worktrees(&root),
        installed: std::env::var_os("PATH").map(|path| installed_in(&path)).unwrap_or_default(),
        crews: Catalog::load(Path::new(&root), home.map(|home| Path::new(home).join(".boo")).as_deref()),
        root,
    }
}

/// A running time as a short label: "<1m", "4m", "1h 2m".
pub fn runtime_label(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let (hours, minutes) = (total / 3600, total % 3600 / 60);
    match (hours, minutes) {
        (0, 0) => "<1m".to_string(),
        (0, m) => format!("{m}m"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// The status bar text of a running agent: "Claude · 3 files · 4m". The
/// runtime joins after the first minute, the file count when there are any.
pub fn status_text(name: &str, files: usize, seconds: f64) -> String {
    let mut text = name.to_string();
    if files > 0 {
        text.push_str(&format!(" \u{00B7} {files} file{}", if files == 1 { "" } else { "s" }));
    }
    if seconds >= 60.0 {
        text.push_str(&format!(" \u{00B7} {}", runtime_label(seconds)));
    }
    text
}

/// The sidebar title of a running agent: "Claude · 4m".
pub fn title_text(name: &str, seconds: f64) -> String {
    format!("{name} \u{00B7} {}", runtime_label(seconds))
}

/// `path` with `home` as `~`.
pub fn tilde(path: &str, home: Option<&str>) -> String {
    worktree::abbreviate(path, home)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-agents-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn worktrees_skip_main_and_bare() {
        let output = "worktree /repo\nHEAD aaaaaaaaaaaa\nbranch refs/heads/main\n\n\
                      worktree /wt/feature\nHEAD bbbbbbbbbbbb\nbranch refs/heads/feat/x\n\n\
                      worktree /wt/loose\nHEAD cccccccccccc\ndetached\n\n\
                      worktree /bare\nbare";
        let found = parse_worktrees(output, "/repo");
        assert_eq!(
            found,
            [
                Worktree { path: "/wt/feature".into(), branch: "feat/x".into() },
                Worktree { path: "/wt/loose".into(), branch: "detached @ ccccccc".into() },
            ]
        );
        assert_eq!(found[0].name(), "feature");
        assert!(parse_worktrees("", "/repo").is_empty());
    }

    #[test]
    fn worktree_without_head_is_named_by_folder() {
        let found = parse_worktrees("worktree /wt/odd\n", "/repo");
        assert_eq!(found[0].branch, "odd");
    }

    #[test]
    fn project_root_walks_up_to_a_marker() {
        let dir = temp("root");
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("CLAUDE.md"), "x").unwrap();
        let start = dir.join("a/b");
        assert_eq!(find_project_root(start.to_str().unwrap(), &["CLAUDE.md"]), Some(dir.to_string_lossy().into()));
        assert_eq!(find_project_root(start.to_str().unwrap(), &["no-such-marker-boo"]), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn config_lists_project_and_global_files_once() {
        let project = temp("config-project");
        let home = temp("config-home");
        std::fs::create_dir_all(project.join(".claude")).unwrap();
        std::fs::write(project.join(".claude/settings.json"), "{}").unwrap();
        std::fs::write(project.join("AGENTS.md"), "x").unwrap();
        std::fs::write(home.join(".claude.json"), "{}").unwrap();
        let files = detect_config(project.to_str().unwrap(), home.to_str());
        let names: Vec<&str> = files.iter().map(|file| file.name.as_str()).collect();
        assert_eq!(names, ["Settings", "Global MCP", "AGENTS.md"]);
        assert_eq!(files[1].scope, Scope::Global);
        // Home equal to the project root must not list a file twice.
        let same = detect_config(project.to_str().unwrap(), project.to_str());
        let mut paths: Vec<&str> = same.iter().map(|file| file.path.as_str()).collect();
        let before = paths.len();
        paths.dedup();
        assert_eq!(paths.len(), before);
        assert!(detect_config(project.to_str().unwrap(), None).iter().all(|f| f.scope == Scope::Project));
        let _ = std::fs::remove_dir_all(project);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn installed_agents_are_found_on_the_path() {
        let bin = temp("bin");
        std::fs::write(bin.join("claude"), "").unwrap();
        std::fs::write(bin.join("codex"), "").unwrap();
        let path = std::env::join_paths([&bin]).unwrap();
        assert_eq!(installed_in(&path), [AgentKind::ClaudeCode, AgentKind::Codex]);
        assert!(installed_in(std::ffi::OsStr::new("")).is_empty());
        let _ = std::fs::remove_dir_all(bin);
    }

    #[test]
    fn runtime_reads_like_swift() {
        assert_eq!(runtime_label(0.0), "<1m");
        assert_eq!(runtime_label(59.9), "<1m");
        assert_eq!(runtime_label(240.0), "4m");
        assert_eq!(runtime_label(3600.0), "1h 0m");
        assert_eq!(runtime_label(3.0 * 3600.0 + 125.0), "3h 2m");
        assert_eq!(runtime_label(-5.0), "<1m");
    }

    #[test]
    fn status_text_adds_files_and_runtime() {
        assert_eq!(status_text("Claude", 0, 10.0), "Claude");
        assert_eq!(status_text("Claude", 1, 10.0), "Claude \u{00B7} 1 file");
        assert_eq!(status_text("Claude", 3, 240.0), "Claude \u{00B7} 3 files \u{00B7} 4m");
        assert_eq!(status_text("Codex", 0, 61.0), "Codex \u{00B7} 1m");
        assert_eq!(title_text("Claude", 240.0), "Claude \u{00B7} 4m");
        assert_eq!(title_text("Claude", 5.0), "Claude \u{00B7} <1m");
    }

    #[test]
    fn spec_table_has_no_duplicate_rows() {
        for (index, spec) in SPECS.iter().enumerate() {
            assert!(!SPECS[..index].iter().any(|other| other.path == spec.path && other.scope == spec.scope));
        }
    }
}
