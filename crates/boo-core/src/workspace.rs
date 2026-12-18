//! A workspace's panes and layout, the groups workspaces form, and the
//! settings one workspace overrides.
//!
//! Values that live in `AppSettings` (the default sidebar state, the new-tab
//! cwd mode, the global sidebar position) are passed in here.

mod config;
mod floating;
pub mod groups;
pub mod top_level;

pub use config::*;

use crate::pane::{Pane, TerminalProgress, WorkspaceColor};
use crate::{path, Id, PaneDirection, Slot, SplitDirection, SplitTree};
use std::collections::{HashMap, HashSet};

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
    /// `sidebar_state` is the default sidebar state from the settings.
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
