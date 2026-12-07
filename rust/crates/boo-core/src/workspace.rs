//! Port of `Workspace.swift`, `WorkspaceGroup.swift` and
//! `WorkspaceSettings.swift`: a workspace's panes and layout, the groups
//! workspaces form, and the settings one workspace overrides.
//!
//! What Swift reads from `AppSettings` (the default sidebar state, the
//! new-tab cwd mode, the global sidebar position) is passed in here.

use crate::pane::{Pane, TerminalProgress, WorkspaceColor};
use crate::{path, Id, PaneDirection, Rect, Size, Slot, SplitDirection, SplitTree};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Sidebar visibility and width one workspace (or tab) overrides; `None`
/// uses the global value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SidebarWorkspaceState {
    pub is_visible: Option<bool>,
    pub width: Option<f64>,
}

/// An sRGB color with components 0–1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
}

impl Rgb {
    pub fn new(red: f64, green: f64, blue: f64) -> Self {
        Self { red, green, blue }
    }

    /// A preset's color.
    pub fn of(color: WorkspaceColor) -> Option<Self> {
        color.rgb().map(|(r, g, b)| Self::new(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0))
    }

    /// Parses "#RRGGBB" or "RRGGBB" (spaces and tabs around it are ignored).
    pub fn from_hex(hex: &str) -> Option<Self> {
        let trimmed = hex.trim_matches([' ', '\t']);
        let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);
        if digits.chars().count() != 6 {
            return None;
        }
        let value = u32::from_str_radix(digits, 16).ok()?;
        let channel = |shift: u32| f64::from((value >> shift) & 0xFF) / 255.0;
        Some(Self::new(channel(16), channel(8), channel(0)))
    }

    /// "#RRGGBB", components clamped to 0–1.
    pub fn hex_string(&self) -> String {
        let channel = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02X}{:02X}{:02X}", channel(self.red), channel(self.green), channel(self.blue))
    }
}

// MARK: - Workspace settings

/// Settings one workspace overrides. Every `None` field inherits the global
/// settings. JSON matches Swift's `Codable` (camelCase, nil keys left out).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSettings {
    /// Profile for tabs no rule claims; wins over the global default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_profile: Option<String>,
    /// Sidebar plugin tab shown until one is picked in this window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_default_tab: Option<String>,
    /// `SidebarPosition` raw value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_position: Option<i64>,
    /// `TabOverflowMode` raw value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_overflow_mode: Option<i64>,
    /// `VerticalTabSide` raw value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vertical_tab_side: Option<i64>,
    /// Status bar segments hidden in this workspace. When set, it replaces
    /// the global visibility of every segment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_bar_hidden_segments: Option<Vec<String>>,
    /// Terminal theme of this workspace's tabs (a profile's theme still wins).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme_name: Option<String>,
    /// Replaces `theme_name` while Boo follows a light system appearance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_theme_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
}

impl WorkspaceSettings {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Whether the two settings draw the same terminal (theme, light theme,
    /// font and size; Swift's `SurfaceStyle` without a profile).
    pub fn same_surface_look(&self, other: &Self) -> bool {
        self.theme_name == other.theme_name
            && self.light_theme_name == other.light_theme_name
            && self.font_name == other.font_name
            && self.font_size == other.font_size
    }

    /// Hides or shows one status bar segment in this workspace.
    pub fn set_segment(&mut self, id: &str, hidden: bool) {
        let mut list: Vec<String> =
            self.status_bar_hidden_segments.take().unwrap_or_default().into_iter().filter(|s| s != id).collect();
        if hidden {
            list.push(id.to_string());
        }
        self.status_bar_hidden_segments = Some(list);
    }
}

/// The settings a window uses while a workspace is active: the workspace's
/// value where it has one, else the global one. `P` and `M` are the sidebar
/// position and tab overflow mode enums, built from their Swift raw values.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveSettings<P, M> {
    pub sidebar_position: P,
    pub tab_overflow_mode: M,
    /// None: every segment follows its global toggle.
    pub status_bar_hidden_segments: Option<BTreeSet<String>>,
    pub sidebar_default_tab: Option<String>,
}

impl<P: TryFrom<i64>, M: TryFrom<i64>> EffectiveSettings<P, M> {
    /// An unknown raw value inherits the global setting.
    pub fn resolve(workspace: Option<&WorkspaceSettings>, sidebar_position: P, tab_overflow_mode: M) -> Self {
        Self {
            sidebar_position: workspace
                .and_then(|w| w.sidebar_position)
                .and_then(|raw| P::try_from(raw).ok())
                .unwrap_or(sidebar_position),
            tab_overflow_mode: workspace
                .and_then(|w| w.tab_overflow_mode)
                .and_then(|raw| M::try_from(raw).ok())
                .unwrap_or(tab_overflow_mode),
            status_bar_hidden_segments: workspace
                .and_then(|w| w.status_bar_hidden_segments.as_ref())
                .map(|segments| segments.iter().cloned().collect()),
            sidebar_default_tab: workspace.and_then(|w| w.sidebar_default_tab.clone()),
        }
    }
}

// MARK: - Workspace groups

/// A named, collapsible group of workspaces, app-wide. Members are workspace
/// ids (`Workspace::id` as an uppercase string): saved with the session and,
/// unlike the folder, distinct for two workspaces on the same folder.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceGroup {
    pub id: String,
    pub name: String,
    pub is_collapsed: bool,
    pub members: Vec<String>,
    /// Tint of the group's tray and header; `None` keeps the neutral chrome.
    pub color: WorkspaceColor,
    /// User-picked "#RRGGBB"; overrides `color` when set.
    pub custom_color_hex: Option<String>,
}

