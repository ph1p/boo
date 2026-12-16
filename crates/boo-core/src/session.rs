//! The session snapshot types: the shape of `~/.boo/session.json`.
//!
//! Fields Swift keeps optional are `Option` here and left out when `None`, as
//! Swift's synthesized `Codable` does. Parts whose Swift types are not ported
//! yet (tab content, agent resume points, workspace settings, orchestrator,
//! quick terminal, window placement) stay raw JSON, and keys this port does not
//! know are kept in `extra`, so a load and save loses nothing.

use crate::program_resume::ProgramResume;
use crate::{Id, SplitTree};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTab {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_state: Option<Value>,
    #[serde(rename = "expandedPluginIDs", skip_serializing_if = "Option::is_none")]
    pub expanded_plugin_ids: Option<Vec<String>>,
    #[serde(rename = "userCollapsedSectionIDs", skip_serializing_if = "Option::is_none")]
    pub user_collapsed_section_ids: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_section_heights: Option<BTreeMap<String, f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_scroll_offsets: Option<BTreeMap<String, Vec<f64>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_section_order: Option<BTreeMap<String, Vec<String>>>,
    #[serde(rename = "selectedPluginTabID", skip_serializing_if = "Option::is_none")]
    pub selected_plugin_tab_id: Option<String>,
    #[serde(rename = "groupID", skip_serializing_if = "Option::is_none")]
    pub group_id: Option<Id>,
    /// Id the tab's scrollback was saved under on quit.
    #[serde(rename = "scrollbackID", skip_serializing_if = "Option::is_none")]
    pub scrollback_id: Option<Id>,
    /// The agent running in the tab when the session was saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<Value>,
    /// The profile picked by hand for the tab.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_override: Option<String>,
    /// The `boo-server` terminal running the tab's shell, so a later start can reattach to it.
    #[serde(rename = "terminalID", default, skip_serializing_if = "Option::is_none")]
    pub terminal_id: Option<String>,
    /// The SSH host whose `boo-server` runs the tab (`terminalID` is a terminal of that server).
    #[serde(rename = "remoteHost", default, skip_serializing_if = "Option::is_none")]
    pub remote_host: Option<String>,
    /// The OSC 7577 token of the tab's shell and the command it asked to resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_resume: Option<ProgramResume>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_visible: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_width: Option<f64>,
    /// A panel card's share of its pane's height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_weight: Option<f64>,
    /// A helper's tab: the saved id (`scrollbackID`) of the pane tab it is nested under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crew_parent: Option<Id>,
    /// The agent that started the tab's agent, and the name it gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crew: Option<SessionCrewLink>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A helper agent's tie to the agent that started it (see `agents/crew.rs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCrewLink {
    /// The saved id (`scrollbackID`) of the parent's tab.
    pub parent: Id,
    pub name: String,
}

