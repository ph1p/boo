//! Editing the shell's command line with the mouse: a click moves the cursor
//! there and a selection in it can be deleted, as in a text editor. The
//! terminal only sees screen cells, so both come out as keys for the shell's
//! line editor: arrows to move, backspaces to delete.
//!
//! The command line is known from shell-integration marks: it starts at the
//! `Input` mark after the last `Prompt` (OSC 133 `B`, or where the cursor
//! stood at the first key typed, see [`Terminal::note_input`]) and runs to the
//! end of the cursor's (soft-wrapped) line.

use super::{MarkKind, RowText, Terminal, WIDE_SPACER};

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
    /// Whether the shell waits at a prompt with shell integration: a
    /// `Prompt` or `Input` mark is the newest, off the alternate screen.
    /// A program that runs (vim, ssh, an agent) leaves it false.
    pub fn at_prompt(&self) -> bool {
        self.input_span().is_some()
    }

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
        let (first, last) = self.selection_range()?;
        let from = self.boundary(first).clamp(start, end);
        let to = self.boundary((last.0, last.1 + 1)).clamp(start, end);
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
        let end = (row, self.content_end(row, &self.row_text(row)));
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
        let mut line = RowText::default();
        for row in from.0..=to.0 {
            self.read_row(row, &mut line);
            let first = if row == from.0 { from.1 } else { 0 };
            let last = if row == to.0 {
                to.1
            } else if line.wraps {
                line.chars.len()
            } else {
                self.content_end(row, &line)
            };
            count += (first..last).filter(|&col| line.chars.get(col) != Some(&WIDE_SPACER)).count();
            if row != to.0 && !line.wraps {
                count += 1;
            }
        }
        count
    }

    /// `at` as a place between characters: off the end of a row that does
    /// not wrap goes back to its text's end, past the last column onto the
    /// next row, and the right half of a wide character after it.
    fn boundary(&self, (row, col): At) -> At {
        let line = self.row_text(row);
        let cols = self.grid.cols();
        let end = self.content_end(row, &line);
        if col >= cols {
            return if line.wraps { (row + 1, 0) } else { (row, end) };
        }
        if !line.wraps && col > end {
            return (row, end);
        }
        if col > 0 && line.chars.get(col) == Some(&WIDE_SPACER) {
            return (row, col + 1).min((row, cols));
        }
        (row, col)
    }

    /// The column after the row's last non-blank cell; on the cursor's row
    /// at least the cursor's column (typed trailing spaces). `line` is the
    /// row's text.
    fn content_end(&self, row: usize, line: &RowText) -> usize {
        let text = line.chars.iter().rposition(|&c| !matches!(c, ' ' | WIDE_SPACER)).map_or(0, |col| col + 1);
        let cursor = self.cursor_screen_point();
        if cursor.0 == row {
            text.max(cursor.1)
        } else {
            text
        }
    }
}