impl WorkspaceGroup {
    pub fn new(name: impl Into<String>, members: Vec<String>) -> Self {
        Self {
            id: Id::new().to_string(),
            name: name.into(),
            is_collapsed: false,
            members,
            color: WorkspaceColor::None,
            custom_color_hex: None,
        }
    }

    /// Custom color first, then the preset, None for neutral chrome.
    pub fn resolved_color(&self) -> Option<Rgb> {
        self.custom_color_hex.as_deref().and_then(Rgb::from_hex).or_else(|| Rgb::of(self.color))
    }

    /// The settings form (`collapsed`, `customColor` keys), as Swift stores it.
    pub fn to_dictionary(&self) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("id".into(), Value::from(self.id.clone()));
        map.insert("name".into(), Value::from(self.name.clone()));
        map.insert("collapsed".into(), Value::from(self.is_collapsed));
        map.insert("members".into(), Value::from(self.members.clone()));
        map.insert("color".into(), Value::from(self.color.raw()));
        if let Some(hex) = &self.custom_color_hex {
            map.insert("customColor".into(), Value::from(hex.clone()));
        }
        map
    }

    /// None without an id or name; an invalid custom color is dropped.
    pub fn from_dictionary(map: &Map<String, Value>) -> Option<Self> {
        let id = map.get("id")?.as_str()?.to_string();
        let name = map.get("name")?.as_str()?.to_string();
        // Swift's `as? [String]` fails for the whole array when one item is not a string.
        let members = map
            .get("members")
            .and_then(Value::as_array)
            .and_then(|items| items.iter().map(|item| item.as_str().map(str::to_string)).collect::<Option<Vec<_>>>())
            .unwrap_or_default();
        Some(Self {
            id,
            name,
            is_collapsed: map.get("collapsed").and_then(Value::as_bool).unwrap_or(false),
            members,
            color: map
                .get("color")
                .and_then(Value::as_str)
                .and_then(WorkspaceColor::from_raw)
                .unwrap_or(WorkspaceColor::None),
            custom_color_hex: map
                .get("customColor")
                .and_then(Value::as_str)
                .filter(|hex| Rgb::from_hex(hex).is_some())
                .map(str::to_string),
        })
    }
}

/// List operations Swift's `AppSettings` runs on the saved groups. Each
/// returns whether it changed something; a group left without members is
/// dropped, as saving does in Swift.
pub mod groups {
    use super::WorkspaceGroup;
    use std::collections::HashMap;

    /// The group a workspace belongs to, if any.
    pub fn group_for_member<'a>(groups: &'a [WorkspaceGroup], member: &str) -> Option<&'a WorkspaceGroup> {
        groups.iter().find(|group| group.members.iter().any(|m| m == member))
    }

    /// Workspace id to group id; the first group wins.
    pub fn group_id_by_member(groups: &[WorkspaceGroup]) -> HashMap<String, String> {
        let mut map = HashMap::new();
        for group in groups {
            for member in &group.members {
                map.entry(member.clone()).or_insert_with(|| group.id.clone());
            }
        }
        map
    }

    fn update(groups: &mut Vec<WorkspaceGroup>, body: impl FnOnce(&mut Vec<WorkspaceGroup>)) -> bool {
        let before = groups.clone();
        body(groups);
        groups.retain(|group| !group.members.is_empty());
        *groups != before
    }

    fn position(groups: &[WorkspaceGroup], id: &str) -> Option<usize> {
        groups.iter().position(|group| group.id == id)
    }

    /// Puts a workspace into the group `id`, or into no group when None.
    pub fn assign(groups: &mut Vec<WorkspaceGroup>, member: &str, to: Option<&str>) -> bool {
        update(groups, |groups| {
            for group in groups.iter_mut() {
                group.members.retain(|m| m != member);
            }
            if let Some(i) = to.and_then(|id| position(groups, id)) {
                groups[i].members.push(member.to_string());
            }
        })
    }

    /// Drops closed workspaces from their groups.
    pub fn remove_members(groups: &mut Vec<WorkspaceGroup>, members: &[String]) -> bool {
        update(groups, |groups| {
            for group in groups.iter_mut() {
                group.members.retain(|m| !members.contains(m));
            }
        })
    }

    /// Creates a group holding `members` (moved out of their old groups) and
    /// returns its id; None for a blank name or no members.
    pub fn create(groups: &mut Vec<WorkspaceGroup>, name: &str, members: &[String]) -> Option<String> {
        let trimmed = name.trim();
        if trimmed.is_empty() || members.is_empty() {
            return None;
        }
        let group = WorkspaceGroup::new(trimmed, members.to_vec());
        let id = group.id.clone();
        update(groups, |groups| {
            for existing in groups.iter_mut() {
                existing.members.retain(|m| !members.contains(m));
            }
            groups.push(group);
        });
        Some(id)
    }

    /// "Group", "Group 2", …: the first default name no group uses.
    pub fn next_name(groups: &[WorkspaceGroup]) -> String {
        let name = |n: usize| if n == 1 { "Group".to_string() } else { format!("Group {n}") };
        let mut n = 1;
        while groups.iter().any(|group| group.name == name(n)) {
            n += 1;
        }
        name(n)
    }

    pub fn rename(groups: &mut Vec<WorkspaceGroup>, id: &str, name: &str) -> bool {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return false;
        }
        update(groups, |groups| {
            if let Some(i) = position(groups, id) {
                groups[i].name = trimmed.to_string();
            }
        })
    }

    pub fn set_collapsed(groups: &mut Vec<WorkspaceGroup>, id: &str, collapsed: bool) -> bool {
        update(groups, |groups| {
            if let Some(i) = position(groups, id) {
                groups[i].is_collapsed = collapsed;
            }
        })
    }

    /// Picking a preset clears any custom color.
    pub fn set_color(groups: &mut Vec<WorkspaceGroup>, id: &str, color: super::WorkspaceColor) -> bool {
        update(groups, |groups| {
            if let Some(i) = position(groups, id) {
                groups[i].color = color;
                groups[i].custom_color_hex = None;
            }
        })
    }

    pub fn set_custom_color(groups: &mut Vec<WorkspaceGroup>, id: &str, color: super::Rgb) -> bool {
        update(groups, |groups| {
            if let Some(i) = position(groups, id) {
                groups[i].custom_color_hex = Some(color.hex_string());
            }
        })
    }

    /// Removes the group; its workspaces stay open, ungrouped.
    pub fn delete(groups: &mut Vec<WorkspaceGroup>, id: &str) -> bool {
        update(groups, |groups| groups.retain(|group| group.id != id))
    }

    /// Where a dragged group lands: `raw` snapped to a group boundary, None
    /// for a no-op drop. `moving` is the dragged group's member range,
    /// `ranges` every group's, `first_unpinned` the first index past the
    /// pinned workspaces.
    pub fn drop_index(
        raw: usize,
        moving: std::ops::Range<usize>,
        ranges: &[std::ops::Range<usize>],
        first_unpinned: usize,
    ) -> Option<usize> {
        let mut index = raw.max(first_unpinned);
        // Never split another group: move to its nearer edge.
        if let Some(other) = ranges.iter().find(|r| **r != moving && r.start < index && index < r.end) {
            index = if index - other.start <= other.end - index { other.start } else { other.end };
        }
        if index >= moving.start && index <= moving.end {
            return None;
        }
        Some(index)
    }
}