impl SessionTab {
    /// Working directory of a terminal tab (`{"terminal": {"_0": {"workingDirectory": …}}}`).
    pub fn working_directory(&self) -> Option<&str> {
        self.content_state.as_ref()?.get("terminal")?.get("_0")?.get("workingDirectory")?.as_str()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTabGroup {
    pub id: Id,
    pub name: String,
    /// A `WorkspaceColor` raw value.
    pub color: String,
    pub collapsed: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPane {
    pub id: Id,
    pub tabs: Vec<SessionTab>,
    pub active_tab_index: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<SessionTabGroup>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Where a floating pane sits: fractions (0 to 1) of the pane area.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionFloatRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Split axis of a saved slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionAxis {
    /// Side by side.
    Horizontal,
    /// Top and bottom.
    Vertical,
}

/// Where a hidden pane sat in the split tree: it shared a split with the
/// subtree made of `siblings`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSlot {
    /// Leaves of the subtree it shared its split with.
    pub siblings: Vec<Id>,
    pub axis: SessionAxis,
    /// Whether it was the first (left or top) child.
    pub before: bool,
    pub ratio: f64,
}

/// A pane folded away, with its tabs (flattened: older files hold a bare pane).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMinimisedPane {
    #[serde(flatten)]
    pub pane: SessionPane,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<SessionSlot>,
}

/// A pane floating above the layout, with its tabs. Lists keep z order,
/// bottom first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionFloatingPane {
    pub pane: SessionPane,
    pub rect: SessionFloatRect,
    /// Where it sat in the split tree, for docking it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<SessionSlot>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionWorkspace {
    pub id: Id,
    pub folder_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_name: Option<String>,
    /// A `WorkspaceColor` raw value.
    pub color: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_color_red: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_color_green: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_color_blue: Option<f64>,
    pub is_pinned: bool,
    pub split_tree: SplitTree,
    pub panes: Vec<SessionPane>,
    #[serde(rename = "activePaneID")]
    pub active_pane_id: Id,
    /// Panes floating above the layout (not in `split_tree` or `panes`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub floating_panes: Vec<SessionFloatingPane>,
    /// Panes folded away, in the order they were minimised.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub minimised_panes: Vec<SessionMinimisedPane>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_is_visible: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_width: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SessionWorkspace {
    pub fn pane(&self, id: Id) -> Option<&SessionPane> {
        self.panes
            .iter()
            .chain(self.floating_panes.iter().map(|floating| &floating.pane))
            .chain(self.minimised_panes.iter().map(|minimised| &minimised.pane))
            .find(|pane| pane.id == id)
    }
}

/// One main window: its workspaces plus window chrome.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionWindow {
    pub active_workspace_index: i64,
    pub workspaces: Vec<SessionWorkspace>,
    /// Non-fullscreen frame in screen coordinates: `[x, y, width, height]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame: Option<Vec<f64>>,
    #[serde(rename = "screenID", skip_serializing_if = "Option::is_none")]
    pub screen_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen_frame: Option<Vec<f64>>,
    /// Where the window lived before macOS moved it off an unplugged display.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home_placement: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_full_screen: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_is_visible: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_width: Option<f64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SessionWindow {
    pub fn new(active_workspace_index: i64, workspaces: Vec<SessionWorkspace>) -> Self {
        SessionWindow { active_workspace_index, workspaces, ..Default::default() }
    }

    /// `frame` as `[x, y, width, height]` when it has four values and a size.
    pub fn frame_rect(&self) -> Option<crate::Rect> {
        match self.frame.as_deref()? {
            [x, y, width, height] if *width > 0.0 && *height > 0.0 => Some(crate::Rect::new(*x, *y, *width, *height)),
            _ => None,
        }
    }
}

/// The quick terminal's tabs, as Swift's `QuickTerminalSession` stores them
/// under `quickTerminal`: each tab's directory and the selected tab.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickTerminalSession {
    #[serde(default)]
    pub tabs: Vec<String>,
    #[serde(default)]
    pub active_index: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A pane shown in a window of its own (`detachedPanes`, Rust port only;
/// Swift's `Codable` ignores the key). The pane itself, with its tabs and
/// their directories, stays in its workspace's `panes`; this only marks it
/// detached and remembers where its window was.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionDetachedPane {
    #[serde(rename = "paneID")]
    pub pane_id: Id,
    #[serde(rename = "workspaceID")]
    pub workspace_id: Id,
    /// The window's outer position and inner size in logical points:
    /// `[x, y, width, height]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame: Option<Vec<f64>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SessionDetachedPane {
    /// `frame` as `[x, y, width, height]` when it has four values and a size.
    pub fn frame_rect(&self) -> Option<crate::Rect> {
        match self.frame.as_deref()? {
            [x, y, width, height] if *width > 0.0 && *height > 0.0 => Some(crate::Rect::new(*x, *y, *width, *height)),
            _ => None,
        }
    }
}

/// The windows beside the main ones a snapshot keeps: the quick terminal and
/// the detached panes. The app holds them from load to save; a frontend
/// reads them to reopen the windows and writes them as they change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SideWindows {
    pub quick_terminal: Option<QuickTerminalSession>,
    pub detached_panes: Vec<SessionDetachedPane>,
}

