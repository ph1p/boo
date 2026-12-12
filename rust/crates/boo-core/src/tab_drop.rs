//! Dragging a tab: where a drop lands and what it does to the workspace.
//!
//! The resolver is pure geometry, so a frontend only
//! reports the pane rects and tab slots it drew.

use crate::pane::Tab;
use crate::split_tree::{PaneDirection, Rect};
use crate::workspace::Workspace;
use crate::Id;

/// Width of a pane's left/right split band, as a fraction of its width.
pub const EDGE_FRACTION: f64 = 0.2;
/// Height of a pane's top/bottom split band, as a fraction of its body.
pub const VERTICAL_EDGE_FRACTION: f64 = 0.3;
/// The band along the workspace's outer edge that splits the whole side.
pub const WORKSPACE_EDGE_BAND: f64 = 16.0;

/// Where in a pane a dragged tab would land.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropZone {
    /// Insert into the tab strip before this tab index (`len` appends).
    Insert(usize),
    /// Over the middle of another tab of the same pane: group the two.
    Group(usize),
    Left,
    Right,
    Top,
    Bottom,
    /// The middle of the body: append to the pane.
    Center,
    /// The thin band along the workspace's outer edge: the new pane spans
    /// that whole side.
    WorkspaceEdge(PaneDirection),
    /// Swap modifier held over another pane's middle: the panes trade places.
    SwapPanes,
}

impl DropZone {
    /// Side the new pane goes on and whether it spans the workspace; `None`
    /// for drops that keep the tab in an existing pane.
    pub fn split_placement(self) -> Option<(PaneDirection, bool)> {
        match self {
            Self::Left => Some((PaneDirection::Left, false)),
            Self::Right => Some((PaneDirection::Right, false)),
            Self::Top => Some((PaneDirection::Up, false)),
            Self::Bottom => Some((PaneDirection::Down, false)),
            Self::WorkspaceEdge(edge) => Some((edge, true)),
            Self::Insert(_) | Self::Group(_) | Self::Center | Self::SwapPanes => None,
        }
    }
}

/// One drawn tab in a pane's strip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabSlot {
    /// Index into the pane's tabs.
    pub index: usize,
    pub rect: Rect,
}

/// A pane as drawn: its whole frame, the tab strip and the body.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneGeometry {
    pub pane: Id,
    pub frame: Rect,
    pub bar: Rect,
    pub body: Rect,
    /// Visible tabs in strip order; collapsed group members have none.
    pub slots: Vec<TabSlot>,
    /// Tabs in the pane, hidden ones included.
    pub tab_count: usize,
    /// Tabs that are no helper: each one leads a crew. A pane with one
    /// root holds a single crew, which a drop back onto it leaves as is.
    pub roots: usize,
    /// The strip is a vertical column (vertical tabs).
    pub vertical: bool,
}

/// Every input of [`resolve_drop`].
#[derive(Clone, Copy, Debug)]
pub struct DropQuery<'a> {
    pub point: (f64, f64),
    /// The area the split tree fills.
    pub workspace: Rect,
    pub panes: &'a [PaneGeometry],
    /// The pane and tab index the drag started from, when in this workspace.
    pub source: Option<(Id, usize)>,
    /// The swap modifier (Option on macOS, Alt elsewhere) is held.
    pub swap: bool,
    /// Grouping is armed: the middle third of a tab in the source's own
    /// pane groups with it. Unarmed, the whole strip reorders.
    pub group: bool,
}

/// A resolved drop: the pane under the pointer and the zone in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DropTarget {
    pub pane: Id,
    pub zone: DropZone,
}

fn contains(rect: &Rect, (x, y): (f64, f64)) -> bool {
    x >= rect.x && x < rect.max_x() && y >= rect.y && y < rect.max_y()
}

