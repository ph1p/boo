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

/// One thing a list drew, in model order, as a drag sees it. Spans run
/// along the list's axis: x in the strip, y in the rail.
#[derive(Clone, Debug, PartialEq)]
pub enum Laid {
    Item {
        index: usize,
        span: Range<f32>,
    },
    /// A group: its run (index into the list's runs), group, member range
    /// in the model, its own and its header's spans, and the members it
    /// shows.
    Group {
        run: usize,
        group: usize,
        members: Range<usize>,
        span: Range<f32>,
        head: Range<f32>,
        items: Vec<(usize, Range<f32>)>,
    },
}

/// A place a drop can land: the insertion index, and where its line sits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Boundary {
    pub pos: f32,
    pub at: usize,
}

/// Every place a drag over `laid` can land, `gap` apart from what it
/// separates. Each item and group has one on either side. Inside a group,
/// the gaps between shown members join it (`top_only` leaves them out, for
/// a dragged group): a drop at the group's edge stays outside it.
pub fn boundaries(laid: &[Laid], gap: f32, top_only: bool) -> Vec<Boundary> {
    let mut out = Vec::new();
    for item in laid {
        match item {
            Laid::Item { index, span } => {
                out.push(Boundary { pos: span.start - gap / 2.0, at: *index });
                out.push(Boundary { pos: span.end + gap / 2.0, at: index + 1 });
            }
            Laid::Group { members, span, items, .. } => {
                out.push(Boundary { pos: span.start - gap / 2.0, at: members.start });
                if !top_only {
                    for pair in items.windows(2) {
                        let pos = (pair[0].1.end + pair[1].1.start) / 2.0;
                        out.push(Boundary { pos, at: pair[1].0 });
                    }
                }
                out.push(Boundary { pos: span.end + gap / 2.0, at: members.end });
            }
        }
    }
    out
}

/// Where a drag at `pos` over `laid` points: a group header, an item's
/// middle half, and the nearest boundary. None when nothing is laid out.
pub fn aim(laid: &[Laid], pos: f32, gap: f32, top_only: bool) -> Option<(Hover, Boundary)> {
    let nearest = boundaries(laid, gap, top_only)
        .into_iter()
        .min_by(|a, b| (a.pos - pos).abs().total_cmp(&(b.pos - pos).abs()))?;
    let middle_of = |index: usize, span: &Range<f32>| {
        let quarter = (span.end - span.start) / 4.0;
        (span.start + quarter..=span.end - quarter).contains(&pos).then_some(index)
    };
    let mut hover = Hover { insertion: nearest.at, ..Hover::default() };
    if !top_only {
        for item in laid {
            match item {
                Laid::Item { index, span } => hover.middle = hover.middle.or(middle_of(*index, span)),
                Laid::Group { run, group, head, items, .. } => {
                    if head.contains(&pos) {
                        hover.header = Some((*run, *group));
                    }
                    for (index, span) in items {
                        hover.middle = hover.middle.or(middle_of(*index, span));
                    }
                }
            }
        }
    }
    Some((hover, nearest))
}

/// The run whose group a reorder of `from` to `to` joins: `to` falls
/// strictly inside it, and `from` is not one of its members yet.
pub fn joined_run(runs: &[Range<usize>], from: usize, to: usize) -> Option<usize> {
    runs.iter().position(|run| run.start < to && to < run.end && !run.contains(&from))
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

    /// An item (0), a group of members 1 and 2, another item (3), 4 apart.
    fn laid() -> Vec<Laid> {
        vec![
            Laid::Item { index: 0, span: 0.0..40.0 },
            Laid::Group {
                run: 0,
                group: 0,
                members: 1..3,
                span: 50.0..200.0,
                head: 54.0..100.0,
                items: vec![(1, 104.0..140.0), (2, 144.0..180.0)],
            },
            Laid::Item { index: 3, span: 210.0..250.0 },
        ]
    }

    #[test]
    fn a_drop_between_members_joins_but_the_group_edges_stay_outside() {
        let laid = laid();
        let (hover, line) = aim(&laid, 142.0, 4.0, false).unwrap();
        assert_eq!((hover.insertion, hover.middle, hover.header), (2, None, None));
        assert_eq!(line.pos, 142.0);
        // Either side of the group lands at its run's start or end.
        assert_eq!(aim(&laid, 45.0, 4.0, false).unwrap().0.insertion, 1);
        assert_eq!(aim(&laid, 205.0, 4.0, false).unwrap().0.insertion, 3);
        assert_eq!(aim(&laid, 205.0, 4.0, false).unwrap().1.pos, 202.0);
        assert_eq!(joined_run(std::slice::from_ref(&(1..3)), 0, 2), Some(0));
        assert_eq!(joined_run(std::slice::from_ref(&(1..3)), 1, 2), None);
        assert_eq!(joined_run(std::slice::from_ref(&(1..3)), 0, 1), None);
    }

    #[test]
    fn the_header_and_an_item_middle_are_targets_too() {
        let laid = laid();
        assert_eq!(aim(&laid, 70.0, 4.0, false).unwrap().0.header, Some((0, 0)));
        assert_eq!(aim(&laid, 20.0, 4.0, false).unwrap().0.middle, Some(0));
        assert_eq!(aim(&laid, 160.0, 4.0, false).unwrap().0.middle, Some(2));
        // The outer quarters of an item reorder.
        assert_eq!(aim(&laid, 3.0, 4.0, false).unwrap().0.middle, None);
        assert_eq!(aim(&[], 3.0, 4.0, false), None);
    }

    #[test]
    fn a_dragged_group_only_lands_between_top_level_items() {
        let laid = laid();
        let (hover, line) = aim(&laid, 142.0, 4.0, true).unwrap();
        assert_eq!((hover.insertion, hover.middle, hover.header), (3, None, None));
        assert_eq!(line.pos, 202.0);
        assert!(boundaries(&laid, 4.0, true).iter().all(|b| b.at != 2));
    }
}
