//! The snapshot conversion: live workspaces to a `SessionWindow` and back.
//!
//! Swift's side effects on restore (`ScrollbackStore.schedule`,
//! `CrashRecovery.scheduleResume`) come back as data in `Restored`; the file
//! check and the default sidebar state are passed in.

use crate::content::{ContentState, ContentType, TerminalContentState};
use crate::pane::{Pane, TabGroup, WorkspaceColor};
use crate::program_resume::ProgramResume;
use crate::session::{
    SessionAxis, SessionCrewLink, SessionFloatRect, SessionFloatingPane, SessionMinimisedPane, SessionPane,
    SessionSlot, SessionSnapshot, SessionTab, SessionTabGroup, SessionWindow, SessionWorkspace,
};
use crate::workspace::{ensure_unique_pane_ids, FloatRect, Rgb, SidebarWorkspaceState, Workspace, WorkspaceSettings};
use crate::{Id, Slot, SplitDirection};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

impl From<&TabGroup> for SessionTabGroup {
    fn from(group: &TabGroup) -> Self {
        Self {
            id: group.id,
            name: group.name.clone(),
            color: group.color.raw().to_string(),
            collapsed: group.is_collapsed,
            extra: Map::new(),
        }
    }
}

/// The live group; an unknown color becomes blue.
pub fn to_tab_group(group: &SessionTabGroup) -> TabGroup {
    TabGroup {
        id: group.id,
        name: group.name.clone(),
        color: WorkspaceColor::from_raw(&group.color).unwrap_or(WorkspaceColor::Blue),
        is_collapsed: group.collapsed,
    }
}

/// Whether a content type's state is saved with the session.
/// Plugin viewers live only for the session; a panel tab names its panel
/// and so can come back.
fn is_persistable(state: &ContentState) -> bool {
    match state {
        ContentState::PluginView(_) => state.panel().is_some(),
        _ => true,
    }
}

/// Needs a file to show anything: an empty player has nothing to play.
fn needs_file(kind: ContentType) -> bool {
    matches!(kind, ContentType::CastPlayer | ContentType::VideoPlayer)
}

/// What the session file records per terminal tab besides its content, by tab id.
#[derive(Default)]
pub struct TabExtras {
    /// The agent resume point of the tab's shell.
    pub agents: HashMap<Id, Value>,
    /// The `boo-server` terminal the tab's shell lives in.
    pub terminals: HashMap<Id, String>,
    /// The SSH host whose daemon runs the tab, for a tab on another machine.
    pub remotes: HashMap<Id, String>,
    /// The OSC 7577 token and resume command of the tab's shell.
    pub resumes: HashMap<Id, ProgramResume>,
    /// The agent that started the tab's agent (its tab id) and the name it gave it.
    pub crews: HashMap<Id, SessionCrewLink>,
}

fn session_pane(pane: &Pane, extras: &TabExtras) -> SessionPane {
    let tabs = pane
        .tabs()
        .iter()
        .map(|tab| {
            let state = &tab.state;
            let terminal = state.content_type == ContentType::Terminal;
            SessionTab {
                content_state: is_persistable(&state.content_state).then(|| state.content_state.to_value()),
                expanded_plugin_ids: Some(state.expanded_plugin_ids.iter().cloned().collect()),
                user_collapsed_section_ids: Some(state.user_collapsed_section_ids.iter().cloned().collect()),
                sidebar_section_heights: Some(state.sidebar_section_heights.clone()),
                sidebar_scroll_offsets: Some(
                    state.sidebar_scroll_offsets.iter().map(|(key, (x, y))| (key.clone(), vec![*x, *y])).collect(),
                ),
                sidebar_section_order: Some(state.sidebar_section_order.clone()),
                selected_plugin_tab_id: state.selected_plugin_tab_id.clone(),
                group_id: tab.group_id,
                scrollback_id: terminal.then_some(tab.id),
                agent: if terminal { extras.agents.get(&tab.id).cloned() } else { None },
                profile_override: if terminal { state.profile_override.clone() } else { None },
                terminal_id: if terminal { extras.terminals.get(&tab.id).cloned() } else { None },
                remote_host: if terminal { extras.remotes.get(&tab.id).cloned() } else { None },
                program_resume: if terminal { extras.resumes.get(&tab.id).cloned() } else { None },
                sidebar_visible: state.sidebar_visible,
                sidebar_width: state.sidebar_width,
                card_weight: state.card_weight,
                crew_parent: if terminal { tab.crew_parent } else { None },
                crew: if terminal { extras.crews.get(&tab.id).cloned() } else { None },
                extra: Map::new(),
            }
        })
        .collect();
    SessionPane {
        id: pane.id,
        tabs,
        active_tab_index: pane.active_tab_index().map_or(-1, |index| index as i64),
        groups: (!pane.groups().is_empty()).then(|| pane.groups().iter().map(SessionTabGroup::from).collect()),
        extra: Map::new(),
    }
}

