//! Crew and agent files: the crews a user defined once, and the agent roles
//! their members play.
//!
//! Crews live in `.boo/crews/*.md` in the project and in `~/.boo/crews/*.md`;
//! the project wins on a name clash. Agent files are looked up in
//! the project ([`AGENT_DIRS`]), then in `~/.boo/agents` and the home folders
//! of the other tools ([`global_agent_dirs`]); the first file with a name wins
//! and the ones it hides are listed in [`Catalog::shadowed`].
//!
//! Every file is markdown with a frontmatter block. Agent files keep the
//! Claude Code subagent format; Boo's own fields sit in a `boo:` block that
//! other tools ignore:
//!
//! ```text
//! ---
//! name: developer
//! description: Builds the feature.
//! model: sonnet
//! boo:
//!   agent: claude
//!   writes: [src/**]
//! ---
//! The role prompt.
//! ```
//!
//! A broken file is data, not an error: it is listed in [`Catalog::problems`].

use super::AgentKind;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::{Path, PathBuf};

/// How a lead runs its board; `{max}` is the member limit.
const LEAD_PROTOCOL: &str = "## How the crew works

You plan and decide; the members do the work. Split the goal into cards on your board. A card has one owner (a member above), two to four acceptance criteria, and the cards it needs first. Prefer cards that can run at the same time. Add them with the owner's flags from the list above:

    boo card add \"Spec the filter\" --owner designer --criteria \"...\"
    boo card add \"Build the filter\" --owner developer --after 1 --criteria \"...\"
    boo card add \"Review the filter\" --owner reviewer --after 2 --accept

Boo starts a member for each ready card, at most {max} at a time, and hands later cards of the same owner to the same member. Each member reads its own agent file.

End your turn with one status line. Boo wakes you when a card is blocked, asks a question or waits for review (`--accept`), and once when the board is done. Do not poll and do not read a working member's tab.

- A question: answer with `boo send <handle> \"...\"`, or reopen the card with the answer as its note: `boo card reopen <n> \"use cursors\"`.
- A blocked card: fix the cause or add a card for it, then reopen it.
- A card in review: `boo card done <n>`, or reopen it naming the criterion that fails.
- `boo card show <n>` prints a card's full report; `boo card` lists the board.

When every card is done, Boo closes the members. End with a short summary for the user: cards done, what is left, which files changed. Do not commit; git stays with the user.";

/// The project folders searched for agent files, in order.
pub const AGENT_DIRS: &[&str] =
    &[".boo/agents", ".claude/agents", ".opencode/agents", ".opencode/agent", ".github/agents"];
/// The folders in the home folder where other tools keep the user's agent
/// files, searched after `~/.boo/agents`, in order.
const HOME_AGENT_DIRS: &[&str] =
    &[".claude/agents", ".config/opencode/agents", ".config/opencode/agent", ".copilot/agents"];
/// The project folder for crew files.
pub const CREW_DIR: &str = ".boo/crews";
/// Files that mark a project's root.
const PROJECT_MARKERS: [&str; 4] = [".git", ".claude", "AGENTS.md", "CLAUDE.md"];
/// How many parents the root search climbs.
const ROOT_DEPTH: usize = 20;

/// The project folder of `folder`: the nearest folder up with a marker like
/// `.git`, else `folder` itself. Crews are read, and started, there.
pub fn project_root(folder: &str) -> String {
    let mut dir = Path::new(folder);
    for _ in 0..ROOT_DEPTH {
        if PROJECT_MARKERS.iter().any(|marker| dir.join(marker).exists()) {
            return dir.to_string_lossy().into_owned();
        }
        let Some(parent) = dir.parent() else { break };
        dir = parent;
    }
    folder.to_string()
}

/// The folders with the agent files every project sees: `boo_dir` (`~/.boo`),
/// then those of the other tools in the home folder, its parent.
pub fn global_agent_dirs(boo_dir: &Path) -> Vec<PathBuf> {
    let home = boo_dir.parent().into_iter();
    let shared = home.flat_map(|home| HOME_AGENT_DIRS.iter().map(move |dir| home.join(dir)));
    std::iter::once(boo_dir.join("agents")).chain(shared).collect()
}

