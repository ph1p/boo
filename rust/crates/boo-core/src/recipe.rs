//! Saved workspace layouts (Swift `Recipe`, `RecipeStore`):
//! `~/.boo/recipes/<name>.json` holds a folder plus a tree of splits whose
//! leaves are panes of terminal tabs.
//!
//! ```json
//! { "name": "dev", "folder": "~/code/app",
//!   "layout": { "split": "right", "ratio": 0.6,
//!     "a": { "tabs": [{ "command": "pnpm dev" }] },
//!     "b": { "tabs": [{ "cwd": "./api", "env": { "PORT": "4000" } }] } } }
//! ```
//!
//! Decoding errors read like the Swift app's (`layout.b.split: split must
//! be "right" or "down", not "up"`).

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Map, Value};

use crate::content::{ContentState, ContentType, PluginViewContentState};
use crate::pane::{Pane, Tab as PaneTab, TabState};
use crate::path::{expanding_tilde, standardizing};
use crate::sidebar_layout::SidebarLayout;
use crate::workspace::Workspace;
use crate::worktree::abbreviate;
use crate::{Id, SplitDirection, SplitTree};

#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub name: Option<String>,
    pub folder: String,
    pub layout: Node,
    /// The sidebar column (switcher, islands, sizes); `None` keeps the
    /// global one.
    pub sidebar: Option<SidebarLayout>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Right,
    Down,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// One pane. An empty list opens a single plain tab.
    Tabs(Vec<Tab>),
    /// `a` is left of (`right`) or above (`down`) `b`; `ratio` is `a`'s share.
    Split { direction: Direction, ratio: f64, a: Box<Node>, b: Box<Node> },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tab {
    /// Typed into the shell when it starts.
    pub command: Option<String>,
    /// Absolute, `~/…`, or relative to the recipe's folder.
    pub cwd: Option<String>,
    /// In file order.
    pub env: Option<Vec<(String, String)>>,
    /// What the tab ran last when it was saved. Never run.
    pub last_command: Option<String>,
    /// A sidebar panel shown as an island tab (its id, like `git-panel`);
    /// such a tab runs no shell and ignores `command`, `cwd` and `env`.
    pub panel: Option<String>,
    /// The island tab's title and SF Symbol, kept from when it was saved.
    pub title: Option<String>,
    pub icon: Option<String>,
}

/// Why a recipe cannot be loaded, found or run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecipeError {
    Invalid { path: String, reason: String },
    MissingFolder(String),
    NotFound { name: String, available: Vec<String> },
}

impl RecipeError {
    pub fn message(&self, home: Option<&str>) -> String {
        match self {
            RecipeError::Invalid { path, reason } => {
                format!("{} is not a valid recipe: {reason}", abbreviate(path, home))
            }
            RecipeError::MissingFolder(folder) => {
                format!("The recipe's folder {} does not exist.", abbreviate(folder, home))
            }
            RecipeError::NotFound { name, available } => {
                let list = if available.is_empty() {
                    "There are no recipes in ~/.boo/recipes.".to_string()
                } else {
                    format!("Recipes: {}.", available.join(", "))
                };
                format!("No recipe named \"{name}\". {list}")
            }
        }
    }
}

// MARK: - Decoding

/// A decoding failure: where, and what went wrong there.
#[derive(Debug)]
struct DecodeError {
    path: Vec<String>,
    reason: String,
}

impl DecodeError {
    fn describe(&self) -> String {
        let joined = self.path.join(".").replace(".[", "[");
        if joined.is_empty() {
            self.reason.clone()
        } else {
            format!("{joined}: {}", self.reason)
        }
    }
}

const STRING: &str = "String";
const DOUBLE: &str = "Double";
const OBJECT: &str = "Dictionary<String, Any>";
const ARRAY: &str = "Array<Any>";

fn mismatch(path: &[String], key: &str, kind: &str) -> DecodeError {
    let mut path = path.to_vec();
    if !key.is_empty() {
        path.push(key.to_string());
    }
    DecodeError { path, reason: format!("expected {kind}") }
}

fn object<'a>(value: &'a Value, path: &[String]) -> Result<&'a Map<String, Value>, DecodeError> {
    value.as_object().ok_or_else(|| mismatch(path, "", OBJECT))
}

fn required<'a>(map: &'a Map<String, Value>, key: &str, path: &[String]) -> Result<&'a Value, DecodeError> {
    match map.get(key) {
        None => Err(DecodeError { path: path.to_vec(), reason: format!("missing \"{key}\"") }),
        Some(value) => Ok(value),
    }
}

