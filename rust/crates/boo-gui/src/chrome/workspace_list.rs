//! The rows of the sidebar's workspace section, as pure layout: which rows
//! show, where each sits, and what a drag over them points at. Drawing and
//! input live in [`super::workspace_section`]; the drop rules are shared with
//! the top strip through [`super::workspace_drop`].
//!
//! Order: a "Pinned" heading and the pinned workspaces, then a "Workspaces"
//! heading, then the rest. A run of members of one group shows as a folder
//! row and, unless the group is collapsed, its members one level in. A
//! collapsed folder still shows the active workspace, as the strip does.

use std::ops::Range;

use boo_plugin::style::Size;

use super::workspace_drop::{self as rules, Hover, Member, Segment};

/// One workspace as the list sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Entry {
    pub pinned: bool,
    /// Index into the group list.
    pub group: Option<usize>,
    pub active: bool,
    /// An agent in it waits for the user.
    pub attention: bool,
}

impl Member for Entry {
    fn pinned(&self) -> bool {
        self.pinned
    }
    fn group(&self) -> Option<usize> {
        self.group
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heading {
    Pinned,
    Workspaces,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RowKind {
    Heading(Heading),
    /// A group's folder: its run (index into [`ListLayout::runs`]), group,
    /// member count, and whether a member it hides needs the user.
    Folder {
        run: usize,
        group: usize,
        count: usize,
        collapsed: bool,
        hidden_attention: bool,
    },
    /// A workspace; `nested` inside a folder.
    Workspace {
        index: usize,
        nested: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub kind: RowKind,
    /// Offset from the top of the list.
    pub top: f32,
    /// [`Size::ROW`], less while a folder opens or closes over it.
    pub height: f32,
}

impl Row {
    pub fn bottom(&self) -> f32 {
        self.top + self.height
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListLayout {
    pub rows: Vec<Row>,
    /// Each group run's members, in list order.
    pub runs: Vec<Range<usize>>,
    /// The group of each run.
    pub run_groups: Vec<usize>,
    /// How many workspaces the list holds.
    pub len: usize,
}

impl ListLayout {
    /// `collapsed[g]`: group `g` is folded.
    pub fn new(items: &[Entry], collapsed: &[bool]) -> Self {
        let open: Vec<f32> = collapsed.iter().map(|&c| if c { 0.0 } else { 1.0 }).collect();
        Self::folding(items, collapsed, &open)
    }

    /// As [`Self::new`], with group `g` open by `open[g]` (0 folded, 1
    /// open): the members a fold hides are that share of a row tall, so a
    /// folder opens and closes in steps.
    pub fn folding(items: &[Entry], collapsed: &[bool], open: &[f32]) -> Self {
        let mut layout = ListLayout { len: items.len(), ..Default::default() };
        let mut y = 0.0;
        let mut push = |rows: &mut Vec<Row>, kind: RowKind, share: f32| {
            rows.push(Row { kind, top: y, height: Size::ROW * share });
            y += Size::ROW * share;
        };
        let pinned = rules::first_unpinned(items);
        if pinned > 0 {
            push(&mut layout.rows, RowKind::Heading(Heading::Pinned), 1.0);
            for index in 0..pinned {
                push(&mut layout.rows, RowKind::Workspace { index, nested: false }, 1.0);
            }
        }
        push(&mut layout.rows, RowKind::Heading(Heading::Workspaces), 1.0);
        for segment in rules::segments(items, collapsed.len()) {
            match segment {
                Segment::Single(index) if index < pinned => {}
                Segment::Single(index) => push(&mut layout.rows, RowKind::Workspace { index, nested: false }, 1.0),
                Segment::Group(group, range) => {
                    let run = layout.runs.len();
                    let folded = collapsed.get(group).copied().unwrap_or(false);
                    let shown = |i: &usize| !folded || items[*i].active;
                    let hidden_attention = range.clone().any(|i| !shown(&i) && items[i].attention);
                    push(
                        &mut layout.rows,
                        RowKind::Folder { run, group, count: range.len(), collapsed: folded, hidden_attention },
                        1.0,
                    );
                    // The active member shows folded too; the rest take the fold.
                    let open = open.get(group).copied().unwrap_or(if folded { 0.0 } else { 1.0 }).clamp(0.0, 1.0);
                    for index in range.clone() {
                        let share = if items[index].active { 1.0 } else { open };
                        if share > 0.0 {
                            push(&mut layout.rows, RowKind::Workspace { index, nested: true }, share);
                        }
                    }
                    layout.runs.push(range);
                    layout.run_groups.push(group);
                }
            }
        }
        layout
    }

    pub fn height(&self) -> f32 {
        self.rows.last().map_or(0.0, Row::bottom)
    }

    /// The row at offset `y`, if any.
    pub fn row_at(&self, y: f32) -> Option<&Row> {
        self.rows.iter().find(|row| y >= row.top && y < row.bottom())
    }

    /// The row showing workspace `index`.
    pub fn row_of(&self, index: usize) -> Option<&Row> {
        self.rows.iter().find(|row| matches!(row.kind, RowKind::Workspace { index: i, .. } if i == index))
    }

    /// What a drag at offset `y` points at. Rows split in half for the
    /// insertion point; a workspace row's middle half is a stack target; a
    /// folder row is its group.
    pub fn hover_at(&self, y: f32) -> Hover {
        let first = self.rows.first().map_or(0.0, |row| row.top);
        if y < first {
            return Hover { insertion: 0, ..Default::default() };
        }
        let Some(row) = self.row_at(y) else {
            return Hover { insertion: self.len, ..Default::default() };
        };
        let within = (y - row.top) / row.height;
        match &row.kind {
            RowKind::Heading(Heading::Pinned) => Hover::default(),
            // Just under the heading: before the first unpinned workspace.
            RowKind::Heading(Heading::Workspaces) => {
                Hover { insertion: self.first_after_heading(), ..Default::default() }
            }
            RowKind::Folder { run, group, .. } => {
                let range = &self.runs[*run];
                let insertion = if within < 0.5 { range.start } else { range.end };
                Hover { header: Some((*run, *group)), middle: None, insertion }
            }
            RowKind::Workspace { index, .. } => {
                let insertion = if within < 0.5 { *index } else { *index + 1 };
                let middle = (0.25..0.75).contains(&within).then_some(*index);
                Hover { header: None, middle, insertion }
            }
        }
    }

    /// Where the insertion line for index `insertion` sits: above the row
    /// that would follow it (a folder for a run's first member), or under
    /// the last row.
    pub fn indicator_y(&self, insertion: usize) -> f32 {
        let next = self.rows.iter().find(|row| match &row.kind {
            RowKind::Workspace { index, .. } => *index >= insertion,
            RowKind::Folder { run, .. } => self.runs[*run].start >= insertion,
            RowKind::Heading(_) => false,
        });
        next.map_or(self.height(), |row| row.top)
    }

    /// The first workspace index after the "Workspaces" heading.
    fn first_after_heading(&self) -> usize {
        self.rows
            .iter()
            .skip_while(|row| row.kind != RowKind::Heading(Heading::Workspaces))
            .find_map(|row| match &row.kind {
                RowKind::Workspace { index, .. } => Some(*index),
                RowKind::Folder { run, .. } => Some(self.runs[*run].start),
                RowKind::Heading(_) => None,
            })
            .unwrap_or(self.len)
    }
}

/// How tall the section draws: its content, at most `share` of the sidebar.
pub fn section_height(content: f32, sidebar: f32, share: f32) -> f32 {
    content.min((sidebar * share).floor()).max(0.0)
}

/// A scroll offset kept inside the content.
pub fn clamp_scroll(scroll: f32, content: f32, view: f32) -> f32 {
    scroll.clamp(0.0, (content - view).max(0.0))
}

/// The aggregate agent state a row shows: the most urgent of its agents.
pub fn most_urgent(states: impl IntoIterator<Item = boo_core::agents::State>) -> Option<boo_core::agents::State> {
    use boo_core::agents::State;
    let rank = |state: &State| match state {
        State::NeedsInput => 4,
        State::Error => 3,
        State::Working => 2,
        State::Done => 1,
    };
    states.into_iter().max_by_key(rank)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(pinned: bool, group: Option<usize>) -> Entry {
        Entry { pinned, group, ..Default::default() }
    }

    fn kinds(layout: &ListLayout) -> Vec<RowKind> {
        layout.rows.iter().map(|row| row.kind.clone()).collect()
    }

    #[test]
    fn pinned_lead_under_their_heading_and_groups_become_folders() {
        let items = [ws(true, None), ws(false, Some(0)), ws(false, Some(0)), ws(false, None)];
        let layout = ListLayout::new(&items, &[false]);
        assert_eq!(
            kinds(&layout),
            vec![
                RowKind::Heading(Heading::Pinned),
                RowKind::Workspace { index: 0, nested: false },
                RowKind::Heading(Heading::Workspaces),
                RowKind::Folder { run: 0, group: 0, count: 2, collapsed: false, hidden_attention: false },
                RowKind::Workspace { index: 1, nested: true },
                RowKind::Workspace { index: 2, nested: true },
                RowKind::Workspace { index: 3, nested: false },
            ]
        );
        assert_eq!(layout.runs, vec![1..3]);
        assert_eq!(layout.height(), 7.0 * Size::ROW);
        assert_eq!(layout.rows[4].top, 4.0 * Size::ROW);
    }

    #[test]
    fn no_pinned_heading_without_pins() {
        let layout = ListLayout::new(&[ws(false, None)], &[]);
        assert_eq!(
            kinds(&layout),
            vec![RowKind::Heading(Heading::Workspaces), RowKind::Workspace { index: 0, nested: false }]
        );
    }

    #[test]
    fn a_collapsed_folder_keeps_the_active_member_and_flags_hidden_attention() {
        let mut items = [ws(false, Some(0)), ws(false, Some(0)), ws(false, Some(0))];
        items[1].active = true;
        items[2].attention = true;
        let layout = ListLayout::new(&items, &[true]);
        assert_eq!(
            kinds(&layout),
            vec![
                RowKind::Heading(Heading::Workspaces),
                RowKind::Folder { run: 0, group: 0, count: 3, collapsed: true, hidden_attention: true },
                RowKind::Workspace { index: 1, nested: true },
            ]
        );
        // The shown member's own attention is not "hidden".
        items[2].attention = false;
        items[1].attention = true;
        let layout = ListLayout::new(&items, &[true]);
        assert!(matches!(layout.rows[1].kind, RowKind::Folder { hidden_attention: false, .. }));
    }

    #[test]
    fn a_folder_on_its_way_shrinks_the_members_it_hides() {
        let mut items = [ws(false, Some(0)), ws(false, Some(0)), ws(false, None)];
        items[0].active = true;
        let layout = ListLayout::folding(&items, &[true], &[0.5]);
        let heights: Vec<f32> = layout.rows.iter().map(|r| r.height).collect();
        assert_eq!(heights, vec![Size::ROW, Size::ROW, Size::ROW, Size::ROW / 2.0, Size::ROW]);
        assert_eq!(layout.rows[4].top, 3.5 * Size::ROW);
        assert_eq!(layout.height(), 4.5 * Size::ROW);
        // Folded all the way: the hidden member has no row.
        assert_eq!(ListLayout::folding(&items, &[true], &[0.0]), ListLayout::new(&items, &[true]));
    }

    #[test]
    fn hover_splits_rows_into_insertion_halves_and_a_middle() {
        let items = [ws(false, None), ws(false, Some(0)), ws(false, Some(0))];
        let layout = ListLayout::new(&items, &[false]);
        let row = Size::ROW;
        // Row 1 is workspace 0.
        assert_eq!(layout.hover_at(row + 2.0), Hover { header: None, middle: None, insertion: 0 });
        assert_eq!(layout.hover_at(row + row / 2.0), Hover { header: None, middle: Some(0), insertion: 1 });
        // Row 2 is the folder.
        assert_eq!(layout.hover_at(2.0 * row + 2.0), Hover { header: Some((0, 0)), middle: None, insertion: 1 });
        assert_eq!(layout.hover_at(2.0 * row + row - 1.0).insertion, 3);
        // The heading inserts before the first unpinned workspace.
        assert_eq!(layout.hover_at(2.0).insertion, 0);
        // Past the end appends; above the list goes first.
        assert_eq!(layout.hover_at(100.0 * row).insertion, 3);
        assert_eq!(layout.hover_at(-5.0).insertion, 0);
    }

    #[test]
    fn hover_resolves_through_the_shared_rules() {
        let items = [ws(false, None), ws(false, None), ws(false, Some(0))];
        let layout = ListLayout::new(&items, &[false]);
        let row = Size::ROW;
        // Workspace 0 dropped on the folder row joins its group.
        let folder = layout.hover_at(3.0 * row + 2.0);
        assert_eq!(rules::resolve(folder, 0, &items), Some(rules::Drop::JoinGroup(0)));
        // On workspace 1's middle it stacks.
        let middle = layout.hover_at(2.0 * row + row / 2.0);
        assert_eq!(rules::resolve(middle, 0, &items), Some(rules::Drop::Stack(1)));
    }

    #[test]
    fn indicator_sits_above_the_next_row_or_under_the_last() {
        let items = [ws(false, None), ws(false, Some(0)), ws(false, Some(0))];
        let layout = ListLayout::new(&items, &[true]);
        let row = Size::ROW;
        assert_eq!(layout.indicator_y(0), row);
        // Before the run's first member: above its folder.
        assert_eq!(layout.indicator_y(1), 2.0 * row);
        // Members of a collapsed folder are hidden: past them is the end.
        assert_eq!(layout.indicator_y(3), layout.height());
    }

    #[test]
    fn section_is_capped_and_scroll_clamped() {
        assert_eq!(section_height(100.0, 1000.0, 0.4), 100.0);
        assert_eq!(section_height(900.0, 1000.0, 0.4), 400.0);
        assert_eq!(clamp_scroll(-3.0, 500.0, 400.0), 0.0);
        assert_eq!(clamp_scroll(300.0, 500.0, 400.0), 100.0);
        assert_eq!(clamp_scroll(30.0, 100.0, 400.0), 0.0);
    }

    #[test]
    fn most_urgent_prefers_input_then_errors() {
        use boo_core::agents::State;
        assert_eq!(most_urgent([State::Done, State::NeedsInput, State::Working]), Some(State::NeedsInput));
        assert_eq!(most_urgent([State::Working, State::Error]), Some(State::Error));
        assert_eq!(most_urgent([]), None);
    }
}
