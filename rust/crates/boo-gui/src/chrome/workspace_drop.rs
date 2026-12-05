//! The pure rules both workspace lists share: the top strip and the sidebar
//! section. How members fall into group runs, and what dropping a dragged
//! workspace or group does. Geometry stays with each list; it only reports
//! what is under the pointer.

use std::ops::Range;

/// One workspace as a list sees it.
pub trait Member {
    fn pinned(&self) -> bool;
    /// Index into the group list; ignored for pinned workspaces.
    fn group(&self) -> Option<usize>;
}

/// A stretch of the list: one ungrouped workspace, or a run of members of
/// one group drawn together.
#[derive(Clone, Debug, PartialEq)]
pub enum Segment {
    Single(usize),
    Group(usize, Range<usize>),
}

/// The list cut into segments. Pinned workspaces never sit in a group, and a
/// group index past `groups` counts as no group.
pub fn segments<M: Member>(items: &[M], groups: usize) -> Vec<Segment> {
    let group_of = |item: &M| item.group().filter(|g| *g < groups && !item.pinned());
    let mut out = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let Some(g) = group_of(&items[i]) else {
            out.push(Segment::Single(i));
            i += 1;
            continue;
        };
        let mut end = i + 1;
        while end < items.len() && group_of(&items[end]) == Some(g) {
            end += 1;
        }
        out.push(Segment::Group(g, i..end));
        i = end;
    }
    out
}

/// What a drop of a dragged workspace would do.
#[derive(Clone, Debug, PartialEq)]
pub enum Drop {
    /// Join the group of this run (index into the list's runs).
    JoinGroup(usize),
    /// Stack onto this workspace.
    Stack(usize),
    /// Move to this insertion index.
    Reorder(usize),
}

/// What the pointer is over during a drag, as the list measured it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hover {
    /// A group header: the run's index and its group.
    pub header: Option<(usize, usize)>,
    /// The workspace whose middle half is under the pointer.
    pub middle: Option<usize>,
    /// Where a plain reorder would insert.
    pub insertion: usize,
}

/// What dropping workspace `source` at `hover` does (Swift's order: a group
/// header, then another workspace's middle, then a reorder). None for a drop
/// that changes nothing.
pub fn resolve<M: Member>(hover: Hover, source: usize, items: &[M]) -> Option<Drop> {
    let source_group = items.get(source).and_then(|item| item.group().filter(|_| !item.pinned()));
    let movable = items.get(source).is_some_and(|item| !item.pinned());
    if movable {
        if let Some((run, _)) = hover.header.filter(|(_, group)| Some(*group) != source_group) {
            return Some(Drop::JoinGroup(run));
        }
        if let Some(target) = hover.middle.filter(|t| *t < items.len()) {
            let item = &items[target];
            let same_group = source_group.is_some() && item.group() == source_group;
            if target != source && !item.pinned() && !same_group {
                return Some(Drop::Stack(target));
            }
        }
    }
    valid_drop_index(hover.insertion, source, items).map(Drop::Reorder)
}

/// None when moving `source` to insertion index `raw` changes nothing or
/// crosses a pinned workspace (Swift's `validWorkspaceDropIndex`).
pub fn valid_drop_index<M: Member>(raw: usize, source: usize, items: &[M]) -> Option<usize> {
    if items.get(source).is_none_or(|item| item.pinned()) || raw == source || raw == source + 1 {
        return None;
    }
    (raw >= first_unpinned(items)).then_some(raw)
}

/// Where a dragged group (`moving`, its members) lands for insertion index
/// `insertion`: snapped to a group boundary, None inside the group itself.
pub fn group_drop_index<M: Member>(
    insertion: usize,
    moving: Range<usize>,
    runs: &[Range<usize>],
    items: &[M],
) -> Option<usize> {
    boo_core::workspace::groups::drop_index(insertion, moving, runs, first_unpinned(items))
}

/// How many workspaces lead the list pinned.
pub fn first_unpinned<M: Member>(items: &[M]) -> usize {
    items.iter().take_while(|item| item.pinned()).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    struct M(bool, Option<usize>);

    impl Member for M {
        fn pinned(&self) -> bool {
            self.0
        }
        fn group(&self) -> Option<usize> {
            self.1
        }
    }

    fn hover(header: Option<(usize, usize)>, middle: Option<usize>, insertion: usize) -> Hover {
        Hover { header, middle, insertion }
    }

    #[test]
    fn segments_split_runs_and_skip_pins_and_unknown_groups() {
        let items = [M(true, Some(0)), M(false, Some(0)), M(false, Some(0)), M(false, None), M(false, Some(5))];
        assert_eq!(
            segments(&items, 1),
            vec![Segment::Single(0), Segment::Group(0, 1..3), Segment::Single(3), Segment::Single(4)]
        );
        let split = [M(false, Some(0)), M(false, Some(1)), M(false, Some(0))];
        assert_eq!(
            segments(&split, 2),
            vec![Segment::Group(0, 0..1), Segment::Group(1, 1..2), Segment::Group(0, 2..3)]
        );
    }

    #[test]
    fn headers_win_over_middles_over_reorders() {
        let items = [M(false, None), M(false, None), M(false, Some(0)), M(false, Some(0))];
        assert_eq!(resolve(hover(Some((0, 0)), Some(1), 1), 0, &items), Some(Drop::JoinGroup(0)));
        assert_eq!(resolve(hover(None, Some(1), 2), 0, &items), Some(Drop::Stack(1)));
        assert_eq!(resolve(hover(None, None, 3), 0, &items), Some(Drop::Reorder(3)));
    }

    #[test]
    fn no_op_and_same_group_drops_fall_through() {
        let items = [M(false, Some(0)), M(false, Some(0)), M(false, None)];
        // The source's own group header and a fellow member are no targets.
        assert_eq!(resolve(hover(Some((0, 0)), None, 0), 0, &items), None);
        assert_eq!(resolve(hover(None, Some(1), 3), 0, &items), Some(Drop::Reorder(3)));
        // Onto itself, or right next to itself, changes nothing.
        assert_eq!(resolve(hover(None, Some(0), 1), 0, &items), None);
    }

    #[test]
    fn pinned_workspaces_never_move_or_take_stacks() {
        let items = [M(true, None), M(true, None), M(false, None), M(false, None)];
        assert_eq!(resolve(hover(None, None, 3), 0, &items), None);
        assert_eq!(resolve(hover(None, Some(1), 3), 3, &items), None);
        assert_eq!(resolve(hover(None, None, 1), 3, &items), None);
        assert_eq!(resolve(hover(None, None, 2), 3, &items), Some(Drop::Reorder(2)));
        assert_eq!(first_unpinned(&items), 2);
    }

    #[test]
    fn group_drops_snap_to_boundaries() {
        let items = [M(false, Some(0)), M(false, Some(0)), M(false, None), M(false, Some(1)), M(false, Some(1))];
        let runs = [0..2, 3..5];
        assert_eq!(group_drop_index(1, 0..2, &runs, &items), None);
        assert_eq!(group_drop_index(5, 0..2, &runs, &items), Some(5));
        assert_eq!(group_drop_index(4, 0..2, &runs, &items), Some(3));
    }
}