/// A present, non-null value of `key`.
fn present<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    map.get(key).filter(|value| !value.is_null())
}

fn string(value: &Value, path: &[String], key: &str) -> Result<String, DecodeError> {
    value.as_str().map(str::to_string).ok_or_else(|| mismatch(path, key, STRING))
}

fn optional_string(map: &Map<String, Value>, key: &str, path: &[String]) -> Result<Option<String>, DecodeError> {
    present(map, key).map(|value| string(value, path, key)).transpose()
}

fn child(path: &[String], key: &str) -> Vec<String> {
    let mut path = path.to_vec();
    path.push(key.to_string());
    path
}

impl Recipe {
    /// Parses recipe JSON; the error is the reason Swift would give.
    pub fn parse(text: &str) -> Result<Recipe, String> {
        let value: Value = serde_json::from_str(text).map_err(|_| "not JSON".to_string())?;
        Self::decode(&value).map_err(|error| error.describe())
    }

    fn decode(value: &Value) -> Result<Recipe, DecodeError> {
        let root = object(value, &[])?;
        let name = optional_string(root, "name", &[])?;
        let folder = string(required(root, "folder", &[])?, &[], "folder")?;
        let layout = Node::decode(required(root, "layout", &[])?, &["layout".to_string()])?;
        let sidebar = root.get("sidebar").and_then(SidebarLayout::from_value);
        Ok(Recipe { name, folder, layout, sidebar })
    }
}

impl Node {
    fn decode(value: &Value, path: &[String]) -> Result<Node, DecodeError> {
        let map = object(value, path)?;
        if map.contains_key("split") {
            let raw = string(required(map, "split", path)?, path, "split")?;
            let direction = match raw.as_str() {
                "right" => Direction::Right,
                "down" => Direction::Down,
                _ => {
                    return Err(DecodeError {
                        path: child(path, "split"),
                        reason: format!("split must be \"right\" or \"down\", not \"{raw}\""),
                    })
                }
            };
            let ratio = match present(map, "ratio") {
                Some(value) => value.as_f64().ok_or_else(|| mismatch(path, "ratio", DOUBLE))?,
                None => 0.5,
            };
            let a = Node::decode(required(map, "a", path)?, &child(path, "a"))?;
            let b = Node::decode(required(map, "b", path)?, &child(path, "b"))?;
            return Ok(Node::Split { direction, ratio: ratio.clamp(0.1, 0.9), a: Box::new(a), b: Box::new(b) });
        }
        let Some(tabs) = present(map, "tabs") else { return Ok(Node::Tabs(Vec::new())) };
        let tabs_path = child(path, "tabs");
        let list = tabs.as_array().ok_or_else(|| mismatch(path, "tabs", ARRAY))?;
        list.iter()
            .enumerate()
            .map(|(index, tab)| Tab::decode(tab, &child(&tabs_path, &format!("[{index}]"))))
            .collect::<Result<Vec<_>, _>>()
            .map(Node::Tabs)
    }
}

impl Tab {
    fn decode(value: &Value, path: &[String]) -> Result<Tab, DecodeError> {
        let map = object(value, path)?;
        let command = optional_string(map, "command", path)?;
        let cwd = optional_string(map, "cwd", path)?;
        let env = match present(map, "env") {
            None => None,
            Some(value) => {
                let env_path = child(path, "env");
                let entries = value.as_object().ok_or_else(|| mismatch(path, "env", OBJECT))?;
                let pairs = entries
                    .iter()
                    .map(|(key, value)| Ok((key.clone(), string(value, &env_path, key)?)))
                    .collect::<Result<Vec<_>, DecodeError>>()?;
                Some(pairs)
            }
        };
        let last_command = optional_string(map, "lastCommand", path)?;
        let panel = optional_string(map, "panel", path)?.filter(|panel| !panel.is_empty());
        let title = optional_string(map, "title", path)?;
        let icon = optional_string(map, "icon", path)?;
        Ok(Tab { command, cwd, env, last_command, panel, title, icon })
    }
}

// MARK: - Running

/// One tab of a planned pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanTab {
    pub cwd: String,
    /// Typed into the shell when it starts; nil when the tab has nothing to run.
    pub command: Option<String>,
    pub env: Vec<(String, String)>,
    /// An island tab: the panel it shows. It has no launch.
    pub panel: Option<PluginViewContentState>,
}

impl PlanTab {
    /// Whether the tab starts with a launch (a command or environment).
    pub fn has_launch(&self) -> bool {
        self.command.is_some() || !self.env.is_empty()
    }
}