pub mod top_level;

// MARK: - Workspace

/// Where a floating pane sits over the layout, as fractions (0 to 1) of the
/// pane area, so it follows a window resize.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FloatRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl FloatRect {
    /// Smallest side, as a fraction of the area.
    pub const MIN_SIDE: f64 = 0.15;

    /// A 60% by 60% pane in the middle.
    pub fn centred() -> Self {
        Self { x: 0.2, y: 0.2, width: 0.6, height: 0.6 }
    }

    /// The rect kept inside the area and above the minimum size; a rect with
    /// a NaN or infinite side becomes the centred one.
    pub fn clamped(self) -> Self {
        if ![self.x, self.y, self.width, self.height].iter().all(|v| v.is_finite()) {
            return Self::centred();
        }
        let width = self.width.clamp(Self::MIN_SIDE, 1.0);
        let height = self.height.clamp(Self::MIN_SIDE, 1.0);
        Self { x: self.x.clamp(0.0, 1.0 - width), y: self.y.clamp(0.0, 1.0 - height), width, height }
    }
}

/// A pane floating above the layout.
#[derive(Clone, Debug, PartialEq)]
pub struct FloatingPane {
    pub id: Id,
    pub rect: FloatRect,
    /// Where it sat in the layout, for docking it back.
    slot: Option<Slot>,
}

impl FloatingPane {
    /// Where it sat in the layout, for docking it back.
    pub fn slot(&self) -> Option<&Slot> {
        self.slot.as_ref()
    }
}

/// A pane folded away: its sessions run, but it takes no room.
#[derive(Clone, Debug, PartialEq)]
pub struct MinimisedPane {
    pub id: Id,
    slot: Option<Slot>,
}

impl MinimisedPane {
    /// Where it sat in the layout, for restoring it.
    pub fn slot(&self) -> Option<&Slot> {
        self.slot.as_ref()
    }
}

/// Most-recently-focused panes kept per workspace.
const FOCUS_HISTORY_LIMIT: usize = 32;

/// A folder's panes and their split layout.
#[derive(Clone, Debug)]
pub struct Workspace {
    pub id: Id,
    pub folder_path: String,
    pub custom_name: Option<String>,
    pub color: WorkspaceColor,
    /// Overrides `color` when set.
    pub custom_color: Option<Rgb>,
    pub is_pinned: bool,
    /// The tmux window (`@N`) this workspace shows; such workspaces aren't saved.
    pub tmux_window_id: Option<String>,
    /// Per-workspace sidebar visibility and width overrides.
    pub sidebar_state: SidebarWorkspaceState,
    /// What this workspace overrides from the global settings.
    pub settings: WorkspaceSettings,
    /// This workspace's own sidebar column; `None` uses the global one.
    pub sidebar_layout: Option<crate::sidebar_layout::SidebarLayout>,
    split_tree: SplitTree,
    zoomed_pane_id: Option<Id>,
    panes: HashMap<Id, Pane>,
    active_pane_id: Id,
    /// Oldest first, newest last; no duplicates.
    focus_history: Vec<Id>,
    /// Panes taken out of the layout and shown above it. Last is on top.
    /// Runtime only.
    floating: Vec<FloatingPane>,
    /// Panes taken out of the layout and folded away. Runtime only.
    minimised: Vec<MinimisedPane>,
}