/// Where a file was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// A crew file.
#[derive(Debug, Clone, PartialEq)]
pub struct CrewDef {
    pub name: String,
    pub description: String,
    /// The lead's agent name.
    pub lead: String,
    /// The members' agent names, without the lead.
    pub members: Vec<String>,
    pub max_members: Option<u32>,
    /// The text after the frontmatter: house rules for the lead.
    pub body: String,
    pub path: PathBuf,
    pub scope: Scope,
}

impl CrewDef {
    /// The lead, then the members.
    pub fn roster(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.lead).chain(&self.members)
    }

    /// How many members run at once: `max_members`, else the board's default.
    pub fn max_members(&self) -> usize {
        self.max_members.map_or(super::board::Board::DEFAULT_MAX_MEMBERS, |max| max as usize)
    }
}

/// An agent file: one role.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentDef {
    pub name: String,
    pub description: String,
    /// `boo.agent`: the harness that runs this role, as written.
    pub agent: Option<String>,
    pub model: Option<String>,
    /// `boo.writes`: the files this role may edit.
    pub writes: Vec<String>,
    /// The role prompt.
    pub body: String,
    pub path: PathBuf,
    pub scope: Scope,
}

impl AgentDef {
    /// The harness that runs this role; None: the lead's. A file in another
    /// tool's folder that names a model runs on that tool: no other one knows
    /// the model.
    pub fn harness(&self) -> Option<&str> {
        let tool = || self.run_model().and(owner(&self.path)).map(AgentKind::ipc_name);
        self.agent.as_deref().or_else(tool)
    }

    /// The model to start this role with. Claude Code's `inherit` means the
    /// default, not a model.
    pub fn run_model(&self) -> Option<&str> {
        self.model.as_deref().filter(|model| *model != "inherit")
    }
}

/// A file hidden by another one with the same name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shadow {
    /// `crew` or `agent`.
    pub kind: &'static str,
    pub name: String,
    pub hidden: PathBuf,
    pub by: PathBuf,
}

/// Every crew and agent file one folder sees.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Catalog {
    pub crews: Vec<CrewDef>,
    pub agents: Vec<AgentDef>,
    pub shadowed: Vec<Shadow>,
    /// Files that could not be read: the path and why.
    pub problems: Vec<(PathBuf, String)>,
}

impl Catalog {
    /// The catalog for `folder`, with `boo_dir` (`~/.boo`) for the global files,
    /// also those of the other tools beside it ([`global_agent_dirs`]).
    pub fn load(folder: &Path, boo_dir: Option<&Path>) -> Catalog {
        let mut catalog = Catalog::default();
        let mut crew_dirs = vec![(folder.join(CREW_DIR), Scope::Project)];
        let mut agent_dirs: Vec<(PathBuf, Scope)> =
            AGENT_DIRS.iter().map(|dir| (folder.join(dir), Scope::Project)).collect();
        if let Some(boo) = boo_dir {
            let crews = boo.join("crews");
            let agents = global_agent_dirs(boo);
            // The home folder as the project: its files are the global ones,
            // and must not hide themselves.
            crew_dirs.retain(|(dir, _)| *dir != crews);
            agent_dirs.retain(|(dir, _)| !agents.contains(dir));
            crew_dirs.push((crews, Scope::Global));
            agent_dirs.extend(agents.into_iter().map(|dir| (dir, Scope::Global)));
        }
        for (dir, scope) in crew_dirs {
            for path in markdown_files(&dir) {
                match read(&path).and_then(|(front, body)| crew_def(&path, scope, &front, body)) {
                    Ok(crew) => catalog.add_crew(crew),
                    Err(error) => catalog.problems.push((path, error)),
                }
            }
        }
        for (dir, scope) in agent_dirs {
            for path in markdown_files(&dir) {
                match read(&path).map(|(front, body)| agent_def(&path, scope, &front, body)) {
                    Ok(agent) => catalog.add_agent(agent),
                    Err(error) => catalog.problems.push((path, error)),
                }
            }
        }
        catalog.crews.sort_by(|a, b| a.name.cmp(&b.name));
        catalog
    }

