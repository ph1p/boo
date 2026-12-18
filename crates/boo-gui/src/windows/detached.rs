//! Which panes are detached into windows of their own, and the split trees
//! the main window shows without them.
//!
//! A detached pane stays in its workspace's tree in the core; the main window
//! lays out [`Detached::visible_tree`] instead, and a divider drag there goes
//! back through [`restore`] so the core keeps every pane.

use boo_core::session::SessionDetachedPane;
use boo_core::{Id, SplitDirection, SplitTree};

#[cfg(feature = "detached-panes")]
pub mod view;

/// A pane shown in its own window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub pane: Id,
    /// The workspace the pane belongs to.
    pub workspace: Id,
}

/// A window's outer position and inner size in points: `[x, y, width, height]`.
pub type Frame = [f32; 4];

/// The detached panes, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Detached {
    entries: Vec<Entry>,
    /// Where each pane's window is, once known (drawn, or restored).
    frames: Vec<(Id, Frame)>,
}

impl Detached {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn is_detached(&self, pane: Id) -> bool {
        self.entries.iter().any(|entry| entry.pane == pane)
    }

    /// The pane detached last.
    pub fn last(&self) -> Option<Id> {
        self.entries.last().map(|entry| entry.pane)
    }

    /// The panes of `workspace` the main window leaves out.
    pub fn hidden_in(&self, workspace: Id) -> Vec<Id> {
        self.entries.iter().filter(|entry| entry.workspace == workspace).map(|entry| entry.pane).collect()
    }

    pub fn has_hidden_in(&self, workspace: Id) -> bool {
        self.entries.iter().any(|entry| entry.workspace == workspace)
    }

    /// A pane can go when it is in `tree` and another pane stays in the main
    /// window, so the main window never shows an empty workspace.
    pub fn can_detach(&self, workspace: Id, tree: &SplitTree, pane: Id) -> bool {
        tree.contains(pane)
            && !self.is_detached(pane)
            && self.visible_tree(workspace, tree).is_some_and(|visible| visible.leaf_count() >= 2)
    }

    /// Detaches `pane` of `workspace`; `false` when [`Detached::can_detach`] refuses.
    pub fn detach(&mut self, workspace: Id, tree: &SplitTree, pane: Id) -> bool {
        if !self.can_detach(workspace, tree, pane) {
            return false;
        }
        self.entries.push(Entry { pane, workspace });
        true
    }

    /// Puts `pane` back in the main window; `false` when it was not detached.
    pub fn attach(&mut self, pane: Id) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.pane != pane);
        self.forget_frames();
        self.entries.len() != before
    }

    /// Puts every detached pane of `workspace` back.
    pub fn attach_workspace(&mut self, workspace: Id) {
        self.entries.retain(|entry| entry.workspace != workspace);
        self.forget_frames();
    }

    /// Forgets panes that no longer exist (closed, or their workspace closed).
    pub fn retain(&mut self, mut exists: impl FnMut(Id) -> bool) {
        self.entries.retain(|entry| exists(entry.pane));
        self.forget_frames();
    }

    fn forget_frames(&mut self) {
        let entries = &self.entries;
        self.frames.retain(|(pane, _)| entries.iter().any(|entry| entry.pane == *pane));
    }

    /// Where the window of `pane` is, when known.
    pub fn frame(&self, pane: Id) -> Option<Frame> {
        self.frames.iter().find(|(id, _)| *id == pane).map(|(_, frame)| *frame)
    }

    /// Records where the window of a detached `pane` is.
    pub fn set_frame(&mut self, pane: Id, frame: Frame) {
        if !self.is_detached(pane) {
            return;
        }
        match self.frames.iter_mut().find(|(id, _)| *id == pane) {
            Some((_, old)) => *old = frame,
            None => self.frames.push((pane, frame)),
        }
    }

    /// The detached panes for the session file, oldest first.
    pub fn to_session(&self) -> Vec<SessionDetachedPane> {
        self.entries
            .iter()
            .map(|entry| SessionDetachedPane {
                pane_id: entry.pane,
                workspace_id: entry.workspace,
                frame: self.frame(entry.pane).map(|frame| frame.iter().map(|value| f64::from(*value)).collect()),
                extra: Default::default(),
            })
            .collect()
    }

    /// Detaches the saved panes again. `tree` gives the restored split tree
    /// of a workspace; a pane no longer in it is skipped, and a workspace
    /// keeps at least one pane in the main window.
    pub fn restore_session(&mut self, saved: &[SessionDetachedPane], tree: impl Fn(Id) -> Option<SplitTree>) {
        for pane in saved {
            let Some(full) = tree(pane.workspace_id) else { continue };
            if !self.detach(pane.workspace_id, &full, pane.pane_id) {
                continue;
            }
            if let Some(rect) = pane.frame_rect() {
                let frame = [rect.x as f32, rect.y as f32, rect.width as f32, rect.height as f32];
                self.set_frame(pane.pane_id, frame);
            }
        }
    }

    /// `tree`, the full tree of `workspace`, without its detached panes;
    /// `None` when every pane is detached.
    pub fn visible_tree(&self, workspace: Id, tree: &SplitTree) -> Option<SplitTree> {
        without(tree, &self.hidden_in(workspace))
    }
}

