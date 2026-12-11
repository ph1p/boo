//! Selection, search and screen text, shared by both cores: they read rows
//! through [`RowText`] and the rules here decide the rest.
//!
//! A selection end is an absolute line (see [`Terminal::dropped`]), so it
//! stays on its text as output scrolls, and goes once the line is gone.

use super::{RowText, SelectionKind, Side, Terminal, WIDE_SPACER};

/// A screen point: screen row and column, ordered row first.
type At = (usize, usize);

/// Chars a double click stops at, as alacritty's default.
const SEMANTIC_ESCAPES: &str = ",│`|:\"' ()[]{}<>\t";

/// A selection end: absolute line, column and side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Anchor {
    line: u64,
    col: usize,
    side: Side,
}

impl Anchor {
    fn pos(&self) -> (u64, usize) {
        (self.line, self.col)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Selection {
    kind: SelectionKind,
    start: Anchor,
    end: Anchor,
}

/// A selection as screen points, both ends included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Range {
    start: At,
    end: At,
    block: bool,
}

impl Range {
    pub(super) fn contains(&self, (row, col): At) -> bool {
        if self.block {
            (self.start.0..=self.end.0).contains(&row) && (self.start.1..=self.end.1).contains(&col)
        } else {
            self.start <= (row, col) && (row, col) <= self.end
        }
    }
}

/// One row read at a time: walks that stay on a row read it once.
struct RowCache<'a> {
    terminal: &'a Terminal,
    row: Option<usize>,
    text: RowText,
}

impl<'a> RowCache<'a> {
    fn new(terminal: &'a Terminal) -> Self {
        RowCache { terminal, row: None, text: RowText::default() }
    }

    fn get(&mut self, row: usize) -> &RowText {
        if self.row != Some(row) {
            self.terminal.read_row(row, &mut self.text);
            self.row = Some(row);
        }
        &self.text
    }
}

impl Terminal {
    // Rows.

    fn clamp_row(&self, row: usize) -> usize {
        row.min(self.screen_rows().saturating_sub(1))
    }

    /// Reads screen row `row` (clamped to the screen) into `out`.
    pub(super) fn read_row(&self, row: usize, out: &mut RowText) {
        out.clear();
        self.grid.read_row(self.clamp_row(row), out);
    }

    pub(super) fn row_text(&self, row: usize) -> RowText {
        let mut text = RowText::default();
        self.read_row(row, &mut text);
        text
    }

    /// Whether screen row `row` goes on in the next one (soft wrap).
    pub(super) fn wraps(&self, row: usize) -> bool {
        self.grid.wraps(self.clamp_row(row))
    }

    /// One screen row, one char per cell; the spacer after a wide character
    /// is [`super::WIDE_SPACER`]. Combining marks are left out.
    pub fn screen_row(&self, row: usize) -> Vec<char> {
        self.row_text(row).chars
    }

    /// The combining marks on screen row `row`, as `(column, marks)` for the
    /// cells that carry any; [`Terminal::screen_row`] holds only base chars.
    pub fn screen_row_marks(&self, row: usize) -> Vec<(usize, Vec<char>)> {
        self.row_text(row).marks
    }

    // Text.

    /// Screen row `row` from `start` to `end` (both included), as alacritty
    /// writes a line: a newline after a row that does not wrap.
    fn line_text(&self, row: usize, start: usize, end: usize, include_wrapped_wide: bool) -> String {
        let line = self.row_text(row);
        let cols = line.chars.len();
        let last = cols.saturating_sub(1);
        // Columns up to the last non-blank cell; every column when the row wraps.
        let length = if line.wraps {
            cols
        } else {
            (0..cols).rposition(|col| line.chars[col] != ' ' || !line.marks_at(col).is_empty()).map_or(0, |i| i + 1)
        };
        let length = length.min(end + 1);
        let spacer_tail = |col: usize| line.chars.get(col) == Some(&WIDE_SPACER) && !(line.head && col == last);
        let mut start = start.min(last);
        if start > 0 && spacer_tail(start) {
            start -= 1;
        }
        let mut text = String::new();
        for col in start..length {
            let c = line.chars[col];
            if c != WIDE_SPACER {
                text.push(c);
                text.extend(line.marks_at(col));
            }
        }
        if end + 1 >= cols && !line.wraps {
            text.push('\n');
        }
        if length == cols && cols >= 2 && line.head && include_wrapped_wide && row + 1 < self.screen_rows() {
            if let Some(&c) = self.row_text(row + 1).chars.first() {
                text.push(c);
            }
        }
        text
    }