    fn add_crew(&mut self, crew: CrewDef) {
        match self.crews.iter().find(|known| known.name == crew.name) {
            Some(known) => {
                self.shadowed.push(Shadow { kind: "crew", name: crew.name, hidden: crew.path, by: known.path.clone() })
            }
            None => self.crews.push(crew),
        }
    }

    fn add_agent(&mut self, agent: AgentDef) {
        match self.agents.iter().find(|known| known.name == agent.name) {
            Some(known) => self.shadowed.push(Shadow {
                kind: "agent",
                name: agent.name,
                hidden: agent.path,
                by: known.path.clone(),
            }),
            None => self.agents.push(agent),
        }
    }

    pub fn crew(&self, name: &str) -> Option<&CrewDef> {
        self.crews.iter().find(|crew| crew.name == name)
    }

    pub fn agent(&self, name: &str) -> Option<&AgentDef> {
        self.agents.iter().find(|agent| agent.name == name)
    }

    /// The agent file of `crew`'s lead.
    pub fn lead(&self, crew: &CrewDef) -> Result<&AgentDef, String> {
        self.agent(&crew.lead).ok_or_else(|| {
            format!(
                "crew {}: the lead {} has no agent file (add {}/{}.md)",
                crew.name, crew.lead, AGENT_DIRS[0], crew.lead
            )
        })
    }

    /// The lead and members of `crew` that have no agent file.
    pub fn missing(&self, crew: &CrewDef) -> Vec<String> {
        crew.roster().filter(|name| self.agent(name).is_none()).cloned().collect()
    }

    /// The first prompt of `crew`'s lead, the same for every harness: the
    /// lead's role, the crew's rules, the members, how the board works and
    /// the goal. An error when the lead has no agent file.
    pub fn lead_prompt(&self, crew: &CrewDef, max_members: usize, goal: Option<&str>) -> Result<String, String> {
        let lead = self.lead(crew)?;
        let mut text = format!("You lead the crew {} in Boo, a terminal app for coding agents.", crew.name);
        if !crew.description.is_empty() {
            let _ = write!(text, " {}", one_line(&crew.description));
        }
        if !lead.body.trim().is_empty() {
            let _ = write!(text, "\n\n## Your role ({})\n\n{}", lead.name, lead.body.trim());
        }
        if !crew.body.trim().is_empty() {
            let _ = write!(text, "\n\n## The crew\n\n{}", crew.body.trim());
        }
        text.push_str("\n\n## Members\n");
        for name in &crew.members {
            let _ = match self.agent(name) {
                Some(member) => {
                    // Boo starts a member with the harness and model of its
                    // file, so the card needs only the owner.
                    let runs: Vec<&str> = member.harness().into_iter().chain(member.run_model()).collect();
                    let runs = if runs.is_empty() { String::new() } else { format!(" Runs on {}.", runs.join(", ")) };
                    let about = if member.description.is_empty() {
                        "no description".to_string()
                    } else {
                        one_line(&member.description)
                    };
                    write!(text, "\n- {name}: {about}{runs} Cards: `--owner {name}`.")
                }
                None => write!(text, "\n- {name}: has no agent file yet; give it no cards."),
            };
        }
        let _ = write!(text, "\n\n{}", LEAD_PROTOCOL.replace("{max}", &max_members.to_string()));
        match goal.map(str::trim).filter(|goal| !goal.is_empty()) {
            Some(goal) => {
                let _ = write!(text, "\n\n## Goal\n\n{goal}");
            }
            None => text.push_str("\n\n## Goal\n\nAsk the user for the goal, then plan it."),
        }
        Ok(text)
    }

