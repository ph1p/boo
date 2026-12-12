//! Taking panes out of the layout: floating and minimised panes.

use super::{FloatRect, FloatingPane, MinimisedPane, Workspace};
use crate::pane::Pane;
use crate::{Id, PaneDirection, Rect, Size, Slot, SplitDirection};

impl Workspace {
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
    pub(super) fn is_visible(&self, id: Id) -> bool {
        self.split_tree.contains(id) || self.is_floating(id)
    }

    /// Takes a tiled pane out of the layout, returning where it sat; None
    /// for the last tiled pane, a tmux layout or a pane not in the layout.
    /// Focus moves to the pane focused before it, else its sibling.
    pub(super) fn take_out(&mut self, id: Id) -> Option<Option<Slot>> {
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
    pub(super) fn refocus(&mut self, fallback: Option<Id>) {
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

    pub(super) fn put_back(&mut self, id: Id, slot: Option<Slot>) {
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
        // While zoomed the hidden panes still have their places: moving
        // focus finds one there, and focusing it ends the zoom.
        let mut frames = self.split_tree().leaf_frames(Rect::new(0.0, 0.0, size.width, size.height));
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
        // Among equally near panes the one focused last wins, so moving
        // back returns to the pane focus came from.
        let recency = |id: Id| self.focus_history().iter().position(|pane| *pane == id);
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
            if let Some((best_id, best_gap, best_centred, best_overlap)) = best {
                if gap > best_gap + EPSILON {
                    continue;
                }
                let (seen, best_seen) = (recency(*id), recency(best_id));
                let worse = if seen != best_seen {
                    seen < best_seen
                } else {
                    (best_centred && !centred) || (best_centred == centred && best_overlap >= overlap)
                };
                if (gap - best_gap).abs() <= EPSILON && worse {
                    continue;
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
    pub(super) fn close_out_of_layout(&mut self, id: Id, stopping: bool) -> Pane {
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
}
