//! Finds the tasks of the project around a working directory:
//! package.json scripts, make targets, just recipes
//! and the standard cargo and SwiftPM commands.

use std::fs;
use std::path::Path;

use boo_plugin::serde_json::{self, Value};

/// A runnable project task.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProjectTask {
    /// The tool that runs it (`pnpm`, `make`, `just`, `cargo`, `swift`...).
    pub tool: String,
    pub name: String,
    pub command: String,
    /// The script body or doc comment, shown under the name.
    pub detail: String,
}

impl ProjectTask {
    fn new(tool: &str, name: &str, command: String, detail: impl Into<String>) -> Self {
        Self { tool: tool.to_string(), name: name.to_string(), command, detail: detail.into() }
    }

    pub fn id(&self) -> String {
        format!("{}:{}", self.tool, self.name)
    }
}

/// The tasks found in one folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskGroup {
    pub root: String,
    pub tasks: Vec<ProjectTask>,
}

const PACKAGE_JSON: &str = "package.json";
const MAKEFILES: [&str; 3] = ["GNUmakefile", "makefile", "Makefile"];
const JUSTFILES: [&str; 3] = ["justfile", "Justfile", ".justfile"];
const CARGO_TOML: &str = "Cargo.toml";
const PACKAGE_SWIFT: &str = "Package.swift";
const LOCKFILES: [(&str, &str); 5] = [
    ("pnpm-lock.yaml", "pnpm"),
    ("yarn.lock", "yarn"),
    ("bun.lockb", "bun"),
    ("bun.lock", "bun"),
    ("package-lock.json", "npm"),
];

/// The nearest folder with tasks at or above `cwd`, plus the repository
/// root when that is a different folder with tasks of its own. Stops at the
/// repository root, or else at `home`.
pub fn groups(cwd: &str, repo_root: Option<&str>, home: &str) -> Vec<TaskGroup> {
    if cwd.is_empty() {
        return Vec::new();
    }
    let start = standardized(cwd, home);
    let stop = repo_root.map(|r| standardized(r, home));
    let home = standardized(home, home);
    let mut groups = Vec::new();
    let mut dir = start.clone();
    loop {
        let tasks = tasks_in(&dir);
        if !tasks.is_empty() {
            groups.push(TaskGroup { root: dir, tasks });
            break;
        }
        let parent = parent_of(&dir);
        if Some(&dir) == stop.as_ref() || dir == home || parent == dir || parent.is_empty() {
            break;
        }
        dir = parent;
    }
    if let Some(stop) = stop {
        let first = groups.first().map(|g| g.root.as_str());
        if first != Some(stop.as_str()) && Path::new(&start).starts_with(&stop) {
            let tasks = tasks_in(&stop);
            if !tasks.is_empty() {
                groups.push(TaskGroup { root: stop, tasks });
            }
        }
    }
    groups
}

/// The folder at or above `cwd` holding `.git`, the repository root.
pub fn repo_root(cwd: &str) -> Option<String> {
    let mut dir = Path::new(cwd);
    loop {
        if dir.join(".git").exists() {
            return Some(dir.to_string_lossy().into_owned());
        }
        dir = dir.parent()?;
    }
}

/// Every task in one folder, grouped by tool.
pub fn tasks_in(dir: &str) -> Vec<ProjectTask> {
    let dir = Path::new(dir);
    let read = |name: &str| fs::read_to_string(dir.join(name)).ok();
    let mut tasks = Vec::new();
    if let Some(json) = read(PACKAGE_JSON) {
        let present: Vec<&str> = LOCKFILES.iter().map(|l| l.0).filter(|name| dir.join(name).exists()).collect();
        let manager = package_manager(&json, &present);
        tasks.extend(package_scripts(&json, manager));
    }
    if let Some(text) = MAKEFILES.iter().find_map(|n| read(n)) {
        tasks.extend(make_targets(&text));
    }
    if let Some(text) = JUSTFILES.iter().find_map(|n| read(n)) {
        tasks.extend(just_recipes(&text));
    }
    if let Some(toml) = read(CARGO_TOML) {
        tasks.extend(cargo_tasks(&toml));
    }
    if let Some(manifest) = read(PACKAGE_SWIFT) {
        tasks.extend(swift_tasks(&manifest));
    }
    tasks
}

