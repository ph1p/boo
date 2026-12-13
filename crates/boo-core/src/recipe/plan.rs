//! Turning a recipe into a workspace plan rooted at a folder.

use super::*;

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
            ratio: crate::split_tree::sane_ratio(*ratio),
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

/// `standardizing` for `/` paths. A Windows path (with `\`) drops its `.`
/// parts and resolves `..` by its components.
fn normalize(path: &str) -> String {
    if !path.contains('\\') {
        return standardizing(path);
    }
    use std::path::Component;
    let mut clean = std::path::PathBuf::new();
    for part in Path::new(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if matches!(clean.components().next_back(), Some(Component::Normal(_))) => {
                clean.pop();
            }
            other => clean.push(other),
        }
    }
    clean.to_string_lossy().into_owned()
}
