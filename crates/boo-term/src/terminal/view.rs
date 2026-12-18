//! Reading the grid: cells, scrolling and hyperlinks.

use std::borrow::Cow;

use super::{CellView, Flags, Terminal};

/// A row's cells, owned or borrowed from a core's frame, handed out owned.
enum RowCells<'a> {
    Borrowed(std::slice::Iter<'a, CellView>),
    Owned(std::vec::IntoIter<CellView>),
}

impl Iterator for RowCells<'_> {
    type Item = CellView;

    fn next(&mut self) -> Option<CellView> {
        match self {
            RowCells::Borrowed(cells) => cells.next().cloned(),
            RowCells::Owned(cells) => cells.next(),
        }
    }
}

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
        let range = if with_selection { self.range() } else { None };
        rows.filter(move |row| *row < screen_lines).flat_map(move |row| {
            let cells = match self.grid.row_cells(top + row) {
                Cow::Borrowed(cells) => RowCells::Borrowed(cells.iter()),
                Cow::Owned(cells) => RowCells::Owned(cells.into_iter()),
            };
            cells.map(move |mut cell| {
                cell.row = row;
                cell.selected = range.is_some_and(|range| range.contains((top + row, cell.col)));
                cell
            })
        })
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

    /// Scrolls so screen row `top` is at the top of the view, as far as history allows.
    pub fn scroll_to_row(&mut self, top: usize) {
        let offset = self.history_size().saturating_sub(top) as i32;
        let delta = offset - self.display_offset() as i32;
        if delta != 0 {
            self.scroll_lines(delta);
        }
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
