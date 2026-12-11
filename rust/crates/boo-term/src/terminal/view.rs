//! Reading the grid: cells, screen rows, scrolling, selection, search and hyperlinks.

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{self, Boundary, Column, Direction, Line, Point};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::search::RegexSearch;

use alacritty_terminal::term::cell::Flags as GridFlags;

use super::{convert, CellView, Flags, SelectionKind, Side, Terminal, WIDE_SPACER};

impl Terminal {
    /// The OSC 8 hyperlink of the visible cell at viewport `row`/`col`.
    pub fn hyperlink_at(&self, row: usize, col: usize) -> Option<String> {
        self.link_at(row, col).map(|link| link.uri().to_string())
    }

    pub(super) fn link_at(&self, row: usize, col: usize) -> Option<alacritty_terminal::term::cell::Hyperlink> {
        if row >= self.term.screen_lines() || col >= self.term.columns() {
            return None;
        }
        let line = Line(row as i32 - self.display_offset() as i32);
        self.term.grid()[line][Column(col)].hyperlink()
    }

    /// The visible cells of the OSC 8 hyperlink at viewport `row`/`col`, as
    /// `(row, first column, end column)` runs; empty without a link.
    pub fn hyperlink_runs(&self, row: usize, col: usize) -> Vec<(usize, usize, usize)> {
        let Some(link) = self.link_at(row, col) else { return Vec::new() };
        let grid = self.term.grid();
        let offset = self.display_offset() as i32;
        let mut runs = Vec::new();
        for r in 0..self.term.screen_lines() {
            let line = &grid[Line(r as i32 - offset)];
            let mut start = None;
            for c in 0..=self.term.columns() {
                let same = c < self.term.columns() && line[Column(c)].hyperlink().as_ref() == Some(&link);
                match (same, start) {
                    (true, None) => start = Some(c),
                    (false, Some(s)) => {
                        runs.push((r, s, c));
                        start = None;
                    }
                    _ => {}
                }
            }
        }
        runs
    }

