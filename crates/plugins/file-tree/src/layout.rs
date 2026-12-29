//! The tree's display list: the flattened rows plus the inline name field,
//! and the folder headers that stick to the top while their contents
//! scroll. Pure, so both are unit-tested.

use boo_plugin::tree_row;

use crate::model::{Row, RowKind};

/// One line of the display list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    /// The row at this index of the flattened rows.
    Row(usize),
    /// The text field for a new or renamed item.
    Edit { depth: usize },
}

/// Where the inline name field goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditSpot<'a> {
    /// A new item at the top level.
    Top,
    /// A new item inside this open folder.
    Into(&'a str),
    /// In place of this item's row.
    Rename(&'a str),
}

/// `rows` as lines, with the name field at `spot`. A new item in an empty
/// folder takes the place of its "Empty" note.
pub fn lines(rows: &[Row], spot: Option<EditSpot>) -> Vec<Line> {
    let mut out = Vec::with_capacity(rows.len() + 1);
    if spot == Some(EditSpot::Top) {
        out.push(Line::Edit { depth: 0 });
    }
    let mut skip_empty = false;
    for (index, row) in rows.iter().enumerate() {
        if skip_empty {
            skip_empty = false;
            if row.kind == RowKind::Empty {
                continue;
            }
        }
        let path = match &row.kind {
            RowKind::Node(entry) => Some(entry.path.as_str()),
            _ => None,
        };
        match spot {
            Some(EditSpot::Rename(target)) if path == Some(target) => out.push(Line::Edit { depth: row.depth }),
            Some(EditSpot::Into(dir)) if path == Some(dir) && row.expanded => {
                out.push(Line::Row(index));
                out.push(Line::Edit { depth: row.depth + 1 });
                skip_empty = true;
            }
            _ => out.push(Line::Row(index)),
        }
    }
    out
}

/// A line's depth and whether it is an open folder: what the sticky
/// headers need.
pub fn levels(rows: &[Row], lines: &[Line]) -> Vec<(usize, bool)> {
    lines
        .iter()
        .map(|line| match *line {
            Line::Row(i) => {
                let row = &rows[i];
                (row.depth, matches!(&row.kind, RowKind::Node(e) if e.is_dir) && row.expanded)
            }
            Line::Edit { depth } => (depth, false),
        })
        .collect()
}

/// A folder header pinned over the rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sticky {
    /// The header's line.
    pub index: usize,
    /// Its top, in list coordinates (line `i` naturally sits at `i * row`).
    pub y: f32,
}

/// The open folders whose header sticks when the list is scrolled down by
/// `offset` points: one per level, outermost first, at most `max`. The last
/// folder's header slides up as its contents end, so the next folder pushes
/// it out instead of overlapping it.
pub fn sticky_headers(levels: &[(usize, bool)], row: f32, offset: f32, max: usize) -> Vec<Sticky> {
    let mut out = Vec::new();
    if offset <= 0.0 || row <= 0.0 {
        return out;
    }
    while out.len() < max {
        let slot = out.len();
        let y = offset + slot as f32 * row;
        let probe = (y / row).floor() as usize;
        if probe >= levels.len() {
            break;
        }
        // The folder at this level that holds the row under the slot.
        let Some(folder) = levels[..=probe].iter().rposition(|&(depth, _)| depth <= slot) else { break };
        let (depth, open) = levels[folder];
        if depth != slot || !open || folder as f32 * row >= y {
            break;
        }
        let end = levels[folder + 1..].iter().position(|&(d, _)| d <= slot).map_or(levels.len(), |k| folder + 1 + k);
        let top = y.min(end as f32 * row - row);
        out.push(Sticky { index: folder, y: top });
        if top < y {
            break;
        }
    }
    out
}

/// Where the sticky headers end, in list coordinates, when the list is
/// scrolled down by `offset`: a line whose top lies above this is hidden
/// under them or above the view. Without headers it is `offset` itself.
pub fn header_bottom(levels: &[(usize, bool)], row: f32, offset: f32, max: usize) -> f32 {
    sticky_headers(levels, row, offset, max).iter().map(|s| s.y + row).fold(offset, f32::max)
}

/// The scroll offset that shows line `index` just below its sticky headers.
///
/// Scrolling the line itself to the top would hide it under its own folders.
/// Take the smallest lift (in lines) whose headers end at or above the line.
pub fn reveal_offset(levels: &[(usize, bool)], row: f32, index: usize, max: usize) -> f32 {
    let top = index as f32 * row;
    (0..=index.min(max))
        .map(|lift| (index - lift) as f32 * row)
        .find(|&offset| header_bottom(levels, row, offset, max) <= top)
        .unwrap_or_else(|| index.saturating_sub(max) as f32 * row)
}