    fn bounds_text(&self, start: At, end: At) -> String {
        let last = self.grid.cols() - 1;
        let mut text = String::new();
        for row in start.0..=end.0 {
            let from = if row == start.0 { start.1 } else { 0 };
            let to = if row == end.0 { end.1 } else { last };
            text += &self.line_text(row, from, to, row == end.0);
        }
        text.strip_suffix('\n').map(str::to_owned).unwrap_or(text)
    }

    /// The text from screen point `start` to `end` (`(row, column)`, both
    /// inclusive), lines joined with `'\n'`, trailing blanks dropped.
    pub fn screen_text(&self, start: At, end: At) -> String {
        let last = self.grid.cols() - 1;
        let start = (self.clamp_row(start.0), start.1.min(last));
        let end = (self.clamp_row(end.0), end.1.min(last));
        self.bounds_text(start, end)
    }

    // Selection.

    /// Screen point for viewport `row`/`col`, clamped to the screen.
    fn point(&self, row: usize, col: usize) -> At {
        let rows = self.grid.rows().max(1);
        let cols = self.grid.cols().max(1);
        (self.viewport_top() + row.min(rows - 1), col.min(cols - 1))
    }

    fn anchor(&self, (row, col): At, side: Side) -> Anchor {
        Anchor { line: self.dropped + row as u64, col, side }
    }

    /// Starts a selection at viewport `row`/`col`, replacing any other.
    pub fn start_selection(&mut self, kind: SelectionKind, row: usize, col: usize, side: Side) {
        let anchor = self.anchor(self.point(row, col), side);
        self.selection = Some(Selection { kind, start: anchor, end: anchor });
        self.touch_all();
    }

    /// Moves the end of the selection to viewport `row`/`col`.
    pub fn update_selection(&mut self, row: usize, col: usize, side: Side) {
        let anchor = self.anchor(self.point(row, col), side);
        if let Some(selection) = self.selection.as_mut() {
            selection.end = anchor;
        }
        self.touch_all();
    }

    pub fn clear_selection(&mut self) {
        if self.selection.take().is_some() {
            self.touch_all();
        }
    }

    /// True when a non-empty selection exists.
    pub fn has_selection(&self) -> bool {
        self.range().is_some()
    }

    /// The selection as screen points `(row, col)`, both ends inclusive;
    /// `None` without one.
    pub(super) fn selection_range(&self) -> Option<(At, At)> {
        self.range().map(|range| (range.start, range.end))
    }