impl Workspace {
    /// A workspace with one pane holding one terminal tab in `folder_path`.
    /// `sidebar_state` is Swift's `defaultSidebarState()` (from the settings).
    pub fn new(folder_path: impl Into<String>, sidebar_state: SidebarWorkspaceState) -> Self {
        let folder_path = folder_path.into();
        let root = Id::new();
        let mut pane = Pane::new(root);
        pane.add_tab(&folder_path, None);
        let mut workspace = Self::restored(folder_path, Id::new(), SplitTree::Leaf(root), root);
        workspace.sidebar_state = sidebar_state;
        workspace.panes.insert(root, pane);
        workspace
    }

    /// A workspace from persisted state, without panes; add them with
    /// `restore_pane`.
    pub fn restored(folder_path: impl Into<String>, id: Id, split_tree: SplitTree, active_pane_id: Id) -> Self {
        Self {
            id,
            folder_path: folder_path.into(),
            custom_name: None,
            color: WorkspaceColor::None,
            custom_color: None,
            is_pinned: false,
            tmux_window_id: None,
            sidebar_state: SidebarWorkspaceState::default(),
            settings: WorkspaceSettings::default(),
            sidebar_layout: None,
            split_tree,
            zoomed_pane_id: None,
            panes: HashMap::new(),
            active_pane_id,
            focus_history: Vec::new(),
            floating: Vec::new(),
            minimised: Vec::new(),
        }
    }

    /// Custom color first, then the preset, None for neutral chrome.
    pub fn resolved_color(&self) -> Option<Rgb> {
        self.custom_color.or_else(|| Rgb::of(self.color))
    }

    pub fn display_name(&self) -> String {
        self.custom_name.clone().unwrap_or_else(|| path::last_path_component(&self.folder_path).to_string())
    }

    pub fn has_activity(&self) -> bool {
        self.panes.values().any(|pane| pane.tabs().iter().any(|tab| tab.state.has_activity))
    }

    /// Every tab's progress report, for the workspace pill and the dock tile.
    pub fn progress_reports(&self) -> Vec<TerminalProgress> {
        self.panes.values().flat_map(|pane| pane.tabs().iter().filter_map(|tab| tab.state.progress)).collect()
    }

    pub fn split_tree(&self) -> &SplitTree {
        &self.split_tree
    }

    /// Replaces the layout. Zoom survives ratio changes only; a pane added,
    /// closed or moved shows the whole layout again.
    pub fn set_split_tree(&mut self, tree: SplitTree) {
        if self.zoomed_pane_id.is_some() && !self.split_tree.has_same_structure(&tree) {
            self.zoomed_pane_id = None;
        }
        self.split_tree = tree;
    }

    /// Pane filling the whole workspace while the others stay hidden. Never
    /// persisted.
    pub fn zoomed_pane_id(&self) -> Option<Id> {
        self.zoomed_pane_id
    }

    /// Zooms `id`; ignored (unzooms) for a pane not in the layout or when
    /// there is only one pane.
    pub fn set_zoomed_pane_id(&mut self, id: Option<Id>) {
        self.zoomed_pane_id = id.filter(|id| self.split_tree.contains(*id) && self.split_tree.leaf_count() >= 2);
    }

    /// Tree the split container renders: just the zoomed pane while zoomed.
    pub fn displayed_tree(&self) -> SplitTree {
        self.zoomed_pane_id.map_or_else(|| self.split_tree.clone(), SplitTree::Leaf)
    }

    pub fn active_pane_id(&self) -> Id {
        self.active_pane_id
    }

    /// Focuses a pane and records it in the focus history.
    pub fn set_active_pane_id(&mut self, id: Id) {
        if id == self.active_pane_id {
            return;
        }
        self.active_pane_id = id;
        self.focus_history.retain(|pane| *pane != id);
        self.focus_history.push(id);
        if self.focus_history.len() > FOCUS_HISTORY_LIMIT {
            self.focus_history.remove(0);
        }
    }

    /// Most-recently-focused pane ids, oldest first.
    pub fn focus_history(&self) -> &[Id] {
        &self.focus_history
    }

    pub fn panes(&self) -> &HashMap<Id, Pane> {
        &self.panes
    }

    /// The pane of plugin panels that takes new ones as cards: the first
    /// panel pane in layout order.
    pub fn panel_pane(&self) -> Option<Id> {
        self.split_tree().leaf_ids().into_iter().find(|id| self.panes.get(id).is_some_and(Pane::is_panel_pane))
    }

    /// Whether a pane holds `panel` as a card or tab.
    pub fn shows_panel(&self, panel: &str) -> bool {
        self.panes.values().flat_map(Pane::tabs).any(|tab| tab.state.content_state.panel() == Some(panel))
    }

    pub fn pane(&self, id: Id) -> Option<&Pane> {
        self.panes.get(&id)
    }

    pub fn pane_mut(&mut self, id: Id) -> Option<&mut Pane> {
        self.panes.get_mut(&id)
    }

    /// Adds a pre-built pane (restore); false when the layout has no such leaf.
    pub fn restore_pane(&mut self, pane: Pane) -> bool {
        if !self.split_tree.contains(pane.id) {
            return false;
        }
        self.panes.insert(pane.id, pane);
        true
    }

    /// Adds a pre-built pane as a floating one (restore), above those added
    /// before; false when its id is already a leaf or pane. The rect is clamped.
    pub fn restore_floating(&mut self, pane: Pane, rect: FloatRect) -> bool {
        self.restore_floating_at(pane, rect, None)
    }

