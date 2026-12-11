//! Reading the grid: cells, screen rows, scrolling, selection, search and hyperlinks.

use super::{CellView, Flags, SelectionKind, Side, Terminal};

impl Terminal {
    /// The OSC 8 hyperlink of the visible cell at viewport `row`/`col`.
    pub fn hyperlink_at(&self, row: usize, col: usize) -> Option<String> {
        self.grid.hyperlink_at(row, col)
    }

    /// The visible cells of the OSC 8 hyperlink at viewport `row`/`col`, as
    /// `(row, first column, end column)` runs; empty without a link.
    pub fn hyperlink_runs(&self, row: usize, col: usize) -> Vec<(usize, usize, usize)> {
        self.grid.hyperlink_runs(row, col)
    }

    /// The live screen's rows joined with `'\n'`, trailing spaces and trailing
    /// blank rows removed. Ignores scrolling, so it always shows the program's screen.
    pub fn visible_text(&self) -> String {
        let mut lines: Vec<String> = Vec::with_capacity(self.grid.rows());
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
        if col >= self.grid.cols() {
            return None;
        }
        self.cells_in_rows(std::iter::once(row)).nth(col)
    }

    fn cells_at(&self, offset: usize, with_selection: bool) -> impl Iterator<Item = CellView> + '_ {
        self.cells_of(offset, with_selection, 0..self.grid.rows())
    }

    fn cells_of<'a>(
        &'a self,
        offset: usize,
        with_selection: bool,
        rows: impl Iterator<Item = usize> + 'a,
    ) -> impl Iterator<Item = CellView> + 'a {
        let screen_lines = self.grid.rows();
        let top = self.history_size().saturating_sub(offset);
        rows.filter(move |row| *row < screen_lines)
            .flat_map(move |row| self.grid.row_cells(top + row, row, with_selection))
    }

    /// Scrolls the view `delta` lines into history (positive) or back toward
    /// the live screen (negative), clamped to the history kept.
    pub fn scroll_lines(&mut self, delta: i32) {
        self.grid.scroll(delta);
        self.collect_events();
        self.sync_damage();
    }

    /// Scrolls by whole screens: positive pages go up into history.
    pub fn scroll_pages(&mut self, pages: i32) {
        let rows = self.grid.rows() as i32;
        self.scroll_lines(pages.saturating_mul(rows));
    }

    /// Shows the live screen again.
    pub fn scroll_to_bottom(&mut self) {
        if self.display_offset() != 0 {
            self.grid.scroll_bottom();
            self.collect_events();
            self.sync_damage();
        }
    }

    /// How many lines the view is scrolled up into history; 0 at the bottom.
    pub fn display_offset(&self) -> usize {
        self.grid.display_offset()
    }

    /// Lines of history above the screen.
    pub fn history_size(&self) -> usize {
        self.grid.history()
    }

    // Screen rows: history and screen as one list, 0 = the oldest history
    // line. A row keeps its number while output scrolls (until history is
    // full), so a keyboard cursor stays on its text.

    /// History lines plus screen lines.
    pub fn screen_rows(&self) -> usize {
        self.history_size() + self.grid.rows()
    }

    /// The screen row at the top of the view.
    pub fn viewport_top(&self) -> usize {
        self.history_size().saturating_sub(self.display_offset())
    }

    /// The program's cursor as a screen row and column.
    pub fn cursor_screen_point(&self) -> (usize, usize) {
        let (row, col) = self.grid.cursor();
        (self.history_size() + row, col)
    }

    /// One screen row, one char per cell; the spacer after a wide character
    /// is [`super::WIDE_SPACER`]. Combining marks are left out.
    pub fn screen_row(&self, row: usize) -> Vec<char> {
        self.grid.screen_row(row)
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
        self.grid.screen_row_marks(row)
    }

    /// The text from screen point `start` to `end` (`(row, column)`, both
    /// inclusive), lines joined with `'\n'`, trailing blanks dropped.
    pub fn screen_text(&self, start: (usize, usize), end: (usize, usize)) -> String {
        self.grid.screen_text(start, end)
    }

    /// Screen point for viewport `row`/`col`, clamped to the screen.
    fn point(&self, row: usize, col: usize) -> (usize, usize) {
        let rows = self.grid.rows().max(1);
        let cols = self.grid.cols().max(1);
        (self.viewport_top() + row.min(rows - 1), col.min(cols - 1))
    }

    /// Starts a selection at viewport `row`/`col`, replacing any other.
    pub fn start_selection(&mut self, kind: SelectionKind, row: usize, col: usize, side: Side) {
        let at = self.point(row, col);
        self.grid.start_selection(kind, at, side);
        self.touch_all();
    }

    /// Moves the end of the selection to viewport `row`/`col`.
    pub fn update_selection(&mut self, row: usize, col: usize, side: Side) {
        let at = self.point(row, col);
        self.grid.update_selection(at, side);
        self.touch_all();
    }

    pub fn clear_selection(&mut self) {
        if self.grid.clear_selection() {
            self.touch_all();
        }
    }

    /// True when a non-empty selection exists.
    pub fn has_selection(&self) -> bool {
        self.grid.has_selection()
    }

    /// The selected text, lines joined with `'\n'`; `None` without a selection.
    pub fn selection_text(&self) -> Option<String> {
        if !self.has_selection() {
            return None;
        }
        self.grid.selection_text().filter(|text| !text.is_empty())
    }

    /// The selection as screen points `(row, col)`, both ends inclusive;
    /// `None` without one.
    pub(super) fn selection_range(&self) -> Option<((usize, usize), (usize, usize))> {
        self.grid.selection_range()
    }

    /// Finds `text` as typed (case-insensitive unless it has a capital), over
    /// the whole history. It starts next to the selection (the last match) or,
    /// without one, at the bottom of the view going `up` and at its top going
    /// down, and wraps around. A match is selected and scrolled into view;
    /// false when there is none.
    pub fn find(&mut self, text: &str, up: bool) -> bool {
        if text.is_empty() || !self.grid.find(text, up) {
            return false;
        }
        self.touch_all();
        true
    }
}

/// Appends to `runs` the `(row, first column, end column)` runs of the
/// columns of `row` for which `same` yields true.
pub(super) fn push_runs(row: usize, same: impl Iterator<Item = bool>, runs: &mut Vec<(usize, usize, usize)>) {
    let mut start = None;
    // The trailing `false` closes a run that reaches the last column.
    for (col, same) in same.chain([false]).enumerate() {
        match (same, start) {
            (true, None) => start = Some(col),
            (false, Some(first)) => {
                runs.push((row, first, col));
                start = None;
            }
            _ => {}
        }
    }
}
