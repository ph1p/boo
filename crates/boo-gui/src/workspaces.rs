//! The workspace bar and the sidebar, minus the drawing: workspace summaries,
//! agent rows from `agent_inbox`, attention badges, row order, the Ctrl/Cmd+digit
//! mapping, renaming and closing a workspace.

use std::collections::HashSet;

use boo_app::Window;
use boo_core::agents::State;
use boo_core::settings::WorkspaceBranch;
use boo_core::workspace::Workspace;
use boo_core::Id;
use eframe::egui::{pos2, Rect};
use serde_json::Value;

pub mod branch;
pub mod pull_request;

use pull_request::PullRequest;

/// What the workspace bar shows of one workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceInfo {
    pub id: Id,
    pub name: String,
    /// The workspace color as 8-bit RGB; None for neutral.
    pub color: Option<[u8; 3]>,
    pub pinned: bool,
    /// The git branch it shows (see [`Branch::of`]); None outside a repository.
    pub branch: Option<Branch>,
    pub panes: usize,
    /// Every tab of the workspace, in no order.
    pub tabs: Vec<Id>,
    /// The folder it opened, for Duplicate.
    pub folder: String,
}

/// A workspace's git branch, and the folder it was read in: where the
/// branch switcher runs git.
#[derive(Clone, Debug, PartialEq)]
pub struct Branch {
    pub name: String,
    pub folder: String,
    /// Its pull request, when known (setting `pullRequestStatus`).
    pub pull_request: Option<PullRequest>,
}

impl Branch {
    /// The branch `ws` shows under the `workspaceBranch` setting: its own
    /// folder's, or with `Terminal`, outside a repository, the focused local
    /// terminal's folder's.
    pub fn of(ws: &Workspace, mode: WorkspaceBranch, git: &mut branch::Lookup) -> Option<Self> {
        // A remote shell's folder is not on this disk.
        let terminal = || {
            let tab = ws.pane(ws.terminal_pane_id())?.active_tab()?;
            tab.state.remote_session.is_none().then(|| tab.working_directory())
        };
        let folders = match mode {
            WorkspaceBranch::Off => [None, None],
            WorkspaceBranch::Folder => [Some(ws.folder_path.as_str()), None],
            WorkspaceBranch::Terminal => [Some(ws.folder_path.as_str()), terminal()],
        };
        folders
            .into_iter()
            .flatten()
            .find_map(|folder| Some(Self { name: git.git_branch(folder)?, folder: folder.into(), pull_request: None }))
    }
}

/// A branch by name alone, for test fixtures.
#[cfg(test)]
impl From<&str> for Branch {
    fn from(name: &str) -> Self {
        Self { name: name.into(), folder: String::new(), pull_request: None }
    }
}

impl WorkspaceInfo {
    pub fn of(ws: &Workspace, branch: Option<Branch>) -> Self {
        Self {
            id: ws.id,
            name: ws.display_name(),
            color: ws.resolved_color().map(|c| c.to_rgb8()),
            pinned: ws.is_pinned,
            branch,
            panes: ws.panes().len(),
            tabs: ws.panes().values().flat_map(|pane| pane.tabs().iter().map(|tab| tab.id)).collect(),
            folder: ws.folder_path.clone(),
        }
    }

    /// The pull request of its branch.
    pub fn pull_request(&self) -> Option<&PullRequest> {
        self.branch.as_ref()?.pull_request.as_ref()
    }

    /// The branch's name, for display.
    pub fn branch_name(&self) -> Option<&str> {
        self.branch.as_ref().map(|branch| branch.name.as_str())
    }
}

/// One agent as the sidebar lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentRow {
    pub tab: Id,
    /// `t1`, `t2`, ...
    pub handle: String,
    pub name: String,
    pub state: State,
    pub attention: bool,
    /// What the agent is doing or said last, for the row's second line.
    pub detail: String,
}