/// A recipe resolved against the file system, ready to become a workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct RecipePlan {
    pub folder: String,
    pub tree: SplitTree,
    /// Tabs of each leaf in `tree`.
    pub panes: HashMap<Id, Vec<PlanTab>>,
    /// The first leaf, which gets focus.
    pub first_pane: Id,
    /// The workspace's own sidebar column, if the recipe has one.
    pub sidebar: Option<SidebarLayout>,
}

impl Recipe {
    /// Resolves the folder and every tab's cwd. Fails when the folder is not
    /// a directory; nothing should open then.
    pub fn plan(&self, home: &str) -> Result<RecipePlan, RecipeError> {
        self.plan_at(&self.folder, home)
    }

    /// `plan` in `folder` instead of the recipe's own: how a saved layout
    /// shapes a new workspace.
    pub fn plan_at(&self, folder: &str, home: &str) -> Result<RecipePlan, RecipeError> {
        let folder = expand(folder, None, home);
        if !Path::new(&folder).is_dir() {
            return Err(RecipeError::MissingFolder(folder));
        }
        let mut panes = HashMap::new();
        let mut first = None;
        let tree = build(&self.layout, &folder, home, &mut panes, &mut first);
        Ok(RecipePlan {
            folder,
            tree,
            panes,
            first_pane: first.expect("a layout has at least one leaf"),
            sidebar: self.sidebar.clone(),
        })
    }
}

fn build(
    node: &Node,
    folder: &str,
    home: &str,
    panes: &mut HashMap<Id, Vec<PlanTab>>,
    first: &mut Option<Id>,
) -> SplitTree {
    match node {
        Node::Tabs(tabs) => {
            let id = Id::new();
            first.get_or_insert(id);
            let default = [Tab::default()];
            let tabs = if tabs.is_empty() { &default[..] } else { &tabs[..] };
            let planned = tabs
                .iter()
                .map(|tab| PlanTab {
                    cwd: tab.cwd.as_deref().map(|cwd| expand(cwd, Some(folder), home)).unwrap_or_else(|| folder.into()),
                    command: tab.command.clone().filter(|command| !command.is_empty()),
                    env: tab.env.clone().unwrap_or_default(),
                    panel: tab.panel.as_deref().map(|panel| {
                        let text = |value: &Option<String>| value.clone().unwrap_or_default();
                        PluginViewContentState::panel(panel, &text(&tab.title), &text(&tab.icon))
                    }),
                })
                .collect();
            panes.insert(id, planned);
            SplitTree::Leaf(id)
        }
        Node::Split { direction, ratio, a, b } => SplitTree::Split {
            direction: match direction {
                Direction::Right => SplitDirection::Horizontal,
                Direction::Down => SplitDirection::Vertical,
            },
            first: Box::new(build(a, folder, home, panes, first)),
            second: Box::new(build(b, folder, home, panes, first)),
            ratio: *ratio,
        },
    }
}

impl RecipePlan {
    /// The plan as a workspace, first pane focused. A terminal tab that
    /// starts with a launch comes back with its tab and pane id, for the
    /// caller to start.
    pub fn workspace(&self) -> (Workspace, Vec<(Id, Id, PlanTab)>) {
        let mut workspace = Workspace::restored(self.folder.clone(), Id::new(), self.tree.clone(), self.first_pane);
        workspace.sidebar_layout = self.sidebar.clone();
        let mut launches = Vec::new();
        for id in self.tree.leaf_ids() {
            let mut pane = Pane::new(id);
            for tab in self.panes.get(&id).map(Vec::as_slice).unwrap_or_default() {
                match &tab.panel {
                    Some(view) => {
                        let at = pane.tabs().len() as isize;
                        pane.insert_tab(PaneTab::new(TabState::panel(view.clone(), tab.cwd.clone())), at);
                    }
                    None => {
                        let index = pane.add_tab(&tab.cwd, None);
                        if tab.has_launch() {
                            launches.push((pane.tabs()[index].id, id, tab.clone()));
                        }
                    }
                }
            }
            pane.set_active_tab(0);
            workspace.restore_pane(pane);
        }
        (workspace, launches)
    }
}

/// `~` expands to home; a relative path is resolved against `base`.
pub fn expand(path: &str, base: Option<&str>, home: &str) -> String {
    let expanded = expanding_tilde(path, home);
    let absolute = expanded.starts_with('/') || Path::new(&expanded).is_absolute();
    match base {
        Some(base) if !absolute => normalize(&Path::new(base).join(&expanded).to_string_lossy()),
        _ => normalize(&expanded),
    }
}

/// `standardizing` for `/` paths; Windows paths with `\` stay as they are.
fn normalize(path: &str) -> String {
    if path.contains('\\') {
        path.to_string()
    } else {
        standardizing(path)
    }
}