    /// `restore_floating` that also remembers the layout slot for docking.
    pub fn restore_floating_at(&mut self, pane: Pane, rect: FloatRect, slot: Option<Slot>) -> bool {
        if self.split_tree.contains(pane.id) || self.panes.contains_key(&pane.id) {
            return false;
        }
        self.floating.push(FloatingPane { id: pane.id, rect: rect.clamped(), slot });
        self.panes.insert(pane.id, pane);
        true
    }

    /// Adds a pre-built pane as a minimised one (restore); false when its id
    /// is already a leaf or pane.
    pub fn restore_minimised_pane(&mut self, pane: Pane) -> bool {
        self.restore_minimised_pane_at(pane, None)
    }

    /// `restore_minimised_pane` that also remembers the layout slot.
    pub fn restore_minimised_pane_at(&mut self, pane: Pane, slot: Option<Slot>) -> bool {
        if self.split_tree.contains(pane.id) || self.panes.contains_key(&pane.id) {
            return false;
        }
        self.minimised.push(MinimisedPane { id: pane.id, slot });
        self.panes.insert(pane.id, pane);
        true
    }

    /// Working directory of the active pane's active tab; None when unknown.
    /// The pane whose terminal the app follows (title, folder, plugin
    /// context): the focused pane while it shows a terminal, else the
    /// terminal pane focused last. A focused panel or viewer is no terminal
    /// and moves nothing. The focused pane when no pane shows a terminal.
    pub fn terminal_pane_id(&self) -> Id {
        self.terminal_pane().unwrap_or(self.active_pane_id)
    }

    /// The pane a new or opened tab goes to: the focused pane, unless it
    /// holds plugin panels, which take no tabs: then the pane focused last
    /// that does.
    pub fn tab_pane_id(&self) -> Id {
        let takes_tabs = |id: &Id| self.panes.get(id).is_some_and(|pane| !pane.is_panel_pane());
        std::iter::once(&self.active_pane_id)
            .chain(self.focus_history.iter().rev())
            .find(|id| takes_tabs(id))
            .copied()
            .or_else(|| self.split_tree.leaf_ids().into_iter().find(takes_tabs))
            .unwrap_or(self.active_pane_id)
    }

    /// [`Self::terminal_pane_id`], `None` when no pane shows a terminal.
    pub fn terminal_pane(&self) -> Option<Id> {
        let shows_terminal = |id: &Id| {
            self.panes
                .get(id)
                .and_then(Pane::active_tab)
                .is_some_and(|tab| tab.content_type() == crate::content::ContentType::Terminal)
        };
        std::iter::once(&self.active_pane_id)
            .chain(self.focus_history.iter().rev())
            .find(|id| shows_terminal(id))
            .copied()
            .or_else(|| self.split_tree.leaf_ids().into_iter().find(shows_terminal))
    }

    pub fn active_working_directory(&self) -> Option<&str> {
        let cwd = self.pane(self.terminal_pane_id())?.active_tab()?.working_directory();
        (!cwd.is_empty()).then_some(cwd)
    }

    pub fn total_tab_count(&self) -> usize {
        self.panes.values().map(|pane| pane.tabs().len()).sum()
    }

    /// Makes panes and layout agree: every leaf gets a pane with at least one
    /// tab, panes outside the layout stop, and the active pane is a leaf.
    pub fn normalize_pane_state(&mut self) {
        if self.split_tree.leaf_ids().is_empty() {
            let root = Id::new();
            self.set_split_tree(SplitTree::Leaf(root));
            self.set_active_pane_id(root);
        }
        let leaves = self.split_tree.leaf_ids();
        let leaf_set: HashSet<Id> = leaves.iter().copied().collect();
        // Floating and minimised panes belong to the workspace without a leaf.
        let mut keep = leaf_set.clone();
        keep.extend(self.floating.iter().map(|f| f.id).chain(self.minimised.iter().map(|m| m.id)));
        self.panes.retain(|id, pane| {
            if !keep.contains(id) {
                pane.stop_all();
            }
            keep.contains(id)
        });
        let panes = &self.panes;
        self.floating.retain(|f| panes.contains_key(&f.id));
        self.minimised.retain(|m| panes.contains_key(&m.id));
        for leaf in &leaves {
            let pane = self.panes.entry(*leaf).or_insert_with(|| Pane::new(*leaf));
            if pane.tabs().is_empty() {
                pane.add_tab(&self.folder_path, None);
            }
        }
        if !leaf_set.contains(&self.active_pane_id) && !self.is_floating(self.active_pane_id) {
            if let Some(first) = leaves.first() {
                self.set_active_pane_id(*first);
            }
        }
    }

    /// Renames panes (layout, panes, focus) by `mapping`.
    pub fn remap_pane_ids(&mut self, mapping: &HashMap<Id, Id>) {
        if mapping.is_empty() {
            return;
        }
        let tree = self.split_tree.remapping_leaf_ids(mapping);
        self.set_split_tree(tree);
        self.panes = std::mem::take(&mut self.panes)
            .into_iter()
            .map(|(id, pane)| match mapping.get(&id) {
                Some(new) if *new != id => (*new, pane.cloned_with_id(*new)),
                _ => (id, pane),
            })
            .collect();
        let active = mapping.get(&self.active_pane_id).copied().unwrap_or(self.active_pane_id);
        for floating in &mut self.floating {
            floating.id = mapping.get(&floating.id).copied().unwrap_or(floating.id);
        }
        for minimised in &mut self.minimised {
            minimised.id = mapping.get(&minimised.id).copied().unwrap_or(minimised.id);
        }
        self.set_active_pane_id(active);
        let mut history: Vec<Id> = Vec::new();
        for id in &self.focus_history {
            let remapped = mapping.get(id).copied().unwrap_or(*id);
            if !history.contains(&remapped) {
                history.push(remapped);
            }
        }
        self.focus_history = history;
    }