/// The rows of an `agent_inbox` reply; rows without a tab or a known state are skipped.
pub fn parse_agent_rows(reply: &Value) -> Vec<AgentRow> {
    let Some(items) = reply.get("items").and_then(Value::as_array) else { return Vec::new() };
    items.iter().filter_map(parse_row).collect()
}

fn parse_row(item: &Value) -> Option<AgentRow> {
    let text = |key: &str| item.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let tab = text("tab_id")?.parse().ok()?;
    let state = State::from_raw_value(text("state")?)?;
    let name = match text("name") {
        Some(name) => name.to_string(),
        None => unnamed(text("agent"), text("cwd")),
    };
    // AgentsPlugin+Crew: a working agent shows its tool, a waiting or failed one
    // its message, a finished one its reply.
    let detail = match state {
        State::Working => text("tool").map(|tool| format!("using {tool}")),
        State::NeedsInput | State::Error => text("message").map(str::to_string),
        State::Done => text("reply").or_else(|| text("message")).map(str::to_string),
    };
    Some(AgentRow {
        tab,
        handle: text("handle").unwrap_or_default().to_string(),
        name,
        state,
        attention: item.get("attention").and_then(Value::as_bool).unwrap_or(false),
        detail: detail.map(|d| first_line(&d)).unwrap_or_default(),
    })
}

/// An agent without a name: "claude in boo", after the folder it runs in.
fn unnamed(agent: Option<&str>, cwd: Option<&str>) -> String {
    let agent = agent.unwrap_or("agent");
    let folder = cwd.map(|cwd| cwd.trim_end_matches(['/', '\\'])).and_then(|cwd| cwd.rsplit(['/', '\\']).next());
    match folder {
        Some(folder) if !folder.is_empty() => format!("{agent} in {folder}"),
        _ => agent.to_string(),
    }
}

fn first_line(text: &str) -> String {
    text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default().to_string()
}

/// The number in a handle like `t12`; handles without one sort last.
fn handle_number(handle: &str) -> u64 {
    handle.trim_start_matches(|c: char| !c.is_ascii_digit()).parse().unwrap_or(u64::MAX)
}

/// The agents in `ws`: those waiting for the user first, then by handle.
pub fn rows_for(ws: &WorkspaceInfo, rows: &[AgentRow]) -> Vec<AgentRow> {
    let tabs: HashSet<Id> = ws.tabs.iter().copied().collect();
    let mut rows: Vec<AgentRow> = rows.iter().filter(|row| tabs.contains(&row.tab)).cloned().collect();
    rows.sort_by_key(|row| (!row.attention, handle_number(&row.handle), row.handle.clone()));
    rows
}

/// Per workspace, how many of its agents wait for the user.
pub fn attention_counts(workspaces: &[WorkspaceInfo], rows: &[AgentRow]) -> Vec<usize> {
    workspaces.iter().map(|ws| rows.iter().filter(|row| row.attention && ws.tabs.contains(&row.tab)).count()).collect()
}

/// The workspace Ctrl/Cmd+`digit` shows: 1..8 by position, 9 the last.
pub fn workspace_for_digit(digit: u8, count: usize) -> Option<usize> {
    match digit {
        9 => count.checked_sub(1),
        1..=8 => Some(usize::from(digit) - 1).filter(|index| *index < count),
        _ => None,
    }
}

/// A rename's custom name: trimmed, and None (the folder name) when empty.
pub fn custom_name(text: &str) -> Option<String> {
    let name = text.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// Where the window puts its parts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChromeRects {
    /// The workspace bar across the top.
    pub bar: Rect,
    pub sidebar: Option<Rect>,
    /// What is left for the panes.
    pub panes: Rect,
}