/// The zone under `query.point`, or `None` over no pane. A drop that would
/// change nothing (the source pane's only tab back onto that pane) also
/// gives `None`, so nothing is highlighted.
pub fn resolve_drop(query: &DropQuery) -> Option<DropTarget> {
    let pane = query.panes.iter().find(|pane| contains(&pane.frame, query.point))?;
    let zone = zone_in(pane, query);
    let target = DropTarget { pane: pane.pane, zone };
    (!is_no_op(pane, query, zone)).then_some(target)
}

fn is_no_op(pane: &PaneGeometry, query: &DropQuery, zone: DropZone) -> bool {
    let from_here = query.source.is_some_and(|(source, _)| source == pane.pane);
    // The middle of its own pane would only move the tab to the end, which
    // nobody aims for by dropping it where it already is.
    let own_middle = from_here && zone == DropZone::Center;
    own_middle || (from_here && pane.roots <= 1 && !matches!(zone, DropZone::WorkspaceEdge(_)))
}

impl PaneGeometry {
    /// Where the strip shows the tab at `index` while the tab at `source`
    /// is dragged out of it: tabs after the source slide back over its
    /// place. Wrapped rows don't slide, so they keep their rects.
    pub fn closed_slot(&self, source: Option<usize>, index: usize) -> Option<Rect> {
        let at = self.slots.iter().position(|slot| slot.index == index)?;
        let mut rect = self.slots[at].rect;
        let wrapped = !self.vertical && self.slots.iter().any(|slot| slot.rect.y != rect.y);
        let from = source.and_then(|source| self.slots.iter().position(|slot| slot.index == source));
        match from {
            Some(from) if at > from && !wrapped => {
                let gap = self.slots[from].rect;
                if self.vertical {
                    rect.y -= gap.height;
                } else {
                    rect.x -= gap.width;
                }
                Some(rect)
            }
            _ => Some(rect),
        }
    }
}

fn zone_in(pane: &PaneGeometry, query: &DropQuery) -> DropZone {
    let (x, y) = query.point;
    if contains(&pane.bar, query.point) {
        return bar_zone(pane, query);
    }
    if let Some(edge) = workspace_edge(pane, query) {
        return DropZone::WorkspaceEdge(edge);
    }
    let body = pane.body;
    let edge_w = (body.width * EDGE_FRACTION).max(1.0);
    let edge_h = (body.height * VERTICAL_EDGE_FRACTION).max(1.0);
    let scores = [
        (DropZone::Left, (x - body.x) / edge_w),
        (DropZone::Right, (body.max_x() - x) / edge_w),
        (DropZone::Top, (y - body.y) / edge_h),
        (DropZone::Bottom, (body.max_y() - y) / edge_h),
    ];
    let nearest = scores.iter().copied().min_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((zone, score)) = nearest {
        if score < 1.0 {
            return zone;
        }
    }
    let other_pane = query.source.is_some_and(|(source, _)| source != pane.pane);
    if query.swap && other_pane {
        return DropZone::SwapPanes;
    }
    DropZone::Center
}

fn bar_zone(pane: &PaneGeometry, query: &DropQuery) -> DropZone {
    let (x, y) = query.point;
    let along = |rect: &Rect| if pane.vertical { (y, rect.y, rect.height) } else { (x, rect.x, rect.width) };
    let source = query.source.filter(|(source, _)| *source == pane.pane).map(|(_, index)| index);
    if let Some(source) = source.filter(|_| query.group) {
        // The strip draws its tabs with the source's place closed, so the
        // group target is the tab shown under the pointer.
        let middle = pane.slots.iter().filter(|slot| slot.index != source).find(|slot| {
            let rect = pane.closed_slot(Some(source), slot.index).unwrap_or(slot.rect);
            let (at, start, size) = along(&rect);
            contains(&rect, query.point) && at > start + size / 3.0 && at < start + size - size / 3.0
        });
        if let Some(slot) = middle {
            return DropZone::Group(slot.index);
        }
    }
    let before = pane.slots.iter().find(|slot| {
        // A wrapped strip has rows: a tab on a row below the pointer comes
        // after it, one on a row above comes before it.
        if !pane.vertical && y < slot.rect.y {
            return true;
        }
        if !pane.vertical && y >= slot.rect.y + slot.rect.height {
            return false;
        }
        let (at, start, size) = along(&slot.rect);
        at < start + size / 2.0
    });
    DropZone::Insert(before.map_or(pane.tab_count, |slot| slot.index))
}