fn session_workspace(workspace: &mut Workspace, extras: &TabExtras) -> SessionWorkspace {
    workspace.normalize_pane_state();
    // Swift writes panes in dictionary order; layout order keeps the file stable.
    let panes = workspace
        .split_tree()
        .leaf_ids()
        .iter()
        .filter_map(|id| workspace.pane(*id))
        .map(|pane| session_pane(pane, extras))
        .collect();
    // Floating and minimised panes keep their tabs like tiled ones.
    let floating_panes = workspace
        .floating_panes()
        .iter()
        .filter_map(|floating| {
            let rect = floating.rect;
            Some(SessionFloatingPane {
                pane: session_pane(workspace.pane(floating.id)?, extras),
                rect: SessionFloatRect { x: rect.x, y: rect.y, w: rect.width, h: rect.height },
                slot: floating.slot().and_then(session_slot),
            })
        })
        .collect();
    let minimised_panes = workspace
        .minimised_panes()
        .iter()
        .filter_map(|minimised| {
            Some(SessionMinimisedPane {
                pane: session_pane(workspace.pane(minimised.id)?, extras),
                slot: minimised.slot().and_then(session_slot),
            })
        })
        .collect();
    let color = workspace.custom_color;
    SessionWorkspace {
        id: workspace.id,
        folder_path: workspace.folder_path.clone(),
        custom_name: workspace.custom_name.clone(),
        color: workspace.color.raw().to_string(),
        custom_color_red: color.map(|c| c.red),
        custom_color_green: color.map(|c| c.green),
        custom_color_blue: color.map(|c| c.blue),
        is_pinned: workspace.is_pinned,
        split_tree: workspace.split_tree().clone(),
        panes,
        active_pane_id: workspace.active_pane_id(),
        floating_panes,
        minimised_panes,
        sidebar_is_visible: workspace.sidebar_state.is_visible,
        sidebar_width: workspace.sidebar_state.width,
        settings: if workspace.settings.is_empty() { None } else { serde_json::to_value(&workspace.settings).ok() },
        extra: workspace
            .sidebar_layout
            .as_ref()
            .map(|layout| Map::from_iter([(SIDEBAR_LAYOUT_KEY.to_string(), layout.to_value())]))
            .unwrap_or_default(),
    }
}

/// One window's session entry. tmux workspaces are left out (the next attach
/// shows them again); every saved workspace is normalized first. `extras`
/// records, per terminal tab id, its agent resume point, the daemon terminal
/// its shell lives in and, for a tab on another machine, the SSH host.
pub fn build_window(workspaces: &mut [Workspace], active_index: Option<usize>, extras: &TabExtras) -> SessionWindow {
    let active_id = active_index.and_then(|index| workspaces.get(index)).map(|workspace| workspace.id);
    let saved: Vec<SessionWorkspace> = workspaces
        .iter_mut()
        .filter(|workspace| workspace.tmux_window_id.is_none())
        .map(|workspace| session_workspace(workspace, extras))
        .collect();
    let requested = active_index.map_or(-1, |index| index as i64);
    let active = active_id
        .and_then(|id| saved.iter().position(|workspace| workspace.id == id))
        .map_or_else(|| requested.min(saved.len() as i64 - 1), |index| index as i64);
    SessionWindow::new(active, saved)
}

/// A single-window snapshot.
pub fn build_snapshot(
    workspaces: &mut [Workspace],
    active_index: Option<usize>,
    extras: &TabExtras,
) -> SessionSnapshot {
    SessionSnapshot::from_windows(vec![build_window(workspaces, active_index, extras)], 0)
}