    // MARK: - Floating and minimised panes

    /// Floating panes, bottom first.
    pub fn floating_panes(&self) -> &[FloatingPane] {
        &self.floating
    }

    /// Minimised panes in the order they were folded away.
    pub fn minimised_panes(&self) -> &[MinimisedPane] {
        &self.minimised
    }

    pub fn is_floating(&self, id: Id) -> bool {
        self.floating.iter().any(|f| f.id == id)
    }

    pub fn is_minimised(&self, id: Id) -> bool {
        self.minimised.iter().any(|m| m.id == id)
    }

    /// Ids of the floating then the minimised panes.
    pub fn out_of_layout_ids(&self) -> Vec<Id> {
        self.floating.iter().map(|f| f.id).chain(self.minimised.iter().map(|m| m.id)).collect()
    }

    /// Whether `id` is out of the layout (floating or minimised).
    pub fn is_out_of_layout(&self, id: Id) -> bool {
        self.is_floating(id) || self.is_minimised(id)
    }

    /// Whether `pane` may be removed: it is not the last tiled pane (a
    /// floating or minimised pane always may).
    pub fn can_close_pane(&self, pane: Id) -> bool {
        self.split_tree.leaf_count() > 1 || self.is_out_of_layout(pane)
    }

    /// Whether `id` shows: a leaf of the layout or a floating pane.
    fn is_visible(&self, id: Id) -> bool {
        self.split_tree.contains(id) || self.is_floating(id)
    }

    /// Takes a tiled pane out of the layout, returning where it sat; None
    /// for the last tiled pane, a tmux layout or a pane not in the layout.
    /// Focus moves to the pane focused before it, else its sibling.
    fn take_out(&mut self, id: Id) -> Option<Option<Slot>> {
        if self.tmux_window_id.is_some() || self.split_tree.leaf_count() < 2 || !self.split_tree.contains(id) {
            return None;
        }
        let slot = self.split_tree.slot(id);
        let sibling = self.split_tree.sibling_leaf_id(id);
        let tree = self.split_tree.removing(id)?;
        self.zoomed_pane_id = None;
        self.set_split_tree(tree);
        self.focus_history.retain(|pane| *pane != id);
        if self.active_pane_id == id {
            self.refocus(sibling);
        }
        Some(slot)
    }

    /// Focuses the most recently focused visible pane, else `fallback`, else
    /// the first leaf.
    fn refocus(&mut self, fallback: Option<Id>) {
        let from_history = self.focus_history.iter().rev().find(|id| self.is_visible(**id)).copied();
        let next = from_history
            .or(fallback.filter(|id| self.is_visible(*id)))
            .or_else(|| self.split_tree.leaf_ids().first().copied());
        if let Some(next) = next {
            self.set_active_pane_id(next);
        }
    }

    /// Folds a pane away; false for the last tiled pane, a tmux layout or a
    /// pane not in the layout.
    pub fn minimise_pane(&mut self, id: Id) -> bool {
        let Some(slot) = self.take_out(id) else { return false };
        self.minimised.push(MinimisedPane { id, slot });
        true
    }

    /// Puts a minimised pane back where it was and focuses it.
    pub fn restore_minimised(&mut self, id: Id) -> bool {
        let Some(position) = self.minimised.iter().position(|m| m.id == id) else { return false };
        let slot = self.minimised.remove(position).slot;
        self.put_back(id, slot);
        true
    }

    /// Restores every minimised pane; returns how many came back.
    pub fn restore_all_minimised(&mut self) -> usize {
        let ids: Vec<Id> = self.minimised.iter().map(|m| m.id).collect();
        for id in &ids {
            self.restore_minimised(*id);
        }
        ids.len()
    }

    /// Lifts a tiled pane out of the layout into a floating one in the middle
    /// of the area (each new one a little lower and further right); false when
    /// `minimise_pane` would refuse. The pane keeps or takes the focus.
    pub fn float_pane(&mut self, id: Id) -> bool {
        let Some(slot) = self.take_out(id) else { return false };
        let step = 0.04 * (self.floating.len() % 5) as f64;
        let centred = FloatRect::centred();
        let rect = FloatRect { x: centred.x + step, y: centred.y + step, ..centred }.clamped();
        self.floating.push(FloatingPane { id, rect, slot });
        self.set_active_pane_id(id);
        true
    }

    /// Puts a floating pane back in the layout, at its old place or else
    /// beside the focused pane, and focuses it.
    pub fn dock_pane(&mut self, id: Id) -> bool {
        let Some(position) = self.floating.iter().position(|f| f.id == id) else { return false };
        let slot = self.floating.remove(position).slot;
        self.put_back(id, slot);
        true
    }

    fn put_back(&mut self, id: Id, slot: Option<Slot>) {
        // A slot whose siblings are all gone (closed, or restored from a file) docks beside the focused pane.
        let slot = slot.filter(|slot| slot.sibling_leaves.iter().any(|leaf| self.split_tree.contains(*leaf)));
        let slot = slot.unwrap_or_else(|| {
            let anchor = if self.split_tree.contains(self.active_pane_id) {
                self.active_pane_id
            } else {
                self.split_tree.leaf_ids().first().copied().unwrap_or(id)
            };
            Slot { sibling_leaves: vec![anchor], direction: SplitDirection::Horizontal, ratio: 0.5, is_first: false }
        });
        let tree = self.split_tree.inserting(id, &slot);
        self.set_split_tree(tree);
        self.set_active_pane_id(id);
    }