/// `tree` without the leaves in `hidden`: a split that loses one side becomes
/// its other side. `None` when no leaf is left.
pub fn without(tree: &SplitTree, hidden: &[Id]) -> Option<SplitTree> {
    match tree {
        SplitTree::Leaf(id) => (!hidden.contains(id)).then(|| tree.clone()),
        SplitTree::Split { direction, first, second, ratio } => {
            match (without(first, hidden), without(second, hidden)) {
                (Some(first), Some(second)) => Some(SplitTree::split(*direction, first, second, *ratio)),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            }
        }
    }
}

/// The full tree for `reduced`, a changed copy of `without(full, hidden)`:
/// the ratios come from `reduced`, the splits around hidden panes from `full`.
/// When the shapes no longer match, `reduced` is kept and each hidden pane is
/// split back in on the right, so the core never loses a pane.
pub fn restore(full: &SplitTree, reduced: &SplitTree, hidden: &[Id]) -> SplitTree {
    let matches = without(full, hidden).is_some_and(|visible| visible.has_same_structure(reduced));
    if matches {
        return merge(full, reduced, hidden);
    }
    let mut tree = reduced.clone();
    for pane in hidden.iter().filter(|pane| full.contains(**pane) && !reduced.contains(**pane)) {
        tree = SplitTree::split(SplitDirection::Horizontal, tree, SplitTree::Leaf(*pane), 0.5);
    }
    tree
}

