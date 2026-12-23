//! Writes crew and agent files back, for the editors in the Agents plugin.
//!
//! The files stay the truth and stay the user's: Save rewrites only the
//! frontmatter keys whose value changed, where they stand, and keeps every
//! other line (comments, `tools:`, keys of other harnesses) and the body
//! as they are. A save with no changes leaves the file byte for byte.

use super::super::AgentKind;
use super::{agent_def, crew_def, read, split, stem, AgentDef, CrewDef, Scope, AGENT_DIRS, CREW_DIR};
use std::path::{Path, PathBuf};

/// Save refuses when the file changed on disk since the editor read it.
pub const CHANGED_ON_DISK: &str = "The file changed outside Boo since it was opened. Reload it first.";

/// A frontmatter value to write.
#[derive(Debug, Clone, PartialEq)]
pub enum FrontValue {
    Text(String),
    List(Vec<String>),
}

/// A file as an editor read it. Save checks that the disk still holds
/// `text`, and moves the file when `name` changes and the file is named
/// after it.
#[derive(Debug, Clone, PartialEq)]
pub struct Opened {
    pub path: PathBuf,
    /// The name the file had when read (its `name:` or its file name).
    pub name: String,
    pub text: String,
}

impl Opened {
    pub fn read(path: &Path, name: &str) -> Result<Opened, String> {
        let text = std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(Opened { path: path.to_path_buf(), name: name.to_string(), text })
    }
}

/// The agent file at `path`, read on its own (a shadowed file too), with
/// the file it was read from.
pub fn read_agent(path: &Path, scope: Scope) -> Result<(AgentDef, Opened), String> {
    let (front, body) = read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let agent = agent_def(path, scope, &front, body);
    let opened = Opened::read(path, &agent.name)?;
    Ok((agent, opened))
}

/// The crew file at `path`, read on its own, with the file it was read from.
pub fn read_crew(path: &Path, scope: Scope) -> Result<(CrewDef, Opened), String> {
    let (front, body) = read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let crew = crew_def(path, scope, &front, body).map_err(|error| format!("{}: {error}", path.display()))?;
    let opened = Opened::read(path, &crew.name)?;
    Ok((crew, opened))
}

/// Whether `name` may name a new crew or agent file: lowercase letters,
/// digits and `-`, as a file name and as a `--owner`.
pub fn check_name(name: &str) -> Result<(), String> {
    let fine = !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if fine {
        Ok(())
    } else {
        Err(format!("\"{name}\" is not a valid name: use lowercase letters, digits and -"))
    }
}

/// The harness that owns `path` when it sits in another tool's agent folder
/// (`.claude/agents`, `.opencode/...`, `~/.config/opencode/...`). Boo edits
/// such files in place but never renames or deletes them.
pub fn owner(path: &Path) -> Option<AgentKind> {
    let dir = path.parent()?;
    let tool = dir.parent()?.file_name()?.to_str()?;
    match tool {
        ".claude" => Some(AgentKind::ClaudeCode),
        ".opencode" | "opencode" => Some(AgentKind::OpenCode),
        ".github" | ".copilot" => Some(AgentKind::Copilot),
        _ => None,
    }
}

/// The name of the [`owner`] of `path`.
pub fn shared_with(path: &Path) -> Option<&'static str> {
    owner(path).map(AgentKind::display_name)
}

/// The folder new crew files of `scope` go in: `.boo/crews` in `root`, or
/// `crews` in `boo_dir` (`~/.boo`).
pub fn crew_dir(scope: Scope, root: &Path, boo_dir: Option<&Path>) -> Option<PathBuf> {
    match scope {
        Scope::Project => Some(root.join(CREW_DIR)),
        Scope::Global => boo_dir.map(|boo| boo.join("crews")),
    }
}

/// The folder new agent files of `scope` go in: `.boo/agents` in `root`, or
/// `agents` in `boo_dir` (`~/.boo`).
pub fn agent_dir(scope: Scope, root: &Path, boo_dir: Option<&Path>) -> Option<PathBuf> {
    match scope {
        Scope::Project => Some(root.join(AGENT_DIRS[0])),
        Scope::Global => boo_dir.map(|boo| boo.join("agents")),
    }
}