/// Splits the window: the workspace bar on top, then the sidebar (`Some(left)`
/// when shown) beside the panes. The sidebar takes at most half the width.
pub fn chrome_rects(full: Rect, bar_height: f32, sidebar_width: f32, sidebar: Option<bool>) -> ChromeRects {
    let bar_bottom = (full.top() + bar_height).min(full.bottom());
    let bar = Rect::from_min_max(full.min, pos2(full.right(), bar_bottom));
    let body = Rect::from_min_max(pos2(full.left(), bar_bottom), full.max);
    let Some(left) = sidebar else { return ChromeRects { bar, sidebar: None, panes: body } };
    let width = sidebar_width.min(body.width() / 2.0).max(0.0);
    let (side, panes) = if left {
        let split = body.left() + width;
        (
            Rect::from_min_max(body.min, pos2(split, body.bottom())),
            Rect::from_min_max(pos2(split, body.top()), body.max),
        )
    } else {
        let split = body.right() - width;
        (
            Rect::from_min_max(pos2(split, body.top()), body.max),
            Rect::from_min_max(body.min, pos2(split, body.bottom())),
        )
    };
    ChromeRects { bar, sidebar: Some(side), panes }
}

/// `path` with the home folder shown as `~`.
pub fn tilde(path: &str, home: Option<&str>) -> String {
    match home.map(|home| home.trim_end_matches(['/', '\\'])).filter(|home| !home.is_empty()) {
        Some(home) if path == home => "~".to_string(),
        Some(home) if path.starts_with(home) && path[home.len()..].starts_with(['/', '\\']) => {
            format!("~{}", &path[home.len()..])
        }
        _ => path.to_string(),
    }
}

/// Why a workspace stays open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseRefusal {
    Unknown,
    Pinned,
    /// A window keeps one workspace; closing it would close the window.
    Last,
}

/// Removes workspace `id` from `window` and keeps a neighbour active. Returns
/// the newly shown workspace when the shown one changed, for `workspace_switched`.
pub fn close_workspace(window: &mut Window, id: Id) -> Result<Option<Id>, CloseRefusal> {
    let index = window.workspaces.iter().position(|ws| ws.id == id).ok_or(CloseRefusal::Unknown)?;
    if window.workspaces[index].is_pinned {
        return Err(CloseRefusal::Pinned);
    }
    if window.workspaces.len() <= 1 {
        return Err(CloseRefusal::Last);
    }
    let shown = window.active().map(|ws| ws.id);
    window.workspaces.remove(index);
    let last = window.workspaces.len() - 1;
    window.active_workspace = Some(match window.active_workspace {
        Some(active) if active > index => active - 1,
        Some(active) => active.min(last),
        None => index.min(last),
    });
    let now = window.active().map(|ws| ws.id);
    Ok(if now != shown { now } else { None })
}