/// The `packageManager` field wins, then the lockfile; npm otherwise.
pub fn package_manager(package_json: &str, lockfiles: &[&str]) -> &'static str {
    const MANAGERS: [&str; 4] = ["npm", "pnpm", "yarn", "bun"];
    if let Ok(Value::Object(object)) = serde_json::from_str::<Value>(package_json) {
        if let Some(field) = object.get("packageManager").and_then(Value::as_str) {
            let name = field.split('@').next().unwrap_or("");
            if let Some(m) = MANAGERS.iter().find(|m| **m == name) {
                return m;
            }
        }
    }
    for name in ["pnpm", "bun", "yarn", "npm"] {
        if lockfiles.iter().any(|file| LOCKFILES.iter().any(|(f, m)| f == file && *m == name)) {
            return name;
        }
    }
    "npm"
}

/// Scripts in file order.
pub fn package_scripts(json: &str, manager: &str) -> Vec<ProjectTask> {
    let Ok(Value::Object(object)) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    let Some(Value::Object(scripts)) = object.get("scripts") else { return Vec::new() };
    scripts
        .iter()
        .map(|(name, body)| {
            ProjectTask::new(
                manager,
                name,
                format!("{manager} run {}", shell_escape(name)),
                body.as_str().unwrap_or_default(),
            )
        })
        .collect()
}

/// Explicit targets at the start of a line; `## text` after the target is
/// its description. Skips special (`.PHONY`), pattern (`%`) and variable
/// (`$(…)`) targets and `:=` assignments.
pub fn make_targets(text: &str) -> Vec<ProjectTask> {
    let mut seen = std::collections::HashSet::new();
    let mut tasks = Vec::new();
    for line in text.split('\n').filter(|l| !l.is_empty()) {
        let Some(first) = line.chars().next() else { continue };
        if first.is_whitespace() || first == '#' {
            continue;
        }
        let Some(colon) = line.find(':') else { continue };
        if line[colon + 1..].starts_with('=') {
            continue;
        }
        let head = &line[..colon];
        if head.contains('=') {
            continue;
        }
        let description = line.find("##").map(|i| line[i + 2..].trim()).unwrap_or("");
        for name in head.split_whitespace() {
            if name.starts_with('.') || name.contains('%') || name.contains('$') || !seen.insert(name.to_string()) {
                continue;
            }
            tasks.push(ProjectTask::new("make", name, format!("make {}", shell_escape(name)), description));
        }
    }
    tasks
}

/// Public recipes; a `# comment` right above one is its description.
/// Skips `_private` recipes, `[private]` ones, settings and assignments.
pub fn just_recipes(text: &str) -> Vec<ProjectTask> {
    const KEYWORDS: [&str; 7] = ["set", "alias", "export", "import", "mod", "if", "else"];
    let mut tasks = Vec::new();
    let mut comment = String::new();
    let mut is_private = false;
    for line in text.split('\n') {
        let Some(first) = line.chars().next().filter(|c| !c.is_whitespace()) else {
            if line.trim().is_empty() {
                comment.clear();
            }
            continue;
        };
        if first == '#' {
            comment = line[1..].trim().to_string();
            continue;
        }
        if first == '[' {
            if line.contains("private") {
                is_private = true;
            }
            continue;
        }
        let recipe = just_recipe(line, &comment, is_private, &KEYWORDS);
        comment.clear();
        is_private = false;
        tasks.extend(recipe);
    }
    tasks
}