// MARK: - Store

/// A recipe file: its name (the file name without `.json`) and path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: String,
}

/// The recipes in `directory`, sorted the way Finder sorts names.
pub fn list(directory: &Path) -> Vec<Entry> {
    let Ok(entries) = std::fs::read_dir(directory) else { return Vec::new() };
    let mut files: Vec<String> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|file| file.ends_with(".json") && !file.starts_with('.'))
        .collect();
    files.sort_by(|a, b| standard_compare(a, b));
    files
        .into_iter()
        .map(|file| Entry {
            name: file[..file.len() - 5].to_string(),
            path: directory.join(&file).to_string_lossy().into_owned(),
        })
        .collect()
}

/// `localizedStandardCompare`, roughly: case-insensitive, digit runs by value.
pub fn standard_compare(a: &str, b: &str) -> std::cmp::Ordering {
    fn chunks(text: &str) -> Vec<(bool, String)> {
        let mut out: Vec<(bool, String)> = Vec::new();
        for character in text.chars() {
            let digit = character.is_ascii_digit();
            match out.last_mut() {
                Some((is_digit, chunk)) if *is_digit == digit => chunk.push(character),
                _ => out.push((digit, character.to_string())),
            }
        }
        out
    }
    let (left, right) = (chunks(a), chunks(b));
    for ((left_digit, left), (right_digit, right)) in left.iter().zip(right.iter()) {
        let order = if *left_digit && *right_digit {
            let (l, r) = (left.trim_start_matches('0'), right.trim_start_matches('0'));
            l.len().cmp(&r.len()).then_with(|| l.cmp(r))
        } else {
            left.to_lowercase().cmp(&right.to_lowercase())
        };
        if order != std::cmp::Ordering::Equal {
            return order;
        }
    }
    left.len().cmp(&right.len()).then_with(|| a.cmp(b))
}

/// The recipe called `name`: exact match first, then ignoring case.
pub fn entry(name: &str, directory: &Path) -> Result<Entry, RecipeError> {
    let all = list(directory);
    let lowered = name.to_lowercase();
    all.iter()
        .find(|entry| entry.name == name)
        .or_else(|| all.iter().find(|entry| entry.name.to_lowercase() == lowered))
        .cloned()
        .ok_or_else(|| RecipeError::NotFound {
            name: name.to_string(),
            available: all.iter().map(|entry| entry.name.clone()).collect(),
        })
}

pub fn load(path: &str) -> Result<Recipe, RecipeError> {
    let text = std::fs::read(path)
        .map_err(|_| RecipeError::Invalid { path: path.to_string(), reason: "cannot be read".into() })?;
    let text = String::from_utf8(text)
        .map_err(|_| RecipeError::Invalid { path: path.to_string(), reason: "not JSON".into() })?;
    Recipe::parse(&text).map_err(|reason| RecipeError::Invalid { path: path.to_string(), reason })
}

/// The raw `folder` string of a recipe file, nil when it has none.
pub fn raw_folder(path: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value.get("folder")?.as_str().map(str::to_string)
}

// MARK: - Saving