    /// The selection as screen points; `None` when there is none or it is empty.
    pub(super) fn range(&self) -> Option<Range> {
        let selection = self.selection?;
        let (mut start, mut end) = (selection.start, selection.end);
        if start.pos() > end.pos() {
            std::mem::swap(&mut start, &mut end);
        }
        let cols = self.grid.cols();
        let (start, end, block) = match selection.kind {
            SelectionKind::Simple => {
                let empty = start == end
                    || (start.side == Side::Right
                        && end.side == Side::Left
                        && start.line == end.line
                        && start.col + 1 == end.col);
                if empty {
                    return None;
                }
                let (mut s, mut e) = (start.pos(), end.pos());
                if end.side == Side::Left && start.pos() != end.pos() {
                    if e.1 == 0 {
                        e = (e.0.checked_sub(1)?, cols - 1);
                    } else {
                        e.1 -= 1;
                    }
                }
                if start.side == Side::Right && start.pos() != end.pos() {
                    s.1 += 1;
                    if s.1 >= cols {
                        s = (s.0 + 1, 0);
                    }
                }
                (s, e, false)
            }
            SelectionKind::Block => {
                let (a, b) = (selection.start, selection.end);
                let empty = (a.col == b.col && a.side == b.side)
                    || (a.col + 1 == b.col && a.side == Side::Right && b.side == Side::Left)
                    || (b.col + 1 == a.col && a.side == Side::Left && b.side == Side::Right);
                if empty {
                    return None;
                }
                let (mut start, mut end) = (start, end);
                if start.col > end.col {
                    std::mem::swap(&mut start.side, &mut end.side);
                    std::mem::swap(&mut start.col, &mut end.col);
                }
                let (mut s, mut e) = (start.pos(), end.pos());
                if end.side == Side::Left && start.pos() != end.pos() && e.1 > 0 {
                    e.1 -= 1;
                }
                if start.side == Side::Right && start.pos() != end.pos() {
                    s.1 += 1;
                }
                (s, e, true)
            }
            SelectionKind::Semantic | SelectionKind::Lines => {
                let s = self.to_screen(start.pos())?;
                let e = self.to_screen(end.pos())?;
                let (s, e) = if selection.kind == SelectionKind::Semantic {
                    let mut rows = RowCache::new(self);
                    (self.semantic_left(&mut rows, s), self.semantic_right(&mut rows, e))
                } else {
                    (self.line_left(s), self.line_right(e))
                };
                return Some(Range { start: s, end: e, block: false });
            }
        };
        let end = self.to_screen(end)?;
        let start = self.to_screen(start).unwrap_or((0, 0));
        (start <= end || block).then_some(Range { start, end, block })
    }

    /// Absolute `(line, col)` as a screen point; `None` once gone or past the end.
    fn to_screen(&self, (line, col): (u64, usize)) -> Option<At> {
        let row = line.checked_sub(self.dropped)? as usize;
        (row < self.screen_rows()).then(|| (row, col.min(self.grid.cols() - 1)))
    }

    fn escape(c: char) -> bool {
        c != WIDE_SPACER && SEMANTIC_ESCAPES.contains(c)
    }

    fn semantic_left(&self, rows: &mut RowCache, (row, mut col): At) -> At {
        let last = self.grid.cols() - 1;
        if col > 0 && rows.get(row).chars[col] == WIDE_SPACER {
            col -= 1;
        }
        let mut at = (row, col);
        if col == last && !rows.get(row).wraps {
            return at;
        }
        loop {
            let prev = match at {
                (row, col) if col > 0 => (row, col - 1),
                (row, _) if row > 0 => (row - 1, last),
                _ => break,
            };
            let line = rows.get(prev.0);
            if Self::escape(line.chars[prev.1]) || (prev.1 == last && !line.wraps) {
                break;
            }
            at = prev;
        }
        at
    }

    fn semantic_right(&self, rows: &mut RowCache, at: At) -> At {
        let last = self.grid.cols() - 1;
        let total = self.screen_rows();
        let mut at = at;
        if at.1 < last && rows.get(at.0).chars[at.1 + 1] == WIDE_SPACER {
            at.1 += 1;
        }
        if at.1 == last && !rows.get(at.0).wraps {
            return at;
        }
        loop {
            let next = match at {
                (row, col) if col < last => (row, col + 1),
                (row, _) if row + 1 < total => (row + 1, 0),
                _ => break,
            };
            let line = rows.get(next.0);
            if Self::escape(line.chars[next.1]) {
                break;
            }
            at = next;
            if at.1 == last && !line.wraps {
                break;
            }
        }
        at
    }

    fn line_left(&self, (mut row, _): At) -> At {
        while row > 0 && self.wraps(row - 1) {
            row -= 1;
        }
        (row, 0)
    }