/// What restoring needs from the app.
pub struct RestoreOptions<'a> {
    /// Whether a file or folder exists.
    pub exists: &'a dyn Fn(&str) -> bool,
    /// The default sidebar state, used where a workspace saved no sidebar
    /// state.
    pub default_sidebar: SidebarWorkspaceState,
}

/// Restored workspaces plus the work Swift schedules while restoring.
#[derive(Debug, Default)]
pub struct Restored {
    pub workspaces: Vec<Workspace>,
    /// (saved scrollback id, new tab id): scrollback to replay into a terminal.
    pub scrollback: Vec<(Id, Id)>,
    /// (agent resume point, new tab id): agents to resume in a terminal.
    pub agents: Vec<(Value, Id)>,
    /// (daemon terminal id, new tab id): terminals to reattach instead of spawning.
    pub terminals: Vec<(String, Id)>,
    /// (SSH host, terminal id on its daemon, new tab id): tabs to reattach through a tunnel.
    pub remotes: Vec<(String, String, Id)>,
    /// (resume token and command, new tab id): commands to run again in a terminal.
    pub resumes: Vec<(ProgramResume, Id)>,
    /// (saved parent tab id, name, new tab id): helper agents to link to their parent again.
    pub crews: Vec<(Id, String, Id)>,
}

/// The first window's workspaces.
pub fn workspaces_from_snapshot(snapshot: &SessionSnapshot, options: &RestoreOptions) -> Restored {
    let window = snapshot.all_windows().into_iter().next().unwrap_or_default();
    workspaces_from_window(&window, options)
}

/// Live workspaces from a saved window. Workspaces whose folder is gone are
/// skipped; content whose file is gone falls back to a terminal; a pane
/// missing from the file gets one terminal tab; pane ids end up unique.
pub fn workspaces_from_window(window: &SessionWindow, options: &RestoreOptions) -> Restored {
    let mut restored = Restored::default();
    for saved in &window.workspaces {
        if !(options.exists)(&saved.folder_path) {
            continue;
        }
        let workspace = restore_workspace(saved, options, &mut restored);
        restored.workspaces.push(workspace);
    }
    ensure_unique_pane_ids(&mut restored.workspaces);
    restored
}

/// Where a workspace keeps its own sidebar layout in the session file.
const SIDEBAR_LAYOUT_KEY: &str = "sidebarLayout";

fn restore_workspace(saved: &SessionWorkspace, options: &RestoreOptions, restored: &mut Restored) -> Workspace {
    let folder = saved.folder_path.as_str();
    let mut workspace = Workspace::restored(folder, saved.id, saved.split_tree.clone(), saved.active_pane_id);
    workspace.custom_name = saved.custom_name.clone();
    workspace.color = WorkspaceColor::from_raw(&saved.color).unwrap_or(WorkspaceColor::None);
    workspace.is_pinned = saved.is_pinned;
    workspace.sidebar_layout =
        saved.extra.get(SIDEBAR_LAYOUT_KEY).and_then(crate::sidebar_layout::SidebarLayout::from_value);
    workspace.settings = saved
        .settings
        .as_ref()
        .and_then(|value| serde_json::from_value::<WorkspaceSettings>(value.clone()).ok())
        .unwrap_or_default();
    if let (Some(red), Some(green), Some(blue)) =
        (saved.custom_color_red, saved.custom_color_green, saved.custom_color_blue)
    {
        workspace.custom_color = Some(Rgb::new(red, green, blue));
    }
    // Older builds could save a width of 0 from before the first layout pass.
    workspace.sidebar_state = SidebarWorkspaceState {
        is_visible: saved.sidebar_is_visible.or(options.default_sidebar.is_visible),
        width: saved.sidebar_width.filter(|width| *width > 0.0).or(options.default_sidebar.width),
    };

    // A hand-edited file may repeat a pane id; the first pane wins.
    let mut by_id: HashMap<Id, &SessionPane> = HashMap::new();
    for pane in &saved.panes {
        by_id.entry(pane.id).or_insert(pane);
    }
    for leaf in saved.split_tree.leaf_ids() {
        let mut pane = Pane::new(leaf);
        match by_id.get(&leaf).filter(|saved_pane| !saved_pane.tabs.is_empty()) {
            Some(saved_pane) => restore_tabs(&mut pane, saved_pane, folder, options, restored),
            None => {
                pane.add_tab(folder, None);
            }
        }
        workspace.restore_pane(pane);
    }
    // Out-of-layout panes restore through the same tab path, so their
    // terminals, agents and remote hosts reattach like tiled ones. A pane
    // without tabs, or with an id already taken, is dropped.
    let mut taken: HashSet<Id> = saved.split_tree.leaf_ids().into_iter().collect();
    for floating in &saved.floating_panes {
        if let Some(pane) = restore_out_of_layout_pane(&floating.pane, &mut taken, folder, options, restored) {
            let saved_rect = floating.rect;
            let rect = FloatRect { x: saved_rect.x, y: saved_rect.y, width: saved_rect.w, height: saved_rect.h };
            workspace.restore_floating_at(pane, rect, floating.slot.as_ref().and_then(restore_slot));
        }
    }
    for saved_minimised in &saved.minimised_panes {
        if let Some(pane) = restore_out_of_layout_pane(&saved_minimised.pane, &mut taken, folder, options, restored) {
            workspace.restore_minimised_pane_at(pane, saved_minimised.slot.as_ref().and_then(restore_slot));
        }
    }
    workspace.normalize_pane_state();
    workspace
}