impl CrewDef {
    /// The file text for this crew: the `opened` file with the changed keys
    /// rewritten, else a new file.
    pub fn to_file(&self, opened: Option<&Opened>) -> String {
        let before = opened.and_then(|opened| {
            let (front, body) = split(&opened.text).ok()?;
            crew_def(&opened.path, self.scope, &front, body).ok()
        });
        let mut edits = Edits::new(before.is_none());
        let was = before.as_ref();
        edits.text("name", &self.name, was.map(|crew| crew.name.as_str()));
        edits.text("description", &self.description, was.map(|crew| crew.description.as_str()));
        edits.text("lead", &self.lead, was.map(|crew| crew.lead.as_str()));
        edits.list("members", &self.members, was.map(|crew| crew.members.as_slice()));
        let max = self.max_members.map(|max| max.to_string()).unwrap_or_default();
        let max_was = was.map(|crew| crew.max_members.map(|max| max.to_string()).unwrap_or_default());
        edits.text("max_members", &max, max_was.as_deref());
        edits.apply(opened, &self.body, was.map(|crew| crew.body.as_str()))
    }

    /// Writes the crew: to `path` when new, else over the `opened` file
    /// (moved when the name changed). Returns where it went.
    pub fn save(&self, opened: Option<&Opened>) -> Result<PathBuf, String> {
        save(&self.name, &self.path, opened, || self.to_file(opened))
    }
}

impl AgentDef {
    /// The file text for this agent: the `opened` file with the changed keys
    /// rewritten, else a new file.
    pub fn to_file(&self, opened: Option<&Opened>) -> String {
        let before = opened.and_then(|opened| {
            let (front, body) = split(&opened.text).ok()?;
            Some(agent_def(&opened.path, self.scope, &front, body))
        });
        let mut edits = Edits::new(before.is_none());
        let was = before.as_ref();
        edits.text("name", &self.name, was.map(|agent| agent.name.as_str()));
        edits.text("description", &self.description, was.map(|agent| agent.description.as_str()));
        let model = self.model.as_deref().unwrap_or_default();
        edits.text("model", model, was.map(|agent| agent.model.as_deref().unwrap_or_default()));
        let harness = self.agent.as_deref().unwrap_or_default();
        edits.text("boo.agent", harness, was.map(|agent| agent.agent.as_deref().unwrap_or_default()));
        edits.list("boo.writes", &self.writes, was.map(|agent| agent.writes.as_slice()));
        edits.apply(opened, &self.body, was.map(|agent| agent.body.as_str()))
    }

    /// Writes the agent: to `path` when new, else over the `opened` file
    /// (moved when the name changed, unless another tool owns the folder).
    /// Returns where it went.
    pub fn save(&self, opened: Option<&Opened>) -> Result<PathBuf, String> {
        save(&self.name, &self.path, opened, || self.to_file(opened))
    }
}

/// The crews that name agent `old`, with `new` in its place: each crew file
/// patched where it stands. Returns the files it changed.
pub fn rename_member(crews: &[CrewDef], old: &str, new: &str) -> Result<Vec<PathBuf>, String> {
    let mut changed = Vec::new();
    for crew in crews.iter().filter(|crew| crew.roster().any(|name| name == old)) {
        let opened = Opened::read(&crew.path, &crew.name)?;
        let swap = |name: &String| if name == old { new.to_string() } else { name.clone() };
        let renamed =
            CrewDef { lead: swap(&crew.lead), members: crew.members.iter().map(swap).collect(), ..crew.clone() };
        write_file(&crew.path, &renamed.to_file(Some(&opened)))?;
        changed.push(crew.path.clone());
    }
    Ok(changed)
}

fn save(name: &str, path: &Path, opened: Option<&Opened>, render: impl FnOnce() -> String) -> Result<PathBuf, String> {
    let target = match opened {
        None => {
            check_name(name)?;
            path.to_path_buf()
        }
        Some(opened) if opened.name == name => opened.path.clone(),
        Some(opened) => {
            check_name(name)?;
            // A file named after its old name follows the new one; one with
            // its own file name, or another tool's, keeps its path.
            if stem(&opened.path) == opened.name && shared_with(&opened.path).is_none() {
                opened.path.with_file_name(format!("{name}.md"))
            } else {
                opened.path.clone()
            }
        }
    };
    if let Some(opened) = opened {
        let now =
            std::fs::read_to_string(&opened.path).map_err(|error| format!("{}: {error}", opened.path.display()))?;
        if now != opened.text {
            return Err(CHANGED_ON_DISK.into());
        }
    }
    if opened.is_none_or(|opened| opened.path != target) && target.exists() {
        return Err(format!("{} already exists", target.display()));
    }
    write_file(&target, &render())?;
    if let Some(opened) = opened.filter(|opened| opened.path != target) {
        std::fs::remove_file(&opened.path).map_err(|error| format!("{}: {error}", opened.path.display()))?;
    }
    Ok(target)
}