impl Recipe {
    /// A recipe reproducing `ws`'s layout, terminal folders and island
    /// tabs; other tab kinds are skipped. Commands stay empty: `last_commands` (by tab id)
    /// only fills `lastCommand`.
    pub fn from_workspace(
        ws: &Workspace,
        name: Option<String>,
        home: &str,
        last_commands: &HashMap<Id, String>,
    ) -> Recipe {
        fn node(ws: &Workspace, tree: &SplitTree, home: &str, last: &HashMap<Id, String>) -> Node {
            match tree {
                SplitTree::Leaf(id) => Node::Tabs(
                    ws.pane(*id)
                        .map(|pane| pane.tabs())
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|tab| match &tab.state.content_state {
                            ContentState::PluginView(view) if !view.panel.is_empty() => Some(Tab {
                                panel: Some(view.panel.clone()),
                                title: Some(view.title.clone()).filter(|title| !title.is_empty()),
                                icon: Some(view.icon_symbol.clone()).filter(|icon| !icon.is_empty()),
                                ..Tab::default()
                            }),
                            _ if tab.content_type() == ContentType::Terminal => Some(Tab {
                                cwd: relative(tab.working_directory(), &ws.folder_path, home),
                                last_command: last.get(&tab.id).filter(|command| !command.is_empty()).cloned(),
                                ..Tab::default()
                            }),
                            _ => None,
                        })
                        .collect(),
                ),
                SplitTree::Split { direction, first, second, ratio } => Node::Split {
                    direction: match direction {
                        SplitDirection::Horizontal => Direction::Right,
                        SplitDirection::Vertical => Direction::Down,
                    },
                    ratio: *ratio,
                    a: Box::new(node(ws, first, home, last)),
                    b: Box::new(node(ws, second, home, last)),
                },
            }
        }
        Recipe {
            name,
            folder: abbreviate(&ws.folder_path, Some(home)),
            layout: node(ws, ws.split_tree(), home, last_commands),
            sidebar: ws.sidebar_layout.clone(),
        }
    }

    /// The recipe as JSON: keys sorted, ratios to two decimals, like Swift's
    /// encoder.
    pub fn to_json(&self) -> Value {
        let mut root = Map::new();
        root.insert("folder".into(), Value::String(self.folder.clone()));
        root.insert("layout".into(), self.layout.to_json());
        if let Some(name) = &self.name {
            root.insert("name".into(), Value::String(name.clone()));
        }
        if let Some(sidebar) = &self.sidebar {
            root.insert("sidebar".into(), sidebar.to_value());
        }
        Value::Object(root)
    }

    /// Writes the recipe to `directory/<file_name(name)>`; returns the path.
    pub fn save(&self, name: &str, directory: &Path) -> std::io::Result<String> {
        std::fs::create_dir_all(directory)?;
        let path = directory.join(file_name(name));
        let text = serde_json::to_string_pretty(&self.to_json()).map_err(std::io::Error::other)?;
        let partial = path.with_extension("json.partial");
        std::fs::write(&partial, text)?;
        std::fs::rename(&partial, &path)?;
        Ok(path.to_string_lossy().into_owned())
    }
}

// MARK: - Saved layouts

/// The stem of the default layout's file; a folder's file never has it,
/// since folder stems start with `~` or `-`.
const DEFAULT_LAYOUT: &str = "default";

/// The layout file under `directory` (`~/.boo/layouts`) for `folder`, or
/// the default layout's with None.
pub fn layout_path(directory: &Path, folder: Option<&str>, home: &str) -> std::path::PathBuf {
    directory.join(file_name(&layout_stem(folder, home)))
}

/// The recipe name a layout is saved under: the abbreviated folder, or the
/// global default.
fn layout_stem(folder: Option<&str>, home: &str) -> String {
    folder.map_or_else(|| DEFAULT_LAYOUT.to_string(), |folder| abbreviate(&expand(folder, None, home), Some(home)))
}

/// The layout a new workspace in `folder` opens with: the folder's own,
/// else the default one. None when neither is saved and readable.
pub fn saved_layout(directory: &Path, folder: &str, home: &str) -> Option<Recipe> {
    [Some(folder), None].into_iter().find_map(|scope| load(&layout_path(directory, scope, home).to_string_lossy()).ok())
}

impl Recipe {
    /// Saves `ws`'s layout for its folder, or as the default with
    /// `global`. The default keeps no folders, so it fits any workspace.
    /// `sidebar` is the column the workspace shows (its own, or the global
    /// one); it is saved with the layout.
    pub fn save_layout(
        ws: &Workspace,
        sidebar: Option<SidebarLayout>,
        global: bool,
        directory: &Path,
        home: &str,
    ) -> std::io::Result<String> {
        let mut recipe = Recipe::from_workspace(ws, None, home, &HashMap::new());
        recipe.sidebar = sidebar.or(recipe.sidebar);
        if global {
            recipe.folder = "~".into();
            recipe.layout.clear_folders();
        }
        recipe.save(&layout_stem((!global).then_some(ws.folder_path.as_str()), home), directory)
    }
}

/// Deletes the folder's saved layout, or the default one; true when there
/// was one.
pub fn forget_layout(directory: &Path, folder: Option<&str>, home: &str) -> bool {
    std::fs::remove_file(layout_path(directory, folder, home)).is_ok()
}

impl Node {
    fn clear_folders(&mut self) {
        match self {
            Node::Tabs(tabs) => tabs.iter_mut().for_each(|tab| tab.cwd = None),
            Node::Split { a, b, .. } => {
                a.clear_folders();
                b.clear_folders();
            }
        }
    }

    fn to_json(&self) -> Value {
        let mut map = Map::new();
        match self {
            Node::Tabs(tabs) => {
                map.insert("tabs".into(), Value::Array(tabs.iter().map(Tab::to_json).collect()));
            }
            Node::Split { direction, ratio, a, b } => {
                map.insert("a".into(), a.to_json());
                map.insert("b".into(), b.to_json());
                map.insert("ratio".into(), serde_json::json!((ratio * 100.0).round() / 100.0));
                let split = match direction {
                    Direction::Right => "right",
                    Direction::Down => "down",
                };
                map.insert("split".into(), Value::String(split.into()));
            }
        }
        Value::Object(map)
    }
}