    /// The `crews` socket reply.
    pub fn to_json(&self) -> Value {
        let crews: Vec<Value> = self
            .crews
            .iter()
            .map(|crew| {
                json!({
                    "name": crew.name,
                    "description": crew.description,
                    "lead": crew.lead,
                    "members": crew.members,
                    "max_members": crew.max_members,
                    "path": crew.path.to_string_lossy(),
                    "scope": crew.scope.label(),
                    "missing": self.missing(crew),
                })
            })
            .collect();
        let agents: Vec<Value> = self
            .agents
            .iter()
            .map(|agent| {
                json!({
                    "name": agent.name,
                    "description": agent.description,
                    "agent": agent.agent,
                    "model": agent.model,
                    "writes": agent.writes,
                    "path": agent.path.to_string_lossy(),
                    "scope": agent.scope.label(),
                })
            })
            .collect();
        let shadowed: Vec<Value> = self
            .shadowed
            .iter()
            .map(|shadow| {
                json!({
                    "kind": shadow.kind,
                    "name": shadow.name,
                    "hidden": shadow.hidden.to_string_lossy(),
                    "by": shadow.by.to_string_lossy(),
                })
            })
            .collect();
        let problems: Vec<Value> =
            self.problems.iter().map(|(path, error)| json!({"path": path.to_string_lossy(), "error": error})).collect();
        json!({"crews": crews, "agents": agents, "shadowed": shadowed, "problems": problems})
    }
}

/// The `.md` files of `dir` but a readme, by name; none when it does not exist.
fn markdown_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "md") && path.is_file())
        .filter(|path| !stem(path).eq_ignore_ascii_case("readme"))
        .collect();
    files.sort();
    files
}

fn read(path: &Path) -> Result<(Front, String), String> {
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    split(&text)
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default()
}

fn crew_def(path: &Path, scope: Scope, front: &Front, body: String) -> Result<CrewDef, String> {
    let lead = front.text("lead").ok_or("no lead: name the lead's agent")?;
    let mut members = front.list("members");
    members.retain(|member| *member != lead);
    let max_members = match front.text("max_members") {
        Some(raw) => Some(raw.parse().map_err(|_| format!("max_members is not a number: {raw}"))?),
        None => None,
    };
    Ok(CrewDef {
        name: front.text("name").unwrap_or_else(|| stem(path)),
        description: front.text("description").unwrap_or_default(),
        lead,
        members,
        max_members,
        body,
        path: path.to_path_buf(),
        scope,
    })
}

/// The name of the agent file at `path`: its `name`, else the file name. A
/// Copilot file (`x.agent.md`) may have a title for a name, which is no use as
/// a card's `--owner`; the file name is.
fn agent_name(path: &Path, front: &Front) -> String {
    let name = front.text("name");
    if owner(path) != Some(AgentKind::Copilot) {
        return name.unwrap_or_else(|| stem(path));
    }
    name.filter(|name| !name.contains(char::is_whitespace)).unwrap_or_else(|| {
        let stem = stem(path);
        stem.strip_suffix(".agent").map(str::to_string).unwrap_or(stem)
    })
}

fn agent_def(path: &Path, scope: Scope, front: &Front, body: String) -> AgentDef {
    AgentDef {
        name: agent_name(path, front),
        description: front.text("description").unwrap_or_default(),
        agent: front.text("boo.agent"),
        model: front.text("model"),
        writes: front.list("boo.writes"),
        body,
        path: path.to_path_buf(),
        scope,
    }
}

/// A frontmatter value: a scalar or a list.
#[derive(Debug, Clone, PartialEq)]
enum Field {
    Text(String),
    List(Vec<String>),
}

/// The frontmatter keys, a nested block's keys joined with a dot (`boo.agent`).
#[derive(Debug, Default, PartialEq)]
struct Front(BTreeMap<String, Field>);

impl Front {
    fn text(&self, key: &str) -> Option<String> {
        match self.0.get(key)? {
            Field::Text(text) if !text.is_empty() => Some(text.clone()),
            _ => None,
        }
    }

    /// A list, or a scalar as a list of one.
    fn list(&self, key: &str) -> Vec<String> {
        match self.0.get(key) {
            Some(Field::List(items)) => items.clone(),
            Some(Field::Text(text)) if !text.is_empty() => vec![text.clone()],
            _ => Vec::new(),
        }
    }
}