fn workspace_edge(pane: &PaneGeometry, query: &DropQuery) -> Option<PaneDirection> {
    if query.panes.len() < 2 {
        return None;
    }
    let (x, y) = query.point;
    let (frame, outer) = (pane.frame, query.workspace);
    let tolerance = 1.0;
    let band = WORKSPACE_EDGE_BAND;
    if frame.x - outer.x < tolerance && x - frame.x < band {
        return Some(PaneDirection::Left);
    }
    if outer.max_x() - frame.max_x() < tolerance && frame.max_x() - x < band {
        return Some(PaneDirection::Right);
    }
    if outer.max_y() - frame.max_y() < tolerance && frame.max_y() - y < band {
        return Some(PaneDirection::Down);
    }
    // The top band starts below the tab strip.
    if frame.y - outer.y < tolerance && y >= pane.body.y && y - pane.body.y < band {
        return Some(PaneDirection::Up);
    }
    None
}

/// What a tab leaving for another workspace leaves behind: an emptied pane closes
/// (its split collapses); an emptied workspace closes too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Departure {
    /// The source pane keeps its other tabs.
    PaneStays,
    /// The source pane empties and closes; the workspace keeps other panes.
    PaneCloses,
    /// The tab was the workspace's only one: the workspace closes. Swift
    /// asks before a drop does this.
    WorkspaceCloses,
}

impl Departure {
    /// Whether the tab may leave a workspace of a window holding
    /// `workspaces` of them: emptying a window's only workspace is refused.
    pub fn allowed(self, workspaces: usize) -> bool {
        self != Self::WorkspaceCloses || workspaces > 1
    }
}

/// The index a tab lands at in its own pane: an insertion point past the
/// source shifts down by one, since the source leaves first.
pub fn reorder_index(source: usize, insert: usize) -> usize {
    if insert > source {
        insert - 1
    } else {
        insert
    }
}

impl Workspace {
    /// Moves a tab to `to_pane` at `index` (clamped; `None` appends), makes
    /// it active there and focuses that pane. Within one pane this reorders.
    /// Its nested helpers go with it.
    /// A source pane left empty closes. Returns whether anything moved.
    pub fn move_tab_to_pane(&mut self, tab: Id, to_pane: Id, index: Option<usize>) -> bool {
        let Some((from_pane, from_index)) = self.find_tab(tab) else { return false };
        if self.pane(to_pane).is_none() {
            return false;
        }
        if from_pane == to_pane {
            let pane = self.pane_mut(to_pane).expect("checked");
            let last = pane.tabs().len().saturating_sub(1);
            let destination = index.map_or(last, |index| reorder_index(from_index, index).min(last));
            pane.move_tab(from_index, destination);
            if let Some(at) = pane.index_of(tab) {
                pane.set_active_tab(at);
            }
            self.set_active_pane_id(to_pane);
            return true;
        }
        let Some(moved) = self.pane_mut(from_pane).and_then(|pane| pane.extract_crew(from_index)) else {
            return false;
        };
        self.place_crew(moved, to_pane, index);
        self.close_if_empty(from_pane);
        self.set_active_pane_id(to_pane);
        true
    }