impl Tab {
    fn to_json(&self) -> Value {
        let mut map = Map::new();
        if let Some(command) = &self.command {
            map.insert("command".into(), Value::String(command.clone()));
        }
        if let Some(cwd) = &self.cwd {
            map.insert("cwd".into(), Value::String(cwd.clone()));
        }
        if let Some(env) = &self.env {
            let mut sorted = env.clone();
            sorted.sort();
            let env = sorted.into_iter().map(|(key, value)| (key, Value::String(value))).collect();
            map.insert("env".into(), Value::Object(env));
        }
        if let Some(last) = &self.last_command {
            map.insert("lastCommand".into(), Value::String(last.clone()));
        }
        for (key, value) in [("panel", &self.panel), ("title", &self.title), ("icon", &self.icon)] {
            if let Some(value) = value {
                map.insert(key.into(), Value::String(value.clone()));
            }
        }
        Value::Object(map)
    }
}

/// None for the folder itself, `./sub` inside it, else the path with `~`.
pub fn relative(path: &str, folder: &str, home: &str) -> Option<String> {
    let path = expand(path, None, home);
    let folder = expand(folder, None, home);
    if path == folder {
        return None;
    }
    let prefix = if folder.ends_with('/') { folder } else { format!("{folder}/") };
    match path.strip_prefix(&prefix) {
        Some(rest) => Some(format!("./{rest}")),
        None => Some(abbreviate(&path, Some(home))),
    }
}