    /// Moves or resizes a floating pane; the rect is clamped into the area.
    pub fn set_floating_rect(&mut self, id: Id, rect: FloatRect) {
        if let Some(floating) = self.floating.iter_mut().find(|f| f.id == id) {
            floating.rect = rect.clamped();
        }
    }

    /// The pane next to `from` in `direction`, tiled or floating, found by
    /// geometry in an area of `size`; minimised panes never count. A pane
    /// counts when its centre lies beyond the source's and it overlaps the
    /// source across the direction. The nearest wins; among equals the one
    /// level with the source's centre, then the longest shared edge. Floating
    /// panes are left out while a pane is zoomed.
    pub fn neighbor_in(&self, from: Id, direction: PaneDirection, size: Size) -> Option<Id> {
        const EPSILON: f64 = 0.5;
        let mut frames = self.displayed_tree().leaf_frames(Rect::new(0.0, 0.0, size.width, size.height));
        if self.zoomed_pane_id.is_none() {
            frames.extend(self.floating.iter().map(|floating| {
                let rect = floating.rect;
                (
                    floating.id,
                    Rect::new(
                        rect.x * size.width,
                        rect.y * size.height,
                        rect.width * size.width,
                        rect.height * size.height,
                    ),
                )
            }));
        }
        let source = frames.iter().find(|(id, _)| *id == from)?.1;
        let horizontal = matches!(direction, PaneDirection::Left | PaneDirection::Right);
        let forward = matches!(direction, PaneDirection::Right | PaneDirection::Down);
        // (start, end, middle) along the movement axis, then across it.
        let along = |rect: &Rect| {
            if horizontal {
                (rect.x, rect.max_x(), rect.mid_x())
            } else {
                (rect.y, rect.max_y(), rect.mid_y())
            }
        };
        let across = |rect: &Rect| {
            if horizontal {
                (rect.y, rect.max_y(), rect.mid_y())
            } else {
                (rect.x, rect.max_x(), rect.mid_x())
            }
        };
        let (_, source_end, source_mid) = along(&source);
        let (source_start, _, _) = along(&source);
        let (cross_start, cross_end, cross_mid) = across(&source);
        let mut best: Option<(Id, f64, bool, f64)> = None;
        for (id, frame) in frames.iter().filter(|(id, _)| *id != from) {
            let (start, end, mid) = along(frame);
            let beyond = if forward { mid > source_mid } else { mid < source_mid };
            let gap = if forward { (start - source_end).max(0.0) } else { (source_start - end).max(0.0) };
            let (frame_start, frame_end, _) = across(frame);
            let overlap = frame_end.min(cross_end) - frame_start.max(cross_start);
            if !beyond || overlap <= EPSILON {
                continue;
            }
            let centred = frame_start <= cross_mid && cross_mid <= frame_end;
            if let Some((_, best_gap, best_centred, best_overlap)) = best {
                if gap > best_gap + EPSILON {
                    continue;
                }
                if (gap - best_gap).abs() <= EPSILON {
                    if best_centred && !centred {
                        continue;
                    }
                    if best_centred == centred && best_overlap >= overlap {
                        continue;
                    }
                }
            }
            best = Some((*id, gap, centred, overlap));
        }
        best.map(|(id, _, _, _)| id)
    }

    /// Moves a floating pane above the others.
    pub fn raise_floating(&mut self, id: Id) {
        if let Some(position) = self.floating.iter().position(|f| f.id == id) {
            let floating = self.floating.remove(position);
            self.floating.push(floating);
        }
    }

    /// Closes a pane that is out of the layout.
    fn close_out_of_layout(&mut self, id: Id, stopping: bool) -> Pane {
        self.floating.retain(|f| f.id != id);
        self.minimised.retain(|m| m.id != id);
        let mut removed = self.panes.remove(&id);
        if stopping {
            if let Some(pane) = removed.as_mut() {
                pane.stop_all();
            }
        }
        self.focus_history.retain(|pane| *pane != id);
        if self.active_pane_id == id {
            self.refocus(None);
        }
        removed.unwrap_or_else(|| Pane::new(id))
    }

    /// Splits `pane_id`; the new pane gets one tab with an empty title. Its
    /// folder is `cwd`, else the source pane's when `inherit_cwd` (the
    /// "same path" new-tab setting), else the workspace folder. None in a
    /// tmux workspace or for an unknown pane.
    pub fn split_pane(
        &mut self,
        pane_id: Id,
        direction: SplitDirection,
        cwd: Option<&str>,
        inherit_cwd: bool,
    ) -> Option<Id> {
        // tmux owns this layout; its panes only come from `adopt`.
        if self.tmux_window_id.is_some() {
            return None;
        }
        let (tree, new_id) = self.split_tree.splitting(pane_id, direction);
        let new_id = new_id?;
        self.set_split_tree(tree);
        let directory = match cwd {
            Some(cwd) => cwd.to_string(),
            None if inherit_cwd => self
                .panes
                .get(&pane_id)
                .and_then(Pane::active_tab)
                .map_or_else(|| self.folder_path.clone(), |tab| tab.working_directory().to_string()),
            None => self.folder_path.clone(),
        };
        let mut pane = Pane::new(new_id);
        pane.add_tab(&directory, Some(""));
        self.panes.insert(new_id, pane);
        Some(new_id)
    }