fn just_recipe(line: &str, comment: &str, is_private: bool, keywords: &[&str]) -> Option<ProjectTask> {
    let colon = line.find(':')?;
    if line[colon + 1..].starts_with('=') {
        return None;
    }
    let head = line[..colon].trim();
    if head.contains('=') && !head.contains(' ') {
        return None;
    }
    let mut parts = head.split(' ').filter(|p| !p.is_empty());
    let raw = parts.next()?;
    let name = raw.strip_prefix('@').unwrap_or(raw);
    let valid = !name.is_empty()
        && !name.starts_with('_')
        && !keywords.contains(&name)
        && !is_private
        && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-');
    if !valid {
        return None;
    }
    let params = parts.collect::<Vec<_>>().join(" ");
    let args = if params.is_empty() { String::new() } else { format!("args: {params}") };
    let detail = [comment, args.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · ");
    Some(ProjectTask::new("just", name, format!("just {name}"), detail))
}

pub fn cargo_tasks(toml: &str) -> Vec<ProjectTask> {
    let names: &[&str] = if toml.contains("[package]") {
        &["build", "test", "run", "check", "clippy"]
    } else {
        &["build", "test", "check", "clippy"]
    };
    names.iter().map(|n| ProjectTask::new("cargo", n, format!("cargo {n}"), "")).collect()
}

pub fn swift_tasks(manifest: &str) -> Vec<ProjectTask> {
    let runs = manifest.contains("executableTarget") || manifest.contains(".executable(");
    let names: &[&str] = if runs { &["build", "test", "run"] } else { &["build", "test"] };
    names.iter().map(|n| ProjectTask::new("swift", n, format!("swift {n}"), "")).collect()
}

/// `path` with `~` expanded, `.`, `..` and repeated or trailing slashes
/// removed (Foundation's `standardizingPath`, without symlink resolution).
pub fn standardized(path: &str, home: &str) -> String {
    let expanded = if path == "~" {
        home.to_string()
    } else if let Some(rest) = path.strip_prefix("~/") {
        format!("{}/{rest}", home.trim_end_matches('/'))
    } else {
        path.to_string()
    };
    if cfg!(windows) && expanded.contains('\\') {
        return standardized_windows(&expanded);
    }
    let absolute = expanded.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in expanded.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if absolute || parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    let result = if absolute { format!("/{joined}") } else { joined };
    if result.is_empty() {
        expanded
    } else {
        result
    }
}

/// The folder above `dir`; empty when it has none.
fn parent_of(dir: &str) -> String {
    match Path::new(dir).parent() {
        Some(parent) => parent.to_string_lossy().into_owned(),
        None => String::new(),
    }
}

/// [`standardized`] for a Windows path: components cleaned with native
/// separators.
fn standardized_windows(path: &str) -> String {
    use std::path::{Component, PathBuf};
    let mut out = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if matches!(out.components().next_back(), Some(Component::Normal(_))) => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out.to_string_lossy().into_owned()
}

/// Single quotes only when the text has a shell
/// special character.
pub fn shell_escape(text: &str) -> String {
    const SPECIAL: &str = " '\"\\$`!#&|;(){}[]<>*?~\t\n";
    if text.chars().any(|c| SPECIAL.contains(c)) {
        format!("'{}'", text.replace('\'', "'\\''"))
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-tasks-{}", boo_plugin::Id::new()));
        fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn names(tasks: &[ProjectTask]) -> Vec<&str> {
        tasks.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn package_scripts_keep_file_order() {
        let json = r#"{"name":"x","scripts":{"dev":"vite","build":"vite build","a b":"echo"}}"#;
        let tasks = package_scripts(json, "pnpm");
        assert_eq!(names(&tasks), vec!["dev", "build", "a b"]);
        assert_eq!(tasks[0].command, "pnpm run dev");
        assert_eq!(tasks[0].detail, "vite");
        assert_eq!(tasks[2].command, "pnpm run 'a b'");
        assert!(package_scripts("{}", "npm").is_empty());
        assert!(package_scripts("not json", "npm").is_empty());
    }

    #[test]
    fn package_manager_field_then_lockfile() {
        assert_eq!(package_manager(r#"{"packageManager":"yarn@4.1.0"}"#, &["pnpm-lock.yaml"]), "yarn");
        assert_eq!(package_manager(r#"{"packageManager":"deno@1"}"#, &["bun.lock"]), "bun");
        assert_eq!(package_manager("{}", &["package-lock.json", "pnpm-lock.yaml"]), "pnpm");
        assert_eq!(package_manager("{}", &["yarn.lock", "bun.lockb"]), "bun");
        assert_eq!(package_manager("{}", &[]), "npm");
    }

    #[test]
    fn make_targets_skip_special_and_assignments() {
        let text = "\
CC := clang
VAR = 1
.PHONY: build test
build: deps ## Build the app
\t$(CC) main.c
test lint: build
%.o: %.c
$(OUT): x
# comment: no
build: again
";
        let tasks = make_targets(text);
        assert_eq!(names(&tasks), vec!["build", "test", "lint"]);
        assert_eq!(tasks[0].detail, "Build the app");
        assert_eq!(tasks[0].command, "make build");
    }

    #[test]
    fn just_recipes_with_comments_and_private() {
        let text = "\
set shell := [\"bash\", \"-c\"]
version := \"1\"

# Build everything
build:
    cargo build

# stale comment

test filter='':
    cargo test {{filter}}
[private]
hidden:
_helper:
@deploy env: build
alias b := build
";
        let tasks = just_recipes(text);
        assert_eq!(names(&tasks), vec!["build", "test", "deploy"]);
        assert_eq!(tasks[0].detail, "Build everything");
        assert_eq!(tasks[1].detail, "args: filter=''");
        assert_eq!(tasks[2].command, "just deploy");
        assert_eq!(tasks[2].detail, "args: env");
    }

    #[test]
    fn cargo_and_swift_commands() {
        assert_eq!(names(&cargo_tasks("[package]\nname=\"x\"")), vec!["build", "test", "run", "check", "clippy"]);
        assert_eq!(names(&cargo_tasks("[workspace]")), vec!["build", "test", "check", "clippy"]);
        assert_eq!(cargo_tasks("")[0].command, "cargo build");
        assert_eq!(names(&swift_tasks(".executableTarget(name: \"x\")")), vec!["build", "test", "run"]);
        assert_eq!(names(&swift_tasks(".library(name: \"x\")")), vec!["build", "test"]);
    }

    #[test]
    fn escape_matches_swift() {
        assert_eq!(shell_escape("build"), "build");
        assert_eq!(shell_escape("test:unit"), "test:unit");
        assert_eq!(shell_escape("a b"), "'a b'");
        assert_eq!(shell_escape("it's"), "'it'\\''s'");
    }

    #[test]
    fn standardizes_paths() {
        assert_eq!(standardized("~/x/./y/../z/", "/home/u"), "/home/u/x/z");
        assert_eq!(standardized("/a//b", "/h"), "/a/b");
        assert_eq!(standardized("/", "/h"), "/");
    }

    #[test]
    fn tasks_in_folder_in_tool_order() {
        let dir = temp_dir();
        fs::write(dir.join("package.json"), r#"{"scripts":{"dev":"x"}}"#).unwrap();
        fs::write(dir.join("pnpm-lock.yaml"), "").unwrap();
        fs::write(dir.join("Makefile"), "all:\n").unwrap();
        fs::write(dir.join("justfile"), "fmt:\n").unwrap();
        fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
        fs::write(dir.join("Package.swift"), "").unwrap();
        let tools: Vec<String> = tasks_in(dir.to_str().unwrap()).into_iter().map(|t| t.tool).collect();
        assert_eq!(tools.first().map(String::as_str), Some("pnpm"));
        let order: Vec<&str> = tools.iter().map(String::as_str).collect();
        let pos = |tool: &str| order.iter().position(|t| *t == tool).unwrap();
        assert!(pos("pnpm") < pos("make") && pos("make") < pos("just"));
        assert!(pos("just") < pos("cargo") && pos("cargo") < pos("swift"));
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn groups_walk_up_and_add_repo_root() {
        let root = temp_dir();
        let home = root.to_str().unwrap().to_string();
        let repo = root.join("repo");
        let pkg = repo.join("packages").join("web");
        let src = pkg.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::write(repo.join("Makefile"), "build:\n").unwrap();
        fs::write(pkg.join("package.json"), r#"{"scripts":{"dev":"vite"}}"#).unwrap();

        let src_str = src.to_str().unwrap();
        let repo_str = repo_root(src_str).unwrap();
        assert_eq!(repo_str, repo.to_str().unwrap());
        let found = groups(src_str, Some(&repo_str), &home);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].root, pkg.to_str().unwrap());
        assert_eq!(found[1].root, repo_str);

        let at_root = groups(&repo_str, Some(&repo_str), &home);
        assert_eq!(at_root.len(), 1, "the repo root is not listed twice");

        let outside = root.join("plain");
        fs::create_dir_all(&outside).unwrap();
        assert!(groups(outside.to_str().unwrap(), None, &home).is_empty(), "stops at home");
        assert!(groups("", None, &home).is_empty());
        fs::remove_dir_all(root).ok();
    }
}