    /// Moves a tab and its nested helpers into a new pane split off `pane`
    /// toward `edge` (spanning the workspace when `whole_workspace`). Returns
    /// the new pane, or `None` when the split is impossible (tmux layouts)
    /// and nothing changed.
    pub fn split_with_tab(&mut self, tab: Id, pane: Id, edge: PaneDirection, whole_workspace: bool) -> Option<Id> {
        let (from_pane, from_index) = self.find_tab(tab)?;
        self.pane(pane)?;
        // The only tab of a pane (with its helpers) can't split its own pane,
        // nor span an edge when that pane is the whole workspace: either would
        // change nothing.
        let alone = self.pane(pane)?.tabs().len() <= self.pane(from_pane)?.crew_len(from_index);
        if from_pane == pane && alone && (!whole_workspace || self.split_tree().leaf_count() < 2) {
            return None;
        }
        let cwd = self.pane(from_pane)?.tabs()[from_index].working_directory().to_string();
        let new_pane = self.split_pane_toward(pane, edge, whole_workspace, Some(&cwd), false)?;
        let moved = self.pane_mut(from_pane)?.extract_crew(from_index)?;
        let target = self.pane_mut(new_pane)?;
        while !target.tabs().is_empty() {
            target.remove_tab(0);
        }
        self.place_crew(moved, new_pane, None);
        self.close_if_empty(from_pane);
        self.set_active_pane_id(new_pane);
        Some(new_pane)
    }

    /// Swaps two panes' places in the split tree.
    /// Floating panes sit outside the tree and refuse.
    pub fn swap_panes(&mut self, a: Id, b: Id) -> bool {
        if a == b || self.pane(a).is_none() || self.pane(b).is_none() {
            return false;
        }
        let tree = self.split_tree();
        if !tree.contains(a) || !tree.contains(b) {
            return false;
        }
        let tree = self.split_tree().swapping_leaves(a, b);
        self.set_split_tree(tree);
        true
    }

    /// The pane holding `tab` and its index there.
    pub fn find_tab(&self, tab: Id) -> Option<(Id, usize)> {
        self.panes().iter().find_map(|(id, pane)| pane.index_of(tab).map(|index| (*id, index)))
    }

    /// Inserts a tab and its helpers, taken from elsewhere, into `pane` at
    /// `index` (`None` appends) and makes the tab active. Its group id
    /// survives only when `pane` knows that group.
    pub fn place_crew(&mut self, crew: Vec<Tab>, pane: Id, index: Option<usize>) {
        if let Some(target) = self.pane_mut(pane) {
            let at = index.unwrap_or(target.tabs().len()).min(target.tabs().len());
            target.insert_crew(crew, at as isize);
        }
    }

    /// What `tab` leaving for another workspace would leave behind; `None`
    /// for a tab this workspace doesn't hold.
    pub fn departure(&self, tab: Id) -> Option<Departure> {
        let (pane, index) = self.find_tab(tab)?;
        let leaving = self.pane(pane)?.crew_len(index);
        Some(if self.total_tab_count() == leaving {
            Departure::WorkspaceCloses
        } else if self.pane(pane)?.tabs().len() == leaving {
            Departure::PaneCloses
        } else {
            Departure::PaneStays
        })
    }

    /// Takes `tab` and its nested helpers out for another workspace, closing
    /// their pane when that empties it and other panes remain. The tabs keep
    /// their ids, so their terminals go with them. An emptied workspace is
    /// left for the caller to close.
    pub fn take_crew(&mut self, tab: Id) -> Option<Vec<Tab>> {
        let (pane, index) = self.find_tab(tab)?;
        let taken = self.pane_mut(pane)?.extract_crew(index);
        self.close_if_empty(pane);
        taken
    }

    /// Closes `pane` when it has no tabs left and isn't the last pane.
    pub fn close_if_empty(&mut self, pane: Id) {
        let empty = self.pane(pane).is_some_and(|pane| pane.tabs().is_empty());
        if empty && self.can_close_pane(pane) {
            self.close_pane(pane, false);
        }
    }
}

#[cfg(test)]
mod tests;