/// [`restore`] for matching shapes.
fn merge(full: &SplitTree, reduced: &SplitTree, hidden: &[Id]) -> SplitTree {
    let SplitTree::Split { direction, first, second, ratio } = full else {
        return full.clone();
    };
    let first_gone = without(first, hidden).is_none();
    let second_gone = without(second, hidden).is_none();
    match (first_gone, second_gone) {
        (true, false) => SplitTree::split(*direction, (**first).clone(), merge(second, reduced, hidden), *ratio),
        (false, true) => SplitTree::split(*direction, merge(first, reduced, hidden), (**second).clone(), *ratio),
        (true, true) => full.clone(),
        (false, false) => match reduced {
            SplitTree::Split { first: reduced_first, second: reduced_second, ratio: reduced_ratio, .. } => {
                SplitTree::split(
                    *direction,
                    merge(first, reduced_first, hidden),
                    merge(second, reduced_second, hidden),
                    *reduced_ratio,
                )
            }
            SplitTree::Leaf(_) => full.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(id: Id) -> SplitTree {
        SplitTree::Leaf(id)
    }

    fn h(first: SplitTree, second: SplitTree, ratio: f64) -> SplitTree {
        SplitTree::split(SplitDirection::Horizontal, first, second, ratio)
    }

    fn v(first: SplitTree, second: SplitTree, ratio: f64) -> SplitTree {
        SplitTree::split(SplitDirection::Vertical, first, second, ratio)
    }

    #[test]
    fn session_round_trip_keeps_panes_and_frames() {
        let (ws, a, b, c) = (Id::new(), Id::new(), Id::new(), Id::new());
        let tree = h(leaf(a), v(leaf(b), leaf(c), 0.3), 0.6);
        let mut detached = Detached::default();
        assert!(detached.detach(ws, &tree, b));
        assert!(detached.detach(ws, &tree, c));
        detached.set_frame(b, [10.0, 20.0, 640.0, 480.0]);
        // A pane not detached gets no frame.
        detached.set_frame(a, [0.0, 0.0, 1.0, 1.0]);
        let saved = detached.to_session();
        assert_eq!(saved.iter().map(|pane| pane.pane_id).collect::<Vec<_>>(), vec![b, c]);
        assert_eq!(saved[0].frame, Some(vec![10.0, 20.0, 640.0, 480.0]));
        assert_eq!(saved[1].frame, None);

        let mut restored = Detached::default();
        restored.restore_session(&saved, |id| (id == ws).then(|| tree.clone()));
        assert_eq!(restored, detached);

        // Attaching forgets the frame.
        restored.attach(b);
        assert_eq!(restored.frame(b), None);
    }

    #[test]
    fn restore_skips_gone_panes_and_keeps_one_pane_in_the_main_window() {
        let (ws, a, b, gone) = (Id::new(), Id::new(), Id::new(), Id::new());
        let tree = h(leaf(a), leaf(b), 0.5);
        let mut source = Detached::default();
        assert!(source.detach(ws, &h(leaf(a), h(leaf(b), leaf(gone), 0.5), 0.5), a));
        assert!(source.detach(ws, &h(leaf(a), h(leaf(b), leaf(gone), 0.5), 0.5), gone));
        let mut saved = source.to_session();
        // A hand-edited file that detaches every pane, and one of a lost workspace.
        saved.push(SessionDetachedPane { pane_id: b, workspace_id: ws, frame: None, extra: Default::default() });
        saved.push(SessionDetachedPane {
            pane_id: Id::new(),
            workspace_id: Id::new(),
            frame: None,
            extra: Default::default(),
        });
        let mut restored = Detached::default();
        restored.restore_session(&saved, |id| (id == ws).then(|| tree.clone()));
        assert_eq!(restored.entries(), &[Entry { pane: a, workspace: ws }]);
    }

    #[test]
    fn the_last_pane_cannot_go() {
        let (ws, a) = (Id::new(), Id::new());
        let mut detached = Detached::default();
        assert!(!detached.detach(ws, &leaf(a), a));
        assert!(detached.entries().is_empty());
    }

    #[test]
    fn detach_leaves_the_pane_out_and_attach_brings_it_back() {
        let (ws, a, b, c) = (Id::new(), Id::new(), Id::new(), Id::new());
        let tree = h(leaf(a), v(leaf(b), leaf(c), 0.3), 0.6);
        let mut detached = Detached::default();
        assert!(detached.detach(ws, &tree, b));
        assert!(detached.is_detached(b));
        assert_eq!(detached.visible_tree(ws, &tree), Some(h(leaf(a), leaf(c), 0.6)));
        // Twice is refused.
        assert!(!detached.detach(ws, &tree, b));
        assert_eq!(detached.last(), Some(b));
        assert!(detached.attach(b));
        assert_eq!(detached.visible_tree(ws, &tree), Some(tree.clone()));
        assert!(!detached.attach(b));
    }

    #[test]
    fn a_workspace_keeps_one_pane() {
        let (ws, a, b, c) = (Id::new(), Id::new(), Id::new(), Id::new());
        let tree = h(leaf(a), h(leaf(b), leaf(c), 0.5), 0.5);
        let mut detached = Detached::default();
        assert!(detached.detach(ws, &tree, a));
        assert!(detached.detach(ws, &tree, b));
        assert!(!detached.detach(ws, &tree, c));
        assert_eq!(detached.visible_tree(ws, &tree), Some(leaf(c)));
    }

    #[test]
    fn panes_of_other_workspaces_stay() {
        let (one, two, a, b) = (Id::new(), Id::new(), Id::new(), Id::new());
        let tree = h(leaf(a), leaf(b), 0.5);
        let mut detached = Detached::default();
        assert!(detached.detach(one, &tree, a));
        assert_eq!(detached.hidden_in(two), Vec::<Id>::new());
        assert!(!detached.has_hidden_in(two));
        assert_eq!(detached.visible_tree(two, &tree), Some(tree.clone()));
        detached.attach_workspace(one);
        assert!(!detached.is_detached(a));
    }

    #[test]
    fn retain_forgets_closed_panes() {
        let (ws, a, b, c) = (Id::new(), Id::new(), Id::new(), Id::new());
        let tree = h(leaf(a), h(leaf(b), leaf(c), 0.5), 0.5);
        let mut detached = Detached::default();
        detached.detach(ws, &tree, a);
        detached.detach(ws, &tree, b);
        detached.retain(|pane| pane != a);
        assert_eq!(detached.hidden_in(ws), vec![b]);
    }

    #[test]
    fn without_collapses_splits() {
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        let tree = h(leaf(a), v(leaf(b), leaf(c), 0.3), 0.6);
        assert_eq!(without(&tree, &[c]), Some(h(leaf(a), leaf(b), 0.6)));
        assert_eq!(without(&tree, &[a]), Some(v(leaf(b), leaf(c), 0.3)));
        assert_eq!(without(&tree, &[b, c]), Some(leaf(a)));
        assert_eq!(without(&tree, &[a, b, c]), None);
        assert_eq!(without(&tree, &[]), Some(tree.clone()));
    }

    #[test]
    fn restore_takes_new_ratios_and_keeps_hidden_splits() {
        let (a, b, c, d) = (Id::new(), Id::new(), Id::new(), Id::new());
        let full = h(leaf(a), v(leaf(b), h(leaf(c), leaf(d), 0.4), 0.3), 0.6);
        // `c` is detached: the main window shows a | (b / d).
        let hidden = [c];
        let shown = without(&full, &hidden).unwrap();
        assert_eq!(shown, h(leaf(a), v(leaf(b), leaf(d), 0.3), 0.6));
        let dragged = h(leaf(a), v(leaf(b), leaf(d), 0.5), 0.25);
        let restored = restore(&full, &dragged, &hidden);
        assert_eq!(restored, h(leaf(a), v(leaf(b), h(leaf(c), leaf(d), 0.4), 0.5), 0.25));
        assert_eq!(without(&restored, &hidden), Some(dragged));
    }

    #[test]
    fn restore_with_a_whole_side_hidden() {
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        let full = v(h(leaf(a), leaf(b), 0.5), leaf(c), 0.7);
        let hidden = [a, b];
        let dragged = leaf(c);
        assert_eq!(restore(&full, &dragged, &hidden), full);
    }

    #[test]
    fn restore_keeps_every_pane_when_the_shape_changed() {
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        let full = h(leaf(a), h(leaf(b), leaf(c), 0.5), 0.5);
        let hidden = [c];
        // The shown tree was rearranged: b on top of a.
        let changed = v(leaf(b), leaf(a), 0.5);
        let restored = restore(&full, &changed, &hidden);
        assert_eq!(restored, h(changed, leaf(c), 0.5));
        let mut ids = restored.leaf_ids();
        ids.sort_by_key(|id| id.to_string());
        let mut want = vec![a, b, c];
        want.sort_by_key(|id| id.to_string());
        assert_eq!(ids, want);
    }
}