/// The file a recipe called `name` is saved as: `/` and `:` become `-`,
/// leading dots go, and an empty name is "recipe".
pub fn file_name(name: &str) -> String {
    let base = name.trim().replace(['/', ':'], "-");
    let base = base.trim_start_matches('.');
    format!("{}.json", if base.is_empty() { "recipe" } else { base })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason(text: &str) -> String {
        Recipe::parse(text).unwrap_err()
    }

    #[test]
    fn parses_a_split_layout() {
        let recipe = Recipe::parse(
            r#"{ "name": "dev", "folder": "~/code/app",
                "layout": { "split": "right", "ratio": 0.95,
                  "a": { "tabs": [{ "command": "pnpm dev" }] },
                  "b": { "tabs": [{ "cwd": "./api", "env": { "PORT": "4000", "A": "1" } }] } } }"#,
        )
        .unwrap();
        assert_eq!(recipe.name.as_deref(), Some("dev"));
        let Node::Split { direction, ratio, a, b } = &recipe.layout else { panic!("split") };
        assert_eq!((*direction, *ratio), (Direction::Right, 0.9));
        assert_eq!(**a, Node::Tabs(vec![Tab { command: Some("pnpm dev".into()), ..Tab::default() }]));
        let Node::Tabs(tabs) = &**b else { panic!("tabs") };
        assert_eq!(tabs[0].env.as_ref().unwrap()[0], ("PORT".to_string(), "4000".to_string()));
    }

    #[test]
    fn errors_name_the_place() {
        assert_eq!(reason("nope"), "not JSON");
        assert_eq!(reason("[]"), "expected Dictionary<String, Any>");
        assert_eq!(reason(r#"{"layout": {}}"#), "missing \"folder\"");
        assert_eq!(reason(r#"{"folder": 1, "layout": {}}"#), "folder: expected String");
        assert_eq!(reason(r#"{"folder": "x"}"#), "missing \"layout\"");
        assert_eq!(
            reason(r#"{"folder": "x", "layout": {"split": "right", "a": {}, "b": {"split": "up"}}}"#),
            "layout.b.split: split must be \"right\" or \"down\", not \"up\""
        );
        assert_eq!(reason(r#"{"folder": "x", "layout": {"split": "down", "a": {}}}"#), "layout: missing \"b\"");
        assert_eq!(
            reason(r#"{"folder": "x", "layout": {"split": "down", "ratio": "1"}}"#),
            "layout.ratio: expected Double"
        );
        assert_eq!(reason(r#"{"folder": "x", "layout": {"tabs": {}}}"#), "layout.tabs: expected Array<Any>");
        assert_eq!(
            reason(r#"{"folder": "x", "layout": {"tabs": [{"command": 2}]}}"#),
            "layout.tabs[0].command: expected String"
        );
        assert_eq!(
            reason(r#"{"folder": "x", "layout": {"tabs": [{}, {"env": {"A": 1}}]}}"#),
            "layout.tabs[1].env.A: expected String"
        );
        assert_eq!(
            reason(r#"{"folder": "x", "layout": {"tabs": [3]}}"#),
            "layout.tabs[0]: expected Dictionary<String, Any>"
        );
    }

    #[test]
    fn plans_against_the_folder() {
        let folder = std::env::temp_dir().join(format!("boo-recipe-{}", Id::new()));
        std::fs::create_dir_all(&folder).unwrap();
        let folder_text = folder.to_string_lossy().into_owned();
        let recipe = Recipe {
            name: None,
            folder: folder_text.clone(),
            layout: Node::Split {
                direction: Direction::Down,
                ratio: 0.3,
                a: Box::new(Node::Tabs(vec![])),
                b: Box::new(Node::Tabs(vec![
                    Tab { cwd: Some("./api".into()), command: Some(String::new()), ..Tab::default() },
                    Tab { env: Some(vec![("A".into(), "1".into())]), ..Tab::default() },
                ])),
            },
            sidebar: None,
        };
        let plan = recipe.plan("/home").unwrap();
        let SplitTree::Split { direction, first, second, ratio } = &plan.tree else { panic!("split") };
        assert_eq!((*direction, *ratio), (SplitDirection::Vertical, 0.3));
        assert_eq!(**first, SplitTree::Leaf(plan.first_pane));
        let SplitTree::Leaf(second) = **second else { panic!("leaf") };
        let first_tabs = &plan.panes[&plan.first_pane];
        assert_eq!(first_tabs.len(), 1);
        assert!(!first_tabs[0].has_launch());
        let tabs = &plan.panes[&second];
        assert_eq!(tabs[0].cwd, folder.join("api").to_string_lossy());
        assert_eq!(tabs[0].command, None);
        assert!(tabs[1].has_launch());

        let missing = Recipe { folder: folder.join("gone").to_string_lossy().into_owned(), ..recipe };
        assert!(matches!(missing.plan("/home"), Err(RecipeError::MissingFolder(_))));
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn lists_and_finds_entries() {
        let dir = std::env::temp_dir().join(format!("boo-recipes-{}", Id::new()));
        std::fs::create_dir_all(&dir).unwrap();
        for file in ["b10.json", "B2.json", "a.json", ".hidden.json", "notes.txt"] {
            std::fs::write(dir.join(file), "{}").unwrap();
        }
        let names: Vec<String> = list(&dir).into_iter().map(|entry| entry.name).collect();
        assert_eq!(names, ["a", "B2", "b10"]);
        assert_eq!(entry("b2", &dir).unwrap().name, "B2");
        let missing = entry("zzz", &dir).unwrap_err();
        assert_eq!(missing.message(None), "No recipe named \"zzz\". Recipes: a, B2, b10.");
        let empty = entry("x", &dir.join("none")).unwrap_err();
        assert_eq!(empty.message(None), "No recipe named \"x\". There are no recipes in ~/.boo/recipes.");
        let invalid = load(&entry("a", &dir).unwrap().path).unwrap_err();
        assert!(invalid.message(None).ends_with("a.json is not a valid recipe: missing \"folder\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_a_workspace_layout_round_trip() {
        use crate::workspace::SidebarWorkspaceState;
        let mut ws = Workspace::new("/h/code/app", SidebarWorkspaceState::default());
        let a = ws.active_pane_id();
        let b = ws.split_pane(a, SplitDirection::Vertical, Some("/h/code/app/api"), false).unwrap();
        ws.pane_mut(b).unwrap().add_tab("/tmp", None);
        ws.pane_mut(b).unwrap().add_tab_of(ContentType::Browser, "/h/code/app", None);
        let api = ws.pane(b).unwrap().tabs()[0].id;
        let last = HashMap::from([(api, "cargo run".to_string())]);
        let recipe = Recipe::from_workspace(&ws, Some("dev".into()), "/h", &last);
        assert_eq!(recipe.folder, "~/code/app");
        let Node::Split { direction: Direction::Down, a: first, b: second, .. } = &recipe.layout else {
            panic!("a split: {recipe:?}")
        };
        assert_eq!(**first, Node::Tabs(vec![Tab::default()]));
        let Node::Tabs(tabs) = &**second else { panic!() };
        assert_eq!(tabs.len(), 2, "the browser tab is skipped");
        assert_eq!(tabs[0].cwd.as_deref(), Some("./api"));
        assert_eq!(tabs[0].last_command.as_deref(), Some("cargo run"));
        assert_eq!(tabs[1].cwd.as_deref(), Some("/tmp"));

        let text = serde_json::to_string(&recipe.to_json()).unwrap();
        assert!(text.starts_with(r#"{"folder":"~/code/app","layout":{"a":{"tabs":[{}]},"b":"#), "{text}");
        assert!(text.contains(r#""ratio":0.5,"split":"down""#), "{text}");
        assert_eq!(Recipe::parse(&text).unwrap(), recipe);
    }

    #[test]
    fn ratios_round_to_two_decimals_and_names_make_safe_files() {
        let node = Node::Split {
            direction: Direction::Right,
            ratio: 0.33333,
            a: Box::new(Node::Tabs(Vec::new())),
            b: Box::new(Node::Tabs(Vec::new())),
        };
        assert_eq!(node.to_json()["ratio"], serde_json::json!(0.33));
        assert_eq!(file_name(" a/b:c "), "a-b-c.json");
        assert_eq!(file_name("..hidden"), "hidden.json");
        assert_eq!(file_name(" "), "recipe.json");
        assert_eq!(relative("/h/x", "/h/x", "/h"), None);
        assert_eq!(relative("/h/y", "/h/x", "/h"), Some("~/y".into()));
    }

    #[test]
    fn island_tabs_round_trip_into_a_workspace() {
        use crate::workspace::SidebarWorkspaceState;
        let dir = std::env::temp_dir().join(format!("boo-layout-{}", Id::new()));
        let folder = dir.join("app");
        std::fs::create_dir_all(&folder).unwrap();
        let folder = folder.to_string_lossy().into_owned();
        let mut ws = Workspace::new(folder.clone(), SidebarWorkspaceState::default());
        let a = ws.active_pane_id();
        let b = ws.split_pane(a, SplitDirection::Horizontal, None, false).unwrap();
        let view = ContentState::PluginView(PluginViewContentState::panel("git-panel", "Git", "arrow.branch"));
        let tab = PaneTab::new(TabState::new(view, folder.clone(), "Git"));
        *ws.pane_mut(b).unwrap() = Pane::with_tabs(b, vec![tab], 0);

        let layouts = dir.join("layouts");
        assert!(saved_layout(&layouts, &folder, "/h").is_none(), "nothing saved yet");
        let mut global = SidebarLayout::default();
        global.insert("tasks", None);
        Recipe::save_layout(&ws, Some(global.clone()), true, &layouts, "/h").unwrap();
        let default = saved_layout(&layouts, &folder, "/h").expect("the default applies");
        assert_eq!(default.sidebar.as_ref(), Some(&global), "the sidebar saves with the layout");
        let mut own_sidebar = SidebarLayout::default();
        own_sidebar.insert("git/branches", Some(0));
        ws.sidebar_layout = Some(own_sidebar.clone());
        Recipe::save_layout(&ws, None, false, &layouts, "/h").unwrap();
        let own = saved_layout(&layouts, &folder, "/h").expect("the folder's own wins");
        assert_eq!(own.layout, default.layout, "a folder-less default has no cwd to differ in");
        assert_eq!(own.sidebar.as_ref(), Some(&own_sidebar));
        assert!(layout_path(&layouts, Some(&folder), "/h").exists());

        let (built, launches) = own.plan_at(&folder, "/h").unwrap().workspace();
        assert!(launches.is_empty());
        let panes: Vec<&Pane> = built.split_tree().leaf_ids().iter().filter_map(|id| built.pane(*id)).collect();
        assert_eq!(panes.len(), 2);
        assert_eq!(built.sidebar_layout.as_ref(), Some(&own_sidebar), "the plan carries the sidebar");
        assert_eq!(panes[0].tabs()[0].content_type(), ContentType::Terminal);
        let ContentState::PluginView(island) = &panes[1].tabs()[0].state.content_state else { panic!("an island") };
        assert_eq!(
            (island.panel.as_str(), island.title.as_str(), island.icon_symbol.as_str()),
            ("git-panel", "Git", "arrow.branch")
        );

        assert!(forget_layout(&layouts, Some(&folder), "/h"));
        assert!(forget_layout(&layouts, None, "/h"));
        assert!(!forget_layout(&layouts, None, "/h"), "already gone");
        assert!(saved_layout(&layouts, &folder, "/h").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_writes_the_file() {
        let dir = std::env::temp_dir().join(format!("boo-recipe-save-{}", Id::new()));
        let recipe =
            Recipe { name: Some("w".into()), folder: "/w".into(), layout: Node::Tabs(Vec::new()), sidebar: None };
        let path = recipe.save("w", &dir).unwrap();
        assert!(path.ends_with("w.json"));
        assert_eq!(load(&path).unwrap(), recipe);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
