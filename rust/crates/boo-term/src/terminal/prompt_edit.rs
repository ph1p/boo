//! Editing the shell's command line with the mouse: a click moves the cursor
//! there and a selection in it can be deleted, as in a text editor. The
//! terminal only sees screen cells, so both come out as keys for the shell's
//! line editor: arrows to move, backspaces to delete.
//!
//! The command line is known from shell-integration marks: it starts at the
//! `Input` mark after the last `Prompt` (OSC 133 `B`, or where the cursor
//! stood at the first key typed, see [`Terminal::note_input`]) and runs to the
//! end of the cursor's (soft-wrapped) line.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Column;

use alacritty_terminal::term::cell::Flags;

use super::{MarkKind, Terminal};

/// A screen point: screen row (history included, see
/// [`Terminal::screen_rows`]) and column, ordered row first.
type At = (usize, usize);

/// Keys that edit the command line: move the cursor by `moves` characters
/// (negative: left), then delete `deletes` characters before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PromptEdit {
    pub moves: isize,
    pub deletes: usize,
}

impl Terminal {
    /// Marks where the command line starts, at the cursor, when the shell
    /// is at a fresh prompt whose start no mark tells yet: call it as the
    /// user types into the terminal.
    pub fn note_input(&mut self) {
        if self.marks.last().is_some_and(|mark| mark.kind == MarkKind::Prompt) {
            self.add_mark(MarkKind::Input);
        }
    }

    /// The keys that put the cursor at the cell at viewport `row`/`col`
    /// (`after`: past that cell, for a click on its right half), clamped to
    /// the command line. `None` unless the shell waits at a prompt.
    pub fn click_to_move(&self, row: usize, col: usize, after: bool) -> Option<PromptEdit> {
        let (start, end) = self.input_span()?;
        let target = self.boundary((self.viewport_top() + row, col + usize::from(after)));
        let target = target.clamp(start, end);
        let moves = self.moves_to(target);
        (moves != 0).then_some(PromptEdit { moves, deletes: 0 })
    }

    /// The keys that delete the selected part of the command line: to the
    /// selection's end, then back over it. `None` when nothing selected lies
    /// on the command line, or the shell does not wait at a prompt.
    pub fn selection_edit(&self) -> Option<PromptEdit> {
        let (start, end) = self.input_span()?;
        let range = self.term.selection.as_ref().filter(|s| !s.is_empty())?.to_range(&self.term)?;
        let history = self.history_size() as i32;
        let point = |line: i32, col: usize| ((history + line).max(0) as usize, col);
        let from = self.boundary(point(range.start.line.0, range.start.column.0)).clamp(start, end);
        let to = self.boundary(point(range.end.line.0, range.end.column.0 + 1)).clamp(start, end);
        if from >= to {
            return None;
        }
        Some(PromptEdit { moves: self.moves_to(to), deletes: self.chars_between(from, to) })
    }

    /// The command line as screen points, end exclusive.
    fn input_span(&self) -> Option<(At, At)> {
        if self.alt_screen() {
            return None;
        }
        let last = self.marks.last()?;
        let start = match last.kind {
            MarkKind::Input => (self.mark_row(last.line)?, last.col),
            // Nothing typed yet: the cursor stands where input starts.
            MarkKind::Prompt => self.cursor_screen_point(),
            _ => return None,
        };
        let cursor = self.cursor_screen_point();
        if start > cursor {
            return None;
        }
        // The cursor's line, and the rows it wraps onto.
        let mut row = cursor.0;
        while self.wraps(row) && row + 1 < self.screen_rows() {
            row += 1;
        }
        let end = (row, self.content_end(row));
        Some((start, end.max(cursor)))
    }

    /// Signed characters from the cursor to `target`.
    fn moves_to(&self, target: At) -> isize {
        let cursor = self.cursor_screen_point();
        if target >= cursor {
            self.chars_between(cursor, target) as isize
        } else {
            -(self.chars_between(target, cursor) as isize)
        }
    }

    /// Characters the line editor counts from `from` to `to` (`from <= to`):
    /// wide characters once, and the end of a line that does not wrap as
    /// one newline.
    fn chars_between(&self, from: At, to: At) -> usize {
        let mut count = 0;
        for row in from.0..=to.0 {
            let first = if row == from.0 { from.1 } else { 0 };
            let last = if row == to.0 {
                to.1
            } else if self.wraps(row) {
                self.term.columns()
            } else {
                self.content_end(row)
            };
            count += (first..last).filter(|&col| !self.spacer(row, col)).count();
            if row != to.0 && !self.wraps(row) {
                count += 1;
            }
        }
        count
    }

    /// `at` as a place between characters: off the end of a row that does
    /// not wrap goes back to its text's end, past the last column onto the
    /// next row, and the right half of a wide character after it.
    fn boundary(&self, (row, col): At) -> At {
        let cols = self.term.columns();
        if col >= cols {
            return if self.wraps(row) { (row + 1, 0) } else { (row, self.content_end(row)) };
        }
        if !self.wraps(row) && col > self.content_end(row) {
            return (row, self.content_end(row));
        }
        if col > 0 && self.spacer(row, col) {
            return (row, col + 1).min((row, cols));
        }
        (row, col)
    }

    /// Whether the row goes on in the next one (soft wrap).
    fn wraps(&self, row: usize) -> bool {
        let cols = self.term.columns();
        cols > 0 && self.term.grid()[self.screen_line(row)][Column(cols - 1)].flags.contains(Flags::WRAPLINE)
    }

    fn spacer(&self, row: usize, col: usize) -> bool {
        self.term.grid()[self.screen_line(row)][Column(col)]
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
    }

    /// The column after the row's last non-blank cell; on the cursor's row
    /// at least the cursor's column (typed trailing spaces).
    fn content_end(&self, row: usize) -> usize {
        let line = &self.term.grid()[self.screen_line(row)];
        let text = (0..self.term.columns())
            .rev()
            .find(|&col| !matches!(line[Column(col)].c, ' ' | '\0'))
            .map_or(0, |col| col + 1);
        let cursor = self.cursor_screen_point();
        if cursor.0 == row {
            text.max(cursor.1)
        } else {
            text
        }
    }
}