/// The session file. Version 2 stores every window in `windows`; the top-level
/// `activeWorkspaceIndex`/`workspaces` mirror the key window so older builds
/// (version 1, no `windows`) still restore something.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    pub active_workspace_index: i64,
    pub workspaces: Vec<SessionWorkspace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows: Option<Vec<SessionWindow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_window_index: Option<i64>,
    /// The orchestrator conversation (Swift), kept raw.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orchestrator: Option<Value>,
    /// The quick terminal's tabs ([`QuickTerminalSession`]); raw, so a
    /// shape this port cannot read still survives a load and save.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quick_terminal: Option<Value>,
    /// Panes shown in windows of their own (Rust port only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detached_panes: Option<Vec<SessionDetachedPane>>,
    /// The Recently Closed tabs, panes and workspaces (Rust port only);
    /// raw, read through `closed::ClosedItems::from_value`.
    #[serde(rename = "recentlyClosed", skip_serializing_if = "Option::is_none")]
    pub recently_closed: Option<Value>,
    /// Each crew's board of cards (Rust port only); raw, read through
    /// `agents::Boards::restore`, so a bad board cannot spoil the session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boards: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SessionSnapshot {
    /// Version 1 snapshot: a single window in the legacy fields.
    pub fn new(active_workspace_index: i64, workspaces: Vec<SessionWorkspace>) -> Self {
        SessionSnapshot { active_workspace_index, workspaces, ..Default::default() }
    }

    /// Version 2 snapshot of `windows` with the legacy mirror of the key window.
    /// Windows that lost every workspace (closing) only survive when nothing
    /// else does.
    pub fn from_windows(windows: Vec<SessionWindow>, key_window_index: usize) -> Self {
        let non_empty: Vec<(usize, SessionWindow)> =
            windows.iter().cloned().enumerate().filter(|(_, window)| !window.workspaces.is_empty()).collect();
        let kept = if non_empty.is_empty() { windows.into_iter().enumerate().take(1).collect() } else { non_empty };
        let key = kept.iter().position(|(offset, _)| *offset == key_window_index).unwrap_or(0);
        let all: Vec<SessionWindow> = kept.into_iter().map(|(_, window)| window).collect();
        let mirror = all.get(key);
        SessionSnapshot {
            active_workspace_index: mirror.map_or(0, |window| window.active_workspace_index),
            workspaces: mirror.map(|window| window.workspaces.clone()).unwrap_or_default(),
            version: Some(2),
            key_window_index: Some(key as i64),
            windows: Some(all),
            ..Default::default()
        }
    }

    /// Every saved window; a version 1 file is a single window.
    pub fn all_windows(&self) -> Vec<SessionWindow> {
        match &self.windows {
            Some(windows) if !windows.is_empty() => windows.clone(),
            _ => vec![SessionWindow::new(self.active_workspace_index, self.workspaces.clone())],
        }
    }

    /// The quick terminal and the detached panes. An unreadable
    /// `quickTerminal` counts as none.
    pub fn side_windows(&self) -> SideWindows {
        SideWindows {
            quick_terminal: self.quick_terminal.as_ref().and_then(|value| serde_json::from_value(value.clone()).ok()),
            detached_panes: self.detached_panes.clone().unwrap_or_default(),
        }
    }

    /// Stores `side` in `quickTerminal` and `detachedPanes`; empty parts are left out.
    pub fn set_side_windows(&mut self, side: &SideWindows) {
        self.quick_terminal = side.quick_terminal.as_ref().and_then(|session| serde_json::to_value(session).ok());
        self.detached_panes = (!side.detached_panes.is_empty()).then(|| side.detached_panes.clone());
    }

    /// Index into `all_windows` of the window to make key.
    pub fn resolved_key_window_index(&self) -> usize {
        let count = self.windows.as_ref().filter(|windows| !windows.is_empty()).map_or(1, Vec::len);
        (self.key_window_index.unwrap_or(0).max(0) as usize).min(count - 1)
    }
}