/// A layout slot as saved; None when it names no sibling.
fn session_slot(slot: &Slot) -> Option<SessionSlot> {
    if slot.sibling_leaves.is_empty() {
        return None;
    }
    let axis = match slot.direction {
        SplitDirection::Horizontal => SessionAxis::Horizontal,
        SplitDirection::Vertical => SessionAxis::Vertical,
    };
    Some(SessionSlot { siblings: slot.sibling_leaves.clone(), axis, before: slot.is_first, ratio: slot.ratio })
}

/// A saved slot as a layout slot; None when it names no sibling or has a bad ratio.
fn restore_slot(saved: &SessionSlot) -> Option<Slot> {
    if saved.siblings.is_empty() || !saved.ratio.is_finite() {
        return None;
    }
    let direction = match saved.axis {
        SessionAxis::Horizontal => SplitDirection::Horizontal,
        SessionAxis::Vertical => SplitDirection::Vertical,
    };
    Some(Slot {
        sibling_leaves: saved.siblings.clone(),
        direction,
        ratio: saved.ratio.clamp(0.1, 0.9),
        is_first: saved.before,
    })
}

fn restore_out_of_layout_pane(
    saved: &SessionPane,
    taken: &mut HashSet<Id>,
    folder: &str,
    options: &RestoreOptions,
    restored: &mut Restored,
) -> Option<Pane> {
    if saved.tabs.is_empty() || !taken.insert(saved.id) {
        return None;
    }
    let mut pane = Pane::new(saved.id);
    restore_tabs(&mut pane, saved, folder, options, restored);
    Some(pane)
}