/// Sets workspace `id`'s custom name; false when no workspace has that id.
pub fn rename_workspace(window: &mut Window, id: Id, name: &str) -> bool {
    match window.workspaces.iter_mut().find(|ws| ws.id == id) {
        Some(ws) => {
            ws.custom_name = custom_name(name);
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_core::pane::WorkspaceColor;
    use boo_core::workspace::SidebarWorkspaceState;
    use serde_json::json;

    fn workspace(folder: &str) -> Workspace {
        Workspace::new(folder, SidebarWorkspaceState::default())
    }

    fn row(tab: Id, handle: &str, state: &str, attention: bool) -> Value {
        json!({ "tab_id": tab.to_string(), "handle": handle, "state": state, "attention": attention,
                "agent": "claude", "cwd": "/src/boo", "name": "" })
    }

    #[test]
    fn a_folder_outside_a_repository_borrows_the_focused_terminals_branch() {
        let root = std::env::temp_dir().join(format!("boo-branch-{}", Id::new()));
        let (plain, repo) = (root.join("plain"), root.join("repo"));
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feat/x\n").unwrap();
        let (plain_s, repo_s) = (plain.to_str().unwrap(), repo.to_str().unwrap());

        let mut ws = workspace(plain_s);
        let active = ws.active_pane_id();
        ws.pane_mut(active).unwrap().update_working_directory(0, repo_s);
        let mut git = branch::lookup().unwrap();
        let mut of = |ws: &Workspace, mode| Branch::of(ws, mode, &mut git);
        let feat_x = |folder: &str| Some(Branch { name: "feat/x".into(), folder: folder.into(), pull_request: None });
        assert_eq!(of(&ws, WorkspaceBranch::Terminal), feat_x(repo_s));
        // The workspace folder alone, which has none.
        assert_eq!(of(&ws, WorkspaceBranch::Folder), None);
        assert_eq!(of(&ws, WorkspaceBranch::Off), None);
        // A workspace in a repository keeps its own branch.
        assert_eq!(of(&workspace(repo_s), WorkspaceBranch::Folder), feat_x(repo_s));
        drop(git);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn info_takes_name_color_and_tabs() {
        let mut ws = workspace("/src/boo");
        ws.color = WorkspaceColor::Red;
        let info = WorkspaceInfo::of(&ws, None);
        assert_eq!(info.name, "boo");
        assert!(info.color.is_some());
        assert_eq!(info.tabs.len(), 1);
        assert_eq!(info.panes, 1);
        assert_eq!(WorkspaceInfo::of(&workspace("/x"), None).color, None);
    }

    #[test]
    fn rows_parse_states_names_and_details() {
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        let mut done = row(c, "t3", "done", false);
        done["name"] = json!("reviewer");
        done["reply"] = json!("\nAll green.\nmore");
        let mut working = row(a, "t1", "working", false);
        working["tool"] = json!("Bash");
        let reply = json!({ "ok": true, "items": [
            working, row(b, "t2", "needs-input", true), done,
            { "tab_id": "nope", "state": "done" }, { "tab_id": a.to_string(), "state": "sleeping" },
        ]});
        let rows = parse_agent_rows(&reply);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].state, State::Working);
        assert_eq!(rows[0].name, "claude in boo");
        assert_eq!(rows[0].detail, "using Bash");
        assert_eq!(rows[1].state, State::NeedsInput);
        assert!(rows[1].attention);
        assert_eq!(rows[2].name, "reviewer");
        assert_eq!(rows[2].detail, "All green.");
        assert!(parse_agent_rows(&json!({ "ok": false })).is_empty());
    }

    #[test]
    fn unnamed_agents_take_their_folder() {
        assert_eq!(unnamed(Some("codex"), Some("/a/b/")), "codex in b");
        assert_eq!(unnamed(None, Some("C:\\work\\boo")), "agent in boo");
        assert_eq!(unnamed(Some("claude"), None), "claude");
        assert_eq!(unnamed(Some("claude"), Some("/")), "claude");
    }

    #[test]
    fn rows_for_filters_and_orders() {
        let mut one = WorkspaceInfo::of(&workspace("/one"), None);
        let (a, b, c, other) = (Id::new(), Id::new(), Id::new(), Id::new());
        one.tabs = vec![a, b, c];
        let reply = json!({ "items": [
            row(a, "t10", "working", false), row(b, "t2", "working", false),
            row(c, "t11", "needs-input", true), row(other, "t1", "error", true),
        ]});
        let rows = parse_agent_rows(&reply);
        let handles: Vec<_> = rows_for(&one, &rows).into_iter().map(|r| r.handle).collect();
        assert_eq!(handles, ["t11", "t2", "t10"]);

        let mut two = WorkspaceInfo::of(&workspace("/two"), None);
        two.tabs = vec![other];
        assert_eq!(attention_counts(&[one, two, WorkspaceInfo::of(&workspace("/3"), None)], &rows), [1, 1, 0]);
    }

    #[test]
    fn chrome_splits_bar_sidebar_and_panes() {
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 600.0));
        let none = chrome_rects(full, 28.0, 240.0, None);
        assert_eq!(none.bar, Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 28.0)));
        assert_eq!(none.sidebar, None);
        assert_eq!(none.panes, Rect::from_min_max(pos2(0.0, 28.0), pos2(1000.0, 600.0)));

        let right = chrome_rects(full, 28.0, 240.0, Some(false));
        assert_eq!(right.sidebar, Some(Rect::from_min_max(pos2(760.0, 28.0), pos2(1000.0, 600.0))));
        assert_eq!(right.panes, Rect::from_min_max(pos2(0.0, 28.0), pos2(760.0, 600.0)));

        let left = chrome_rects(full, 28.0, 240.0, Some(true));
        assert_eq!(left.sidebar, Some(Rect::from_min_max(pos2(0.0, 28.0), pos2(240.0, 600.0))));
        assert_eq!(left.panes, Rect::from_min_max(pos2(240.0, 28.0), pos2(1000.0, 600.0)));

        // A narrow window keeps half for the panes.
        let narrow = Rect::from_min_max(pos2(0.0, 0.0), pos2(300.0, 600.0));
        assert_eq!(chrome_rects(narrow, 28.0, 240.0, Some(false)).panes.width(), 150.0);
    }

    #[test]
    fn home_shows_as_tilde() {
        assert_eq!(tilde("/Users/me/src", Some("/Users/me")), "~/src");
        assert_eq!(tilde("/Users/me", Some("/Users/me/")), "~");
        assert_eq!(tilde("/Users/meow", Some("/Users/me")), "/Users/meow");
        assert_eq!(tilde("C:\\Users\\me\\src", Some("C:\\Users\\me")), "~\\src");
        assert_eq!(tilde("/tmp", None), "/tmp");
    }

    #[test]
    fn digits_pick_workspaces() {
        assert_eq!(workspace_for_digit(1, 3), Some(0));
        assert_eq!(workspace_for_digit(3, 3), Some(2));
        assert_eq!(workspace_for_digit(4, 3), None);
        assert_eq!(workspace_for_digit(9, 3), Some(2));
        assert_eq!(workspace_for_digit(9, 12), Some(11));
        assert_eq!(workspace_for_digit(8, 12), Some(7));
        assert_eq!(workspace_for_digit(9, 0), None);
        assert_eq!(workspace_for_digit(0, 3), None);
    }

    #[test]
    fn renames_trim_and_reset() {
        let ws = workspace("/src/boo");
        let id = ws.id;
        let mut window = Window::new(vec![ws], Some(0));
        assert!(rename_workspace(&mut window, id, "  api  "));
        assert_eq!(window.workspaces[0].display_name(), "api");
        assert!(rename_workspace(&mut window, id, "   "));
        assert_eq!(window.workspaces[0].custom_name, None);
        assert_eq!(window.workspaces[0].display_name(), "boo");
        assert!(!rename_workspace(&mut window, Id::new(), "x"));
    }

    #[test]
    fn closing_keeps_a_neighbour_shown() {
        let all: Vec<Workspace> = ["/a", "/b", "/c"].into_iter().map(workspace).collect();
        let ids: Vec<Id> = all.iter().map(|ws| ws.id).collect();

        // Closing a background workspace before the shown one keeps it shown.
        let mut window = Window::new(all.clone(), Some(2));
        assert_eq!(close_workspace(&mut window, ids[0]), Ok(None));
        assert_eq!(window.active().map(|ws| ws.id), Some(ids[2]));

        // Closing the shown last workspace shows the one before it.
        let mut window = Window::new(all.clone(), Some(2));
        assert_eq!(close_workspace(&mut window, ids[2]), Ok(Some(ids[1])));

        // Closing the shown first workspace shows the next.
        let mut window = Window::new(all.clone(), Some(0));
        assert_eq!(close_workspace(&mut window, ids[0]), Ok(Some(ids[1])));
        assert_eq!(window.active_workspace, Some(0));

        let mut pinned = all.clone();
        pinned[1].is_pinned = true;
        let mut window = Window::new(pinned, Some(0));
        assert_eq!(close_workspace(&mut window, ids[1]), Err(CloseRefusal::Pinned));
        assert_eq!(close_workspace(&mut window, Id::new()), Err(CloseRefusal::Unknown));

        let mut window = Window::new(vec![all[0].clone()], Some(0));
        assert_eq!(close_workspace(&mut window, ids[0]), Err(CloseRefusal::Last));
        assert_eq!(window.workspaces.len(), 1);
    }
}