/// `~/.boo/session.json` (or `BOO_SESSION_FILE`, for tests and tools).
pub fn default_path(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if let Some(path) = env("BOO_SESSION_FILE").filter(|path| !path.is_empty()) {
        return Some(PathBuf::from(path));
    }
    Some(crate::path::boo_dir(env)?.join("session.json"))
}

#[derive(Debug)]
pub enum LoadError {
    Io(std::io::Error),
    Json(serde_json::Error),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Io(error) => write!(f, "cannot read session: {error}"),
            LoadError::Json(error) => write!(f, "cannot decode session: {error}"),
        }
    }
}

impl std::error::Error for LoadError {}

/// Reads a session file.
pub fn load(path: &Path) -> Result<SessionSnapshot, LoadError> {
    let data = std::fs::read(path).map_err(LoadError::Io)?;
    serde_json::from_slice(&data).map_err(LoadError::Json)
}

/// Writes a session file atomically: a temporary file beside it, then a rename.
pub fn save(snapshot: &SessionSnapshot, path: &Path) -> std::io::Result<()> {
    let data = serde_json::to_vec(snapshot).map_err(std::io::Error::other)?;
    save_bytes(&data, path)
}

/// Writes already serialized session `data` to `path` the way [`save`] does:
/// through a temporary file, so a crash mid-write keeps the old file.
pub fn save_bytes(data: &[u8], path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    write_private(&temporary, data)?;
    std::fs::rename(&temporary, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

/// Writes `data` readable by the owner only: the session holds resume commands.
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(name: &str) -> SessionWorkspace {
        let pane = Id::new();
        SessionWorkspace {
            id: Id::new(),
            folder_path: format!("/tmp/{name}"),
            custom_name: Some(name.into()),
            color: "none".into(),
            custom_color_red: None,
            custom_color_green: None,
            custom_color_blue: None,
            is_pinned: false,
            split_tree: SplitTree::Leaf(pane),
            panes: vec![SessionPane {
                id: pane,
                tabs: vec![SessionTab::default()],
                active_tab_index: 0,
                groups: None,
                extra: Map::new(),
            }],
            active_pane_id: pane,
            floating_panes: Vec::new(),
            minimised_panes: Vec::new(),
            sidebar_is_visible: None,
            sidebar_width: None,
            settings: None,
            extra: Map::new(),
        }
    }

    /// Numbers compared as f64: Swift writes 265, this port 265.0.
    fn normalized(value: &Value) -> Value {
        match value {
            Value::Number(number) => number.as_f64().map_or(Value::Null, |n| n.into()),
            Value::Array(items) => Value::Array(items.iter().map(normalized).collect()),
            Value::Object(object) => {
                Value::Object(object.iter().map(|(key, value)| (key.clone(), normalized(value))).collect())
            }
            other => other.clone(),
        }
    }

    const SWIFT_SESSION: &str = r#"{"version":2,"activeWorkspaceIndex":0,"workspaces":[{"id":"E70E80A5-A63D-4A4D-89F6-5A15A0D84B95","folderPath":"\/Users\/me\/dev","panes":[{"id":"28DB4FCC-484B-4FDD-B5FC-F6686951411D","tabs":[{"contentState":{"terminal":{"_0":{"workingDirectory":"\/Users\/me\/dev\/boo"}}},"sidebarScrollOffsets":{"files":[0,12.5]},"expandedPluginIDs":[],"sidebarSectionHeights":{},"userCollapsedSectionIDs":[],"scrollbackID":"7F9A72C0-01C4-450F-B28C-1E5FADE3C3B6","sidebarSectionOrder":{},"agent":{"kind":"claude","sessionID":"abc"}}],"activeTabIndex":0,"groups":[{"id":"0CC91C11-5550-4577-AFA7-040F603B050C","name":"crew","color":"blue","collapsed":false}]}],"splitTree":{"type":"leaf","id":"28DB4FCC-484B-4FDD-B5FC-F6686951411D"},"activePaneID":"28DB4FCC-484B-4FDD-B5FC-F6686951411D","sidebarIsVisible":true,"color":"none","sidebarWidth":265,"customName":"boo","isPinned":false,"futureField":[1,2]}],"windows":[{"activeWorkspaceIndex":0,"workspaces":[],"frame":[10,20,800,600],"isFullScreen":false}],"keyWindowIndex":0,"quickTerminal":{"tabs":[]}}"#;

    #[test]
    fn decodes_swift_session_and_round_trips_losslessly() {
        let snapshot: SessionSnapshot = serde_json::from_str(SWIFT_SESSION).unwrap();
        let workspace = &snapshot.workspaces[0];
        assert_eq!(workspace.custom_name.as_deref(), Some("boo"));
        assert_eq!(workspace.sidebar_width, Some(265.0));
        assert_eq!(workspace.extra["futureField"], serde_json::json!([1, 2]));
        let tab = &workspace.panes[0].tabs[0];
        assert_eq!(tab.working_directory(), Some("/Users/me/dev/boo"));
        assert_eq!(tab.scrollback_id.unwrap().to_string(), "7F9A72C0-01C4-450F-B28C-1E5FADE3C3B6");
        assert_eq!(workspace.panes[0].groups.as_ref().unwrap()[0].name, "crew");
        assert!(workspace.split_tree.contains(workspace.active_pane_id));
        assert_eq!(
            snapshot.windows.as_ref().unwrap()[0].frame_rect(),
            Some(crate::Rect::new(10.0, 20.0, 800.0, 600.0))
        );

        let original: Value = serde_json::from_str(SWIFT_SESSION).unwrap();
        let encoded = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(normalized(&encoded), normalized(&original));
    }

    #[test]
    fn leaves_out_absent_optionals() {
        let json = serde_json::to_value(SessionSnapshot::new(0, vec![])).unwrap();
        assert_eq!(json, serde_json::json!({"activeWorkspaceIndex": 0, "workspaces": []}));
    }

    #[test]
    fn version_one_file_is_one_window() {
        let snapshot = SessionSnapshot::new(1, vec![workspace("a"), workspace("b")]);
        let windows = snapshot.all_windows();
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].active_workspace_index, 1);
        assert_eq!(windows[0].workspaces.len(), 2);
        assert_eq!(snapshot.resolved_key_window_index(), 0);
    }

    #[test]
    fn from_windows_drops_empty_windows_and_mirrors_the_key_window() {
        let empty = SessionWindow::new(0, vec![]);
        let first = SessionWindow::new(0, vec![workspace("a")]);
        let second = SessionWindow::new(1, vec![workspace("b"), workspace("c")]);
        let snapshot = SessionSnapshot::from_windows(vec![first, empty.clone(), second], 2);
        assert_eq!(snapshot.windows.as_ref().unwrap().len(), 2);
        assert_eq!(snapshot.key_window_index, Some(1));
        assert_eq!(snapshot.version, Some(2));
        assert_eq!(snapshot.active_workspace_index, 1);
        assert_eq!(snapshot.workspaces[0].custom_name.as_deref(), Some("b"));

        // Key window dropped: the first kept window becomes key.
        let first = SessionWindow::new(0, vec![workspace("a")]);
        let snapshot = SessionSnapshot::from_windows(vec![first, empty.clone()], 1);
        assert_eq!(snapshot.key_window_index, Some(0));

        // Only empty windows: the first one survives.
        let snapshot = SessionSnapshot::from_windows(vec![empty.clone(), empty], 1);
        assert_eq!(snapshot.windows.as_ref().unwrap().len(), 1);
        assert_eq!(snapshot.key_window_index, Some(0));
        assert!(snapshot.workspaces.is_empty());
    }

    #[test]
    fn resolved_key_window_index_is_clamped() {
        let mut snapshot = SessionSnapshot::from_windows(vec![SessionWindow::new(0, vec![workspace("a")]); 2], 0);
        snapshot.key_window_index = Some(7);
        assert_eq!(snapshot.resolved_key_window_index(), 1);
        snapshot.key_window_index = Some(-3);
        assert_eq!(snapshot.resolved_key_window_index(), 0);
    }

    #[test]
    fn side_windows_round_trip() {
        let pane = Id::new();
        let workspace_id = Id::new();
        let side = SideWindows {
            quick_terminal: Some(QuickTerminalSession {
                tabs: vec!["/tmp/q".into()],
                active_index: 0,
                extra: Map::new(),
            }),
            detached_panes: vec![SessionDetachedPane {
                pane_id: pane,
                workspace_id,
                frame: Some(vec![10.0, 20.0, 640.0, 480.0]),
                extra: Map::new(),
            }],
        };
        let mut snapshot = SessionSnapshot::from_windows(vec![SessionWindow::new(0, vec![workspace("a")])], 0);
        snapshot.set_side_windows(&side);
        let json = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(json["quickTerminal"], serde_json::json!({"tabs": ["/tmp/q"], "activeIndex": 0}));
        assert_eq!(
            json["detachedPanes"],
            serde_json::json!([{"paneID": pane.to_string(), "workspaceID": workspace_id.to_string(), "frame": [10.0, 20.0, 640.0, 480.0]}])
        );
        let decoded: SessionSnapshot = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, snapshot);
        assert_eq!(decoded.side_windows(), side);
        assert_eq!(
            decoded.side_windows().detached_panes[0].frame_rect(),
            Some(crate::Rect::new(10.0, 20.0, 640.0, 480.0))
        );

        // Nothing to keep: both keys are left out.
        snapshot.set_side_windows(&SideWindows::default());
        let json = serde_json::to_value(&snapshot).unwrap();
        assert!(json.get("quickTerminal").is_none() && json.get("detachedPanes").is_none());
    }

    #[test]
    fn files_without_side_windows_load() {
        // Swift's file: no `detachedPanes`, and a `quickTerminal` without `activeIndex`.
        let snapshot: SessionSnapshot = serde_json::from_str(SWIFT_SESSION).unwrap();
        let side = snapshot.side_windows();
        assert_eq!(side.quick_terminal.map(|quick| (quick.tabs, quick.active_index)), Some((vec![], 0)));
        assert!(side.detached_panes.is_empty());

        let old = serde_json::json!({"activeWorkspaceIndex": 0, "workspaces": []});
        let snapshot: SessionSnapshot = serde_json::from_value(old).unwrap();
        assert_eq!(snapshot.side_windows(), SideWindows::default());

        // An unreadable quick terminal counts as none but stays in the file.
        let odd = serde_json::json!({"activeWorkspaceIndex": 0, "workspaces": [], "quickTerminal": 7});
        let snapshot: SessionSnapshot = serde_json::from_value(odd.clone()).unwrap();
        assert_eq!(snapshot.side_windows().quick_terminal, None);
        assert_eq!(serde_json::to_value(&snapshot).unwrap(), odd);
    }

    #[test]
    fn save_then_load() {
        let dir = std::env::temp_dir().join(format!("boo-core-session-{}", Id::new()));
        let path = dir.join("session.json");
        let snapshot = SessionSnapshot::from_windows(vec![SessionWindow::new(0, vec![workspace("a")])], 0);
        save(&snapshot, &path).unwrap();
        assert_eq!(load(&path).unwrap(), snapshot);
        assert!(matches!(load(&dir.join("missing.json")), Err(LoadError::Io(_))));
        std::fs::write(&path, "{").unwrap();
        assert!(matches!(load(&path), Err(LoadError::Json(_))));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn default_path_prefers_override_then_home() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string())
        };
        assert_eq!(default_path(&env(&[("BOO_SESSION_FILE", "/x.json")])), Some(PathBuf::from("/x.json")));
        assert_eq!(default_path(&env(&[("HOME", "/h")])), Some(Path::new("/h").join(".boo").join("session.json")));
        assert_eq!(default_path(&env(&[])), None);
    }

    /// The live session of this machine, when there is one: decodes and
    /// survives a round trip.
    #[test]
    fn real_session_round_trips() {
        let Some(path) = default_path(&|key| std::env::var(key).ok()).filter(|path| path.exists()) else { return };
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        let snapshot: SessionSnapshot = serde_json::from_str(&text).expect("session.json decodes");
        let original: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(normalized(&serde_json::to_value(&snapshot).unwrap()), normalized(&original));
    }
}