    /// Adds a pane on `edge` of `pane_id`, or along that whole side of the
    /// workspace. A whole-side pane gets the same share as each pane already
    /// lined up on that axis.
    pub fn split_pane_toward(
        &mut self,
        pane_id: Id,
        edge: PaneDirection,
        whole_workspace: bool,
        cwd: Option<&str>,
        inherit_cwd: bool,
    ) -> Option<Id> {
        let previous = self.split_tree.clone();
        let new_id = self.split_pane(pane_id, edge.axis(), cwd, inherit_cwd)?;
        if whole_workspace {
            let weight = previous.weight(edge.axis()) as f64;
            let leaf = SplitTree::Leaf(new_id);
            let tree = if edge.is_forward() {
                SplitTree::split(edge.axis(), previous, leaf, weight / (weight + 1.0))
            } else {
                SplitTree::split(edge.axis(), leaf, previous, 1.0 / (weight + 1.0))
            };
            self.set_split_tree(tree);
        } else if !edge.is_forward() {
            let tree = self.split_tree.swapping_children_at_parent(new_id);
            self.set_split_tree(tree);
        }
        Some(new_id)
    }

    /// Takes a pane out of the layout and returns it; None for the last pane
    /// or an unknown one. `stopping: false` keeps its sessions running, for a
    /// close that can be undone with `restore_pane_at`. Focus moves to the
    /// most recently focused pane left, else the sibling, else the first.
    pub fn close_pane(&mut self, pane_id: Id, stopping: bool) -> Option<Pane> {
        if self.is_out_of_layout(pane_id) {
            return Some(self.close_out_of_layout(pane_id, stopping));
        }
        let sibling = self.split_tree.sibling_leaf_id(pane_id);
        let tree = self.split_tree.removing(pane_id)?;
        let mut removed = self.panes.remove(&pane_id);
        if stopping {
            if let Some(pane) = removed.as_mut() {
                pane.stop_all();
            }
        }
        self.set_split_tree(tree);
        self.focus_history.retain(|id| *id != pane_id);
        if self.active_pane_id == pane_id {
            let leaves = self.split_tree.leaf_ids();
            let from_history = self.focus_history.iter().rev().find(|id| leaves.contains(id)).copied();
            let next = from_history.or(sibling).or_else(|| leaves.first().copied()).unwrap_or_else(Id::new);
            self.set_active_pane_id(next);
        }
        Some(removed.unwrap_or_else(|| Pane::new(pane_id)))
    }

    /// Puts a pane taken out with `close_pane(_, false)` back at its old
    /// place in the layout and focuses it.
    pub fn restore_pane_at(&mut self, pane: Pane, slot: &Slot) {
        let id = pane.id;
        self.panes.insert(id, pane);
        let tree = self.split_tree.inserting(id, slot);
        self.set_split_tree(tree);
        self.set_active_pane_id(id);
    }

    /// Lays the workspace out as `tree`: `new_panes` fill its new leaves and
    /// panes missing from it stop. Returns the ids of the panes it dropped.
    pub fn adopt(&mut self, tree: SplitTree, new_panes: Vec<Pane>) -> Vec<Id> {
        let leaves = tree.leaf_ids();
        self.set_split_tree(tree);
        for pane in new_panes {
            self.panes.insert(pane.id, pane);
        }
        let leaf_set: HashSet<Id> = leaves.iter().copied().collect();
        let gone: Vec<Id> = self.panes.keys().filter(|id| !leaf_set.contains(id)).copied().collect();
        for id in &gone {
            if let Some(mut pane) = self.panes.remove(id) {
                pane.stop_all();
            }
        }
        self.focus_history.retain(|id| leaf_set.contains(id));
        if !leaf_set.contains(&self.active_pane_id) {
            if let Some(next) = self.focus_history.last().or(leaves.first()).copied() {
                self.set_active_pane_id(next);
            }
        }
        gone
    }

    pub fn equalize_splits(&mut self) {
        let tree = self.split_tree.equalized();
        self.set_split_tree(tree);
    }

    pub fn stop_all(&mut self) {
        for pane in self.panes.values_mut() {
            pane.stop_all();
        }
        self.panes.clear();
        self.floating.clear();
        self.minimised.clear();
    }
}

/// Gives every pane a unique id across `workspaces` (a hand-edited or merged
/// session may repeat one): later duplicates get fresh ids.
pub fn ensure_unique_pane_ids(workspaces: &mut [Workspace]) {
    let mut seen: HashSet<Id> = HashSet::new();
    for workspace in workspaces.iter_mut() {
        workspace.normalize_pane_state();
        let mut mapping: HashMap<Id, Id> = HashMap::new();
        let ids: Vec<Id> = workspace.split_tree.leaf_ids().into_iter().chain(workspace.out_of_layout_ids()).collect();
        for id in ids {
            if seen.contains(&id) {
                let mut replacement = Id::new();
                while seen.contains(&replacement) || mapping.values().any(|used| *used == replacement) {
                    replacement = Id::new();
                }
                mapping.insert(id, replacement);
            }
        }
        workspace.remap_pane_ids(&mapping);
        workspace.normalize_pane_state();
        let all: Vec<Id> = workspace.split_tree.leaf_ids().into_iter().chain(workspace.out_of_layout_ids()).collect();
        seen.extend(all);
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod floating_tests;