/// Writes through a temp file beside `path`, so a reader never sees half a
/// file. The temp file ends in `.tmp`, which the catalog skips.
fn write_file(path: &Path, text: &str) -> Result<(), String> {
    let fail = |error: std::io::Error| format!("{}: {error}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    let temp = path.with_extension("md.tmp");
    std::fs::write(&temp, text).map_err(fail)?;
    std::fs::rename(&temp, path).map_err(fail)
}

/// The keys to rewrite: only those whose value changed, or every non-empty
/// one for a new file.
struct Edits {
    new: bool,
    keys: Vec<(&'static str, Option<FrontValue>)>,
}

impl Edits {
    fn new(new: bool) -> Edits {
        Edits { new, keys: Vec::new() }
    }

    fn text(&mut self, key: &'static str, value: &str, was: Option<&str>) {
        let value = value.trim();
        if self.new || was != Some(value) {
            self.keys.push((key, (!value.is_empty()).then(|| FrontValue::Text(value.to_string()))));
        }
    }

    fn list(&mut self, key: &'static str, value: &[String], was: Option<&[String]>) {
        if self.new || was != Some(value) {
            self.keys.push((key, (!value.is_empty()).then(|| FrontValue::List(value.to_vec()))));
        }
    }

    fn apply(self, opened: Option<&Opened>, body: &str, body_was: Option<&str>) -> String {
        let text = opened.map_or("---\n---\n", |opened| opened.text.as_str());
        let body_changed = self.new || body_was != Some(body.trim());
        if self.keys.is_empty() && !body_changed {
            return text.to_string();
        }
        let text = patch_front(text, &self.keys);
        if body_changed {
            set_body(&text, body)
        } else {
            text
        }
    }
}

/// `text` with each frontmatter key in `edits` set (`None` drops it). A key
/// in a nested block is `block.key` (`boo.agent`). A changed key is
/// rewritten where it stands, a new one added at the end of its block;
/// every other line stays as it is.
pub fn patch_front(text: &str, edits: &[(&str, Option<FrontValue>)]) -> String {
    let (bom, text) = match text.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", text),
    };
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if lines.first().map(|line| line.trim_end()) != Some("---") {
        lines.splice(0..0, ["---".to_string(), "---".to_string()]);
    }
    if closing(&lines).is_none() {
        lines.push("---".to_string());
    }
    for (key, value) in edits {
        set_key(&mut lines, key, value.as_ref());
    }
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = format!("{bom}{}", lines.join(newline));
    if text.ends_with('\n') || text.is_empty() {
        out.push_str(newline);
    }
    out
}

/// `text` with its body (the text after the frontmatter) set to `body`.
fn set_body(text: &str, body: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let end = closing(&lines).map_or(lines.len(), |close| close + 1);
    let mut out = lines[..end].join(newline);
    out.push_str(newline);
    let body = body.trim();
    if !body.is_empty() {
        out.push_str(&body.lines().collect::<Vec<_>>().join(newline));
        out.push_str(newline);
    }
    out
}

/// The index of the frontmatter's closing `---`.
fn closing(lines: &[String]) -> Option<usize> {
    lines.iter().skip(1).position(|line| line.trim_end() == "---").map(|at| at + 1)
}

fn set_key(lines: &mut Vec<String>, key: &str, value: Option<&FrontValue>) {
    let Some(close) = closing(lines) else { return };
    let Some((block, name)) = key.split_once('.') else {
        match find_key(lines, 1, close, false, key) {
            Some(at) => replace(lines, at, close, key, value),
            None => {
                if let Some(value) = value {
                    // Before a nested block such as `boo:`, so Boo's own
                    // keys stay last.
                    let at = find_key(lines, 1, close, false, "boo").unwrap_or(close);
                    lines.splice(at..at, render(key, value, 0, false));
                }
            }
        }
        return;
    };
    let Some(header) = find_key(lines, 1, close, false, block) else {
        if let Some(value) = value {
            let mut added = vec![format!("{block}:")];
            added.extend(render(name, value, 2, false));
            lines.splice(close..close, added);
        }
        return;
    };
    let end = span_end(lines, header, close, 0);
    let indent = lines[header + 1..end].iter().find(|line| !line.trim().is_empty()).map_or(2, |line| indent_of(line));
    match find_key(lines, header + 1, end, true, name) {
        Some(at) => {
            replace(lines, at, end, name, value);
            let end = span_end(lines, header, closing(lines).unwrap_or(lines.len()), 0);
            if end == header + 1 {
                // The block lost its last key.
                lines.remove(header);
            }
        }
        None => {
            if let Some(value) = value {
                lines.splice(end..end, render(name, value, indent, false));
            }
        }
    }
}

/// Replaces the key at line `at` (and its continuation lines) with `value`.
fn replace(lines: &mut Vec<String>, at: usize, limit: usize, name: &str, value: Option<&FrontValue>) {
    let indent = indent_of(&lines[at]);
    let end = span_end(lines, at, limit, indent);
    let block_list = lines[at + 1..end].iter().any(|line| line.trim_start().starts_with("- "));
    let new = value.map(|value| render(name, value, indent, block_list)).unwrap_or_default();
    lines.splice(at..end, new);
}

/// The line of key `name` in `lines[start..end]`: at the top level, or
/// indented inside a block when `nested`.
fn find_key(lines: &[String], start: usize, end: usize, nested: bool, name: &str) -> Option<usize> {
    (start..end).find(|&at| {
        let line = &lines[at];
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.starts_with("- ") || (indent_of(line) > 0) != nested {
            return false;
        }
        trimmed.split_once(':').is_some_and(|(key, _)| key.trim() == name)
    })
}

/// The end of the key at line `at`: past the lines that belong to it (more
/// indented ones, `- item` lines), not past trailing blank lines.
fn span_end(lines: &[String], at: usize, limit: usize, indent: usize) -> usize {
    let mut end = at + 1;
    for (index, line) in lines.iter().enumerate().take(limit).skip(at + 1) {
        if line.trim().is_empty() {
            continue;
        }
        let item = line.trim_start().starts_with("- ") && indent_of(line) >= indent;
        if indent_of(line) > indent || item {
            end = index + 1;
        } else {
            break;
        }
    }
    end
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn render(name: &str, value: &FrontValue, indent: usize, block_list: bool) -> Vec<String> {
    let pad = " ".repeat(indent);
    match value {
        FrontValue::Text(text) if text.contains('\n') => {
            let mut lines = vec![format!("{pad}{name}: |")];
            lines.extend(text.lines().map(|line| {
                if line.trim().is_empty() {
                    String::new()
                } else {
                    format!("{pad}  {line}")
                }
            }));
            lines
        }
        FrontValue::Text(text) => vec![format!("{pad}{name}: {}", scalar(text))],
        FrontValue::List(items) if block_list => {
            let mut lines = vec![format!("{pad}{name}:")];
            lines.extend(items.iter().map(|item| format!("{pad}  - {}", scalar(item))));
            lines
        }
        FrontValue::List(items) => {
            let items: Vec<String> = items.iter().map(|item| scalar(item)).collect();
            vec![format!("{pad}{name}: [{}]", items.join(", "))]
        }
    }
}

/// `text` as a YAML scalar, quoted when plain YAML would read it as
/// something else.
fn scalar(text: &str) -> String {
    let special = text.is_empty()
        || text != text.trim()
        || text.starts_with(|c: char| "-?:,[]{}#&*!|>'\"%@`".contains(c))
        || text.contains(": ")
        || text.contains(" #")
        || text.ends_with(':')
        || matches!(text.to_ascii_lowercase().as_str(), "true" | "false" | "yes" | "no" | "null" | "~");
    if !special {
        text.to_string()
    } else if text.contains('"') && !text.contains('\'') {
        format!("'{text}'")
    } else {
        format!("\"{text}\"")
    }
}

#[cfg(test)]
#[path = "catalog_write_tests.rs"]
mod tests;