/// [`tree_row::drop_folder`] for this tree's lines.
pub fn drop_folder(rows: &[Row], lines: &[Line], line: usize) -> Option<(usize, usize)> {
    let depth = |i: usize| match lines[i] {
        Line::Row(r) => rows[r].depth,
        Line::Edit { depth } => depth,
    };
    let is_folder = |i: usize| match lines[i] {
        Line::Row(r) => matches!(&rows[r].kind, RowKind::Node(entry) if entry.is_dir),
        Line::Edit { .. } => false,
    };
    tree_row::drop_folder(lines.len(), line, depth, is_folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Entry;

    fn node(path: &str, depth: usize, is_dir: bool, expanded: bool) -> Row {
        let name = path.rsplit('/').next().unwrap_or(path);
        Row { kind: RowKind::Node(Entry::new(name, path, is_dir)), depth, expanded }
    }

    fn rows() -> Vec<Row> {
        vec![
            node("/p/a", 0, true, true),          // 0
            node("/p/a/b", 1, true, true),        // 1
            node("/p/a/b/x.rs", 2, false, false), // 2
            node("/p/a/b/y.rs", 2, false, false), // 3
            node("/p/a/c.rs", 1, false, false),   // 4
            node("/p/d", 0, true, true),          // 5
            Row { kind: RowKind::Empty, depth: 1, expanded: false },
            node("/p/e.md", 0, false, false), // 7
        ]
    }

    #[test]
    fn lines_place_the_name_field() {
        let rows = rows();
        assert_eq!(lines(&rows, None).len(), rows.len());
        assert_eq!(lines(&rows, Some(EditSpot::Top))[0], Line::Edit { depth: 0 });
        let into = lines(&rows, Some(EditSpot::Into("/p/a/b")));
        assert_eq!(&into[1..4], &[Line::Row(1), Line::Edit { depth: 2 }, Line::Row(2)]);
        // The new item replaces the empty folder's note.
        let empty = lines(&rows, Some(EditSpot::Into("/p/d")));
        assert_eq!(&empty[5..], &[Line::Row(5), Line::Edit { depth: 1 }, Line::Row(7)]);
        let rename = lines(&rows, Some(EditSpot::Rename("/p/a/c.rs")));
        assert_eq!(rename[4], Line::Edit { depth: 1 });
        assert_eq!(rename.len(), rows.len());
    }

    #[test]
    fn a_drop_goes_to_the_folder_under_it() {
        let rows = rows();
        let lines = lines(&rows, None);
        let at = |line| drop_folder(&rows, &lines, line);
        assert_eq!(at(0), Some((0, 4)));
        assert_eq!(at(1), Some((1, 3)));
        assert_eq!(at(3), Some((1, 3)));
        assert_eq!(at(4), Some((0, 4)), "a file: the folder that holds it");
        assert_eq!(at(6), Some((5, 6)), "an empty folder's note");
        assert_eq!(at(7), None, "a file in the root");
    }

    #[test]
    fn levels_mark_open_folders() {
        let rows = rows();
        let levels = levels(&rows, &lines(&rows, None));
        assert_eq!(levels[0], (0, true));
        assert_eq!(levels[2], (2, false));
        assert_eq!(levels[6], (1, false));
    }

    #[test]
    fn headers_stick_per_level_and_get_pushed_up() {
        let rows = rows();
        let levels = levels(&rows, &lines(&rows, None));
        let h = 10.0;
        assert!(sticky_headers(&levels, h, 0.0, 5).is_empty());
        // Scrolled into a/b: both folders stick, stacked.
        assert_eq!(
            sticky_headers(&levels, h, 15.0, 5),
            vec![Sticky { index: 0, y: 15.0 }, Sticky { index: 1, y: 25.0 }]
        );
        // b ends at line 4, so its header slides up under a's.
        assert_eq!(
            sticky_headers(&levels, h, 22.0, 5),
            vec![Sticky { index: 0, y: 22.0 }, Sticky { index: 1, y: 30.0 }]
        );
        // a ends at line 5: its header is pushed out by d.
        assert_eq!(sticky_headers(&levels, h, 45.0, 5), vec![Sticky { index: 0, y: 40.0 }]);
        // d's own header sticks once it scrolls off.
        assert_eq!(sticky_headers(&levels, h, 55.0, 5), vec![Sticky { index: 5, y: 55.0 }]);
        // The cap holds.
        assert_eq!(sticky_headers(&levels, h, 15.0, 1).len(), 1);
    }

    #[test]
    fn header_bottom_covers_the_pinned_rows() {
        let rows = rows();
        let levels = levels(&rows, &lines(&rows, None));
        let h = 10.0;
        // No headers: only the lines above the view are hidden.
        assert_eq!(header_bottom(&levels, h, 0.0, 5), 0.0);
        // a and b stacked at 15 and 25: lines above 35 are hidden.
        assert_eq!(header_bottom(&levels, h, 15.0, 5), 35.0);
        // b slid up under a: a ends lowest.
        assert_eq!(header_bottom(&levels, h, 22.0, 5), 40.0);
    }

    #[test]
    fn reveal_lifts_a_line_clear_of_its_folders() {
        let rows = rows();
        let levels = levels(&rows, &lines(&rows, None));
        let h = 10.0;
        // y.rs (line 3) sits under a and b: two lines of lift.
        assert_eq!(reveal_offset(&levels, h, 3, 5), 10.0);
        assert!(header_bottom(&levels, h, 10.0, 5) <= 30.0);
        // A top-level row needs none.
        assert_eq!(reveal_offset(&levels, h, 7, 5), 70.0);
        // The first line goes to the top.
        assert_eq!(reveal_offset(&levels, h, 0, 5), 0.0);
        // With one header at most, y.rs needs one line.
        assert_eq!(reveal_offset(&levels, h, 3, 1), 20.0);
    }
}