fn restore_tabs(pane: &mut Pane, saved: &SessionPane, folder: &str, options: &RestoreOptions, restored: &mut Restored) {
    let mut new_ids: HashMap<Id, Id> = HashMap::new();
    let mut nested: Vec<(Id, Id)> = Vec::new();
    for tab in &saved.tabs {
        let content = tab
            .content_state
            .as_ref()
            .and_then(|value| ContentState::from_value(value).ok())
            .filter(|state| is_persistable(state) && is_restorable(state, options.exists))
            .unwrap_or_else(|| {
                ContentState::Terminal(TerminalContentState {
                    working_directory: folder.to_string(),
                    ..Default::default()
                })
            });
        let kind = content.content_type();
        let terminal = kind == ContentType::Terminal;
        let index = pane.add_tab_of(kind, &restored_working_directory(&content, folder), Some(content.title()));
        pane.update_content_state(index, content, |_| None);
        let tab_id = pane.tabs()[index].id;
        if let (Some(saved_id), true) = (tab.scrollback_id, terminal) {
            restored.scrollback.push((saved_id, tab_id));
        }
        if let (Some(name), true) = (&tab.profile_override, terminal) {
            // The rule engine resolves the effective profile when the terminal registers.
            pane.set_profile(index, Some(name.clone()), None, None);
        }
        match (&tab.terminal_id, &tab.remote_host, terminal) {
            (Some(id), Some(host), true) if !host.is_empty() => {
                restored.remotes.push((host.clone(), id.clone(), tab_id));
            }
            (Some(id), _, true) => restored.terminals.push((id.clone(), tab_id)),
            _ => {}
        }
        if let (Some(resume), true) = (&tab.program_resume, terminal) {
            restored.resumes.push((resume.clone(), tab_id));
        }
        if let (Some(agent), true) = (&tab.agent, terminal) {
            restored.agents.push((agent.clone(), tab_id));
        }
        if let (Some(crew), true) = (&tab.crew, terminal) {
            restored.crews.push((crew.parent, crew.name.clone(), tab_id));
        }
        if let Some(saved_id) = tab.scrollback_id {
            new_ids.insert(saved_id, tab_id);
        }
        if let Some(parent) = tab.crew_parent {
            nested.push((parent, tab_id));
        }
        if let Some(state) = pane.tab_mut(index).map(|tab| &mut tab.state) {
            state.sidebar_visible = tab.sidebar_visible;
            state.sidebar_width = tab.sidebar_width.filter(|width| *width > 0.0);
            state.expanded_plugin_ids = tab.expanded_plugin_ids.iter().flatten().cloned().collect();
            state.user_collapsed_section_ids = tab.user_collapsed_section_ids.iter().flatten().cloned().collect();
            state.sidebar_section_heights = tab.sidebar_section_heights.clone().unwrap_or_default();
            state.sidebar_scroll_offsets = tab
                .sidebar_scroll_offsets
                .iter()
                .flatten()
                .filter_map(|(key, offset)| match offset.as_slice() {
                    [x, y] => Some((key.clone(), (*x, *y))),
                    _ => None,
                })
                .collect::<BTreeMap<_, _>>();
            state.sidebar_section_order = tab.sidebar_section_order.clone().unwrap_or_default();
            state.selected_plugin_tab_id = tab.selected_plugin_tab_id.clone();
            state.card_weight = tab.card_weight.filter(|weight| weight.is_finite() && *weight > 0.0);
        }
    }
    // Helpers nest under their saved parent again; one whose parent is gone stays a tab.
    for (parent, tab) in nested {
        if let (Some(&parent), Some(index)) = (new_ids.get(&parent), pane.index_of(tab)) {
            if let Some(live) = pane.tab_mut(index) {
                live.crew_parent = Some(parent);
            }
        }
    }
    if let Some(groups) = &saved.groups {
        let memberships: Vec<Option<Id>> = saved.tabs.iter().map(|tab| tab.group_id).collect();
        pane.restore_groups(groups.iter().map(to_tab_group).collect(), &memberships);
    }
    let last = saved.tabs.len() as i64 - 1;
    pane.set_active_tab(saved.active_tab_index.max(0).min(last) as usize);
}

/// A browser always restores; other content needs its file when it names
/// one, and a player needs one at all.
fn is_restorable(state: &ContentState, exists: &dyn Fn(&str) -> bool) -> bool {
    if matches!(state, ContentState::Browser(_)) {
        return true;
    }
    match state.file_path() {
        Some(path) => exists(&path),
        None => !needs_file(state.content_type()),
    }
}

fn restored_working_directory(state: &ContentState, folder: &str) -> String {
    match state {
        ContentState::Terminal(terminal) => terminal.working_directory.clone(),
        other => other.file_directory().unwrap_or_else(|| folder.to_string()),
    }
}

/// Index of the workspace to show after restore: the saved active one if it
/// came back, else the saved index clamped into the restored range.
pub fn resolved_active_index(window: &SessionWindow, restored_ids: &[Id]) -> usize {
    if restored_ids.is_empty() {
        return 0;
    }
    let saved = window.active_workspace_index;
    if let Some(active) = usize::try_from(saved).ok().and_then(|index| window.workspaces.get(index)) {
        if let Some(index) = restored_ids.iter().position(|id| *id == active.id) {
            return index;
        }
    }
    (saved.max(0) as usize).min(restored_ids.len() - 1)
}

/// Whether any saved workspace's folder still exists.
pub fn has_restorable_workspace(window: &SessionWindow, exists: &dyn Fn(&str) -> bool) -> bool {
    window.workspaces.iter().any(|workspace| exists(&workspace.folder_path))
}

#[cfg(test)]
mod tests;