/// Splits a file into its frontmatter and its body. Reads the YAML these
/// files use: `key: value`, `key: [a, b]`, `- item` lists, `key: |` and
/// `key: >` text blocks and one nested block level. Other YAML is skipped,
/// not rejected.
fn split(text: &str) -> Result<(Front, String), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines().peekable();
    if lines.next().map(str::trim_end) != Some("---") {
        return Err("no frontmatter: the file must start with ---".into());
    }
    let mut front = Front::default();
    let mut block: Option<String> = None;
    let mut last: Option<String> = None;
    let mut closed = false;
    while let Some(line) = lines.next() {
        if line.trim_end() == "---" {
            closed = true;
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let nested = line.starts_with(' ') || line.starts_with('\t');
        if let Some(item) = trimmed.strip_prefix("- ") {
            if let Some(key) = &last {
                if let Some(Field::List(items)) = front.0.get_mut(key) {
                    items.push(unquote(item));
                }
            }
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if !nested {
            block = None;
        }
        let full = match (&block, nested) {
            (Some(block), true) => format!("{block}.{key}"),
            (None, true) => continue,
            (_, false) => key.to_string(),
        };
        if value.is_empty() {
            // A nested block (`boo:`) or a list on the next lines.
            if !nested {
                block = Some(key.to_string());
            }
            front.0.insert(full.clone(), Field::List(Vec::new()));
            last = Some(full);
            continue;
        }
        last = None;
        if let Some(fold) = block_scalar(value) {
            let indent = indent_of(line);
            let mut text = Vec::new();
            while let Some(next) = lines.next_if(|next| next.trim().is_empty() || indent_of(next) > indent) {
                text.push(next);
            }
            front.0.insert(full, Field::Text(block_text(&text, fold)));
            continue;
        }
        let field = match value.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            Some(inner) => Field::List(inner.split(',').map(unquote).filter(|item| !item.is_empty()).collect()),
            None => Field::Text(unquote(value)),
        };
        front.0.insert(full, field);
    }
    if !closed {
        return Err("the frontmatter has no closing ---".into());
    }
    let body: Vec<&str> = lines.collect();
    Ok((front, body.join("\n").trim().to_string()))
}

/// Whether `value` starts a text block: `Some(false)` for `|` (keeps line
/// breaks), `Some(true)` for `>` (folds them), with an optional `-`/`+`.
fn block_scalar(value: &str) -> Option<bool> {
    match value.trim_end_matches(['-', '+']) {
        "|" => Some(false),
        ">" => Some(true),
        _ => None,
    }
}

/// `text` on one line, for a list item: a multi-line description would
/// break the list.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The text of a block's `lines`, less their common indent. Folding joins
/// lines with a space; an empty line stays a line break.
fn block_text(lines: &[&str], fold: bool) -> String {
    let indent = lines.iter().filter(|line| !line.trim().is_empty()).map(|line| indent_of(line)).min().unwrap_or(0);
    let lines: Vec<&str> = lines.iter().map(|line| line.get(indent..).unwrap_or("").trim_end()).collect();
    if !fold {
        return lines.join("\n").trim().to_string();
    }
    let mut text = String::new();
    for line in lines {
        if line.is_empty() {
            text.push('\n');
        } else {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push(' ');
            }
            text.push_str(line);
        }
    }
    text.trim().to_string()
}

fn unquote(raw: &str) -> String {
    let raw = raw.trim();
    let quoted = raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"')) || (raw.starts_with('\'') && raw.ends_with('\'')));
    if quoted {
        raw[1..raw.len() - 1].to_string()
    } else {
        raw.to_string()
    }
}

#[path = "catalog_write.rs"]
mod write;
pub use write::{
    agent_dir, check_name, crew_dir, owner, patch_front, read_agent, read_crew, rename_member, shared_with, FrontValue,
    Opened, CHANGED_ON_DISK,
};

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
