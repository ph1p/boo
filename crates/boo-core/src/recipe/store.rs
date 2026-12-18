//! Recipe files on disk: listing, loading, saving, and per-folder layouts.

use super::*;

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

    pub(super) fn to_json(&self) -> Value {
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
    let base = name.trim().replace(['/', '\\', ':'], "-");
    let base = base.trim_start_matches('.');
    format!("{}.json", if base.is_empty() { "recipe" } else { base })
}