    /// The live screen's rows joined with `'\n'`, trailing spaces and trailing
    /// blank rows removed. Ignores scrolling, so it always shows the program's screen.
    pub fn visible_text(&self) -> String {
        let mut lines: Vec<String> = Vec::with_capacity(self.term.screen_lines());
        let mut line = String::new();
        let mut current = 0;
        for cell in self.cells_at(0, false) {
            if cell.row != current {
                lines.push(line.trim_end_matches(' ').to_string());
                line.clear();
                current = cell.row;
            }
            if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                line.push(cell.c);
                line.extend(&cell.zerowidth);
            }
        }
        lines.push(line.trim_end_matches(' ').to_string());
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines.join("\n")
    }

    /// Visible cells, row by row, as scrolled (see [`Terminal::scroll_lines`]).
    pub fn cells(&self) -> impl Iterator<Item = CellView> + '_ {
        self.cells_at(self.display_offset(), true)
    }

    /// The visible cells of viewport `rows` (as scrolled), row by row in
    /// the order given; rows past the screen are skipped.
    pub fn cells_in_rows<'a>(&'a self, rows: impl Iterator<Item = usize> + 'a) -> impl Iterator<Item = CellView> + 'a {
        self.cells_of(self.display_offset(), true, rows)
    }

    /// The visible cell at viewport `row`/`col`, if it is on the screen.
    pub fn cell(&self, row: usize, col: usize) -> Option<CellView> {
        if col >= self.term.columns() {
            return None;
        }
        self.cells_in_rows(std::iter::once(row)).nth(col)
    }

    fn cells_at(&self, offset: usize, with_selection: bool) -> impl Iterator<Item = CellView> + '_ {
        self.cells_of(offset, with_selection, 0..self.term.grid().screen_lines())
    }

    fn cells_of<'a>(
        &'a self,
        offset: usize,
        with_selection: bool,
        rows: impl Iterator<Item = usize> + 'a,
    ) -> impl Iterator<Item = CellView> + 'a {
        let grid = self.term.grid();
        let screen_lines = grid.screen_lines();
        let offset = offset as i32;
        let cols = grid.columns();
        let selection = match &self.term.selection {
            Some(s) if with_selection && !s.is_empty() => s.to_range(&self.term),
            _ => None,
        };
        rows.filter(move |row| *row < screen_lines).flat_map(move |row| {
            let line_index = Line(row as i32 - offset);
            let line = &grid[line_index];
            (0..cols).map(move |col| {
                let cell = &line[Column(col)];
                let point = Point::new(line_index, Column(col));
                CellView {
                    row,
                    col,
                    c: cell.c,
                    fg: convert::color(cell.fg),
                    bg: convert::color(cell.bg),
                    flags: convert::flags(cell.flags),
                    zerowidth: cell.zerowidth().map(<[char]>::to_vec).unwrap_or_default(),
                    selected: selection.is_some_and(|range| range.contains(point)),
                }
            })
        })
    }

    /// Scrolls the view `delta` lines into history (positive) or back toward
    /// the live screen (negative), clamped to the history kept.
    pub fn scroll_lines(&mut self, delta: i32) {
        self.term.scroll_display(Scroll::Delta(delta));
        self.collect_events();
        self.sync_damage();
    }

    /// Scrolls by whole screens: positive pages go up into history.
    pub fn scroll_pages(&mut self, pages: i32) {
        let rows = self.term.screen_lines() as i32;
        self.scroll_lines(pages.saturating_mul(rows));
    }

    /// Shows the live screen again.
    pub fn scroll_to_bottom(&mut self) {
        if self.display_offset() != 0 {
            self.term.scroll_display(Scroll::Bottom);
            self.collect_events();
            self.sync_damage();
        }
    }

    /// How many lines the view is scrolled up into history; 0 at the bottom.
    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    /// Lines of history above the screen.
    pub fn history_size(&self) -> usize {
        self.term.grid().history_size()
    }

    // Screen rows: history and screen as one list, 0 = the oldest history
    // line. A row keeps its number while output scrolls (until history is
    // full), so a keyboard cursor stays on its text.

    /// History lines plus screen lines.
    pub fn screen_rows(&self) -> usize {
        self.history_size() + self.term.screen_lines()
    }

    /// The screen row at the top of the view.
    pub fn viewport_top(&self) -> usize {
        self.history_size().saturating_sub(self.display_offset())
    }

    /// The program's cursor as a screen row and column.
    pub fn cursor_screen_point(&self) -> (usize, usize) {
        let point = self.term.grid().cursor.point;
        let row = (self.history_size() as i32 + point.line.0).max(0) as usize;
        (row, point.column.0)
    }

    pub(super) fn screen_line(&self, row: usize) -> Line {
        let row = row.min(self.screen_rows().saturating_sub(1));
        Line(row as i32 - self.history_size() as i32)
    }

    /// One screen row, one char per cell; the spacer after a wide character
    /// is [`WIDE_SPACER`]. Combining marks are left out.
    pub fn screen_row(&self, row: usize) -> Vec<char> {
        let line = &self.term.grid()[self.screen_line(row)];
        (0..self.term.columns())
            .map(|col| {
                let cell = &line[Column(col)];
                if cell.flags.intersects(GridFlags::WIDE_CHAR_SPACER | GridFlags::LEADING_WIDE_CHAR_SPACER) {
                    WIDE_SPACER
                } else {
                    cell.c
                }
            })
            .collect()
    }

    /// Scrolls so screen row `top` is at the top of the view, as far as history allows.
    pub fn scroll_to_row(&mut self, top: usize) {
        let offset = self.history_size().saturating_sub(top) as i32;
        let delta = offset - self.display_offset() as i32;
        if delta != 0 {
            self.scroll_lines(delta);
        }
    }

    /// The combining marks on screen row `row`, as `(column, marks)` for the
    /// cells that carry any; [`Terminal::screen_row`] holds only base chars.
    pub fn screen_row_marks(&self, row: usize) -> Vec<(usize, Vec<char>)> {
        let line = &self.term.grid()[self.screen_line(row)];
        (0..self.term.columns())
            .filter_map(|col| line[Column(col)].zerowidth().map(|marks| (col, marks.to_vec())))
            .filter(|(_, marks)| !marks.is_empty())
            .collect()
    }

    /// The text from screen point `start` to `end` (`(row, column)`, both
    /// inclusive), lines joined with `'\n'`, trailing blanks dropped.
    pub fn screen_text(&self, start: (usize, usize), end: (usize, usize)) -> String {
        let last = self.term.columns().saturating_sub(1);
        let point = |(row, col): (usize, usize)| Point::new(self.screen_line(row), Column(col.min(last)));
        self.term.bounds_to_string(point(start), point(end))
    }

    /// Grid point for viewport `row`/`col`, clamped to the screen.
    fn point(&self, row: usize, col: usize) -> Point {
        let rows = self.term.screen_lines().max(1);
        let cols = self.term.columns().max(1);
        let line = row.min(rows - 1) as i32 - self.display_offset() as i32;
        Point::new(Line(line), Column(col.min(cols - 1)))
    }

    /// Starts a selection at viewport `row`/`col`, replacing any other.
    pub fn start_selection(&mut self, kind: SelectionKind, row: usize, col: usize, side: Side) {
        let point = self.point(row, col);
        self.term.selection = Some(Selection::new(kind.into(), point, convert::side(side)));
        self.touch_all();
    }

    /// Moves the end of the selection to viewport `row`/`col`.
    pub fn update_selection(&mut self, row: usize, col: usize, side: Side) {
        let point = self.point(row, col);
        if let Some(selection) = self.term.selection.as_mut() {
            selection.update(point, convert::side(side));
            self.touch_all();
        }
    }

    pub fn clear_selection(&mut self) {
        if self.term.selection.take().is_some() {
            self.touch_all();
        }
    }

    /// True when a non-empty selection exists.
    pub fn has_selection(&self) -> bool {
        self.term.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    /// The selected text, lines joined with `'\n'`; `None` without a selection.
    pub fn selection_text(&self) -> Option<String> {
        if !self.has_selection() {
            return None;
        }
        self.term.selection_to_string().filter(|text| !text.is_empty())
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
        let Ok(mut regex) = RegexSearch::new(&escape_regex(text)) else { return false };
        let last = self.term.selection.as_ref().and_then(|selection| selection.to_range(&self.term));
        let origin = match (last, up) {
            (Some(range), true) => range.start.sub(&self.term, Boundary::None, 1),
            (Some(range), false) => range.end.add(&self.term, Boundary::None, 1),
            (None, true) => {
                let bottom = self.term.screen_lines() as i32 - 1 - self.display_offset() as i32;
                Point::new(Line(bottom), self.term.last_column())
            }
            (None, false) => Point::new(Line(-(self.display_offset() as i32)), Column(0)),
        };
        let (direction, side) =
            if up { (Direction::Left, index::Side::Right) } else { (Direction::Right, index::Side::Left) };
        let Some(found) = self.term.search_next(&mut regex, origin, direction, side, None) else {
            return false;
        };
        let mut selection = Selection::new(SelectionType::Simple, *found.start(), index::Side::Left);
        selection.update(*found.end(), index::Side::Right);
        self.term.selection = Some(selection);
        self.term.scroll_to_point(*found.start());
        self.touch_all();
        true
    }
}

/// `text` as a regex that matches it literally.
fn escape_regex(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}