    fn line_right(&self, (mut row, _): At) -> At {
        while self.wraps(row) && row + 1 < self.screen_rows() {
            row += 1;
        }
        (row, self.grid.cols() - 1)
    }

    /// The selected text, lines joined with `'\n'`; `None` without a selection.
    pub fn selection_text(&self) -> Option<String> {
        let range = self.range()?;
        let kind = self.selection?.kind;
        let (start, end) = (range.start, range.end);
        let text = match kind {
            SelectionKind::Block => {
                let mut text = String::new();
                for row in start.0..end.0 {
                    text += self.line_text(row, start.1, end.1, start.1 != 0).trim_end();
                    text += "\n";
                }
                text += self.line_text(end.0, start.1, end.1, true).trim_end();
                text
            }
            SelectionKind::Lines => self.bounds_text(start, end) + "\n",
            _ => self.bounds_text(start, end),
        };
        (!text.is_empty()).then_some(text)
    }

    // Search.

    /// Every match of `text` over history and screen, in order, as
    /// `(first cell, last cell)`. Matches run across soft-wrapped rows.
    fn matches(&self, text: &str) -> Vec<(At, At)> {
        let fold = !text.chars().any(char::is_uppercase);
        let norm = |c: char| if fold { c.to_lowercase().next().unwrap_or(c) } else { c };
        let needle: Vec<char> = text.chars().map(norm).collect();
        let mut found = Vec::new();
        let mut line: Vec<(char, At)> = Vec::new();
        let mut row_text = RowText::default();
        let total = self.screen_rows();
        for row in 0..total {
            self.read_row(row, &mut row_text);
            for (col, &c) in row_text.chars.iter().enumerate() {
                if c != WIDE_SPACER {
                    line.push((norm(c), (row, col)));
                }
            }
            if row_text.wraps && row + 1 < total {
                continue;
            }
            if line.len() >= needle.len() {
                for i in 0..=line.len() - needle.len() {
                    if line[i..i + needle.len()].iter().map(|(c, _)| *c).eq(needle.iter().copied()) {
                        found.push((line[i].1, line[i + needle.len() - 1].1));
                    }
                }
            }
            line.clear();
        }
        found
    }

    /// Finds `text` as typed (case-insensitive unless it has a capital), over
    /// the whole history. It starts next to the selection (the last match) or,
    /// without one, at the bottom of the view going `up` and at its top going
    /// down, and wraps around. A match is selected and scrolled into view;
    /// false when there is none.
    pub fn find(&mut self, text: &str, up: bool) -> bool {
        if text.is_empty() {
            return false;
        }
        let matches = self.matches(text);
        let (Some(&first), Some(&last)) = (matches.first(), matches.last()) else { return false };
        let selected = self.range();
        let top = self.viewport_top();
        let bottom = (top + self.grid.rows() - 1, self.grid.cols() - 1);
        let found = if up {
            let before = |m: &&(At, At)| match selected {
                Some(range) => m.1 < range.start,
                None => m.1 <= bottom,
            };
            matches.iter().rev().find(before).copied().unwrap_or(last)
        } else {
            let after = |m: &&(At, At)| match selected {
                Some(range) => m.0 > range.end,
                None => m.0 >= (top, 0),
            };
            matches.iter().find(after).copied().unwrap_or(first)
        };
        self.selection = Some(Selection {
            kind: SelectionKind::Simple,
            start: self.anchor(found.0, Side::Left),
            end: self.anchor(found.1, Side::Right),
        });
        self.scroll_to_show(found.0 .0);
        self.touch_all();
        true
    }

    /// Scrolls the least that shows screen row `row`.
    fn scroll_to_show(&mut self, row: usize) {
        let top = self.viewport_top();
        let rows = self.grid.rows();
        if row < top {
            self.grid.scroll((top - row) as i32);
        } else if row >= top + rows {
            self.grid.scroll(-((row - (top + rows - 1)) as i32));
        }
    }
}
