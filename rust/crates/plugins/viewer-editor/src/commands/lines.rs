//! Commands on whole lines: comment, move, duplicate and delete. Each acts on
//! the lines every selection touches.

use std::time::Instant;

use super::is_blank;
use crate::document::{map_pos, Document, Edit, EditKind};
use crate::selection::Sel;

impl Document {
    /// The lines the selections touch, each once, in order. A selection that
    /// ends at the very start of a line leaves that line out.
    pub(super) fn selected_lines(&self) -> Vec<usize> {
        let mut lines: Vec<usize> = Vec::new();
        for sel in self.sels() {
            let first = self.line_of(sel.start());
            let mut last = self.line_of(sel.end());
            if last > first && sel.end() == self.line_start(last) {
                last -= 1;
            }
            for line in first..=last {
                if lines.last().is_none_or(|prev| line > *prev) {
                    lines.push(line);
                }
            }
        }
        lines
    }

    /// The first and the last line the selections touch.
    fn line_block(&self) -> (usize, usize) {
        let lines = self.selected_lines();
        (lines.first().copied().unwrap_or(0), lines.last().copied().unwrap_or(0))
    }

    /// The line break after `line` ("\n" or "\r\n"); "\n" after the last line.
    fn break_after(&self, line: usize) -> String {
        if line + 1 >= self.line_count() {
            return "\n".into();
        }
        self.slice(self.line_end(line)..self.line_start(line + 1))
    }

    /// Comments the selected lines out with `token` ("//", "#"), or back in
    /// when every one of them already is. Blank lines stay as they are.
    pub fn toggle_comment(&mut self, token: &str, now: Instant) {
        if token.is_empty() {
            return;
        }
        let lines: Vec<(usize, String)> = self
            .selected_lines()
            .into_iter()
            .map(|l| (l, self.line_text(l)))
            .filter(|(_, text)| !text.trim().is_empty())
            .collect();
        if lines.is_empty() {
            return;
        }
        let lead = |text: &str| text.chars().take_while(|c| is_blank(*c)).count();
        let commented = lines.iter().all(|(_, text)| text.trim_start().starts_with(token));
        let width = token.chars().count();
        let edits: Vec<Edit> = if commented {
            lines
                .iter()
                .map(|(line, text)| {
                    let indent = lead(text);
                    let space = text.chars().nth(indent + width) == Some(' ');
                    let at = self.line_start(*line) + indent;
                    Edit::new(at..at + width + usize::from(space), "")
                })
                .collect()
        } else {
            // One column for the whole block, so the markers line up.
            let column = lines.iter().map(|(_, text)| lead(text)).min().unwrap_or(0);
            lines
                .iter()
                .map(|(line, _)| {
                    let at = self.line_start(*line) + column;
                    Edit::new(at..at, format!("{token} "))
                })
                .collect()
        };
        let after = self.sels().iter().map(|s| Sel::new(map_pos(s.anchor, &edits), map_pos(s.head, &edits))).collect();
        self.edit(&edits, after, EditKind::Other, now);
    }

    /// Moves the selected lines one line up or down, selections with them.
    pub fn move_lines(&mut self, down: bool, now: Instant) {
        let (first, last) = self.line_block();
        if (down && last + 1 >= self.line_count()) || (!down && first == 0) {
            return;
        }
        let (lo, hi) = if down { (first, last + 1) } else { (first - 1, last) };
        let mut lines: Vec<String> = (lo..=hi).map(|l| self.line_text(l)).collect();
        let newline = self.break_after(lo);
        let step = |line: &str| (line.chars().count() + newline.chars().count()) as isize;
        let shift = if down {
            let next = lines.pop().unwrap_or_default();
            let shift = step(&next);
            lines.insert(0, next);
            shift
        } else {
            let prev = lines.remove(0);
            let shift = -step(&prev);
            lines.push(prev);
            shift
        };
        let edits = [Edit::new(self.line_start(lo)..self.line_end(hi), lines.join(&newline))];
        let moved = |pos: usize| (pos as isize + shift) as usize;
        let after = self.sels().iter().map(|s| Sel::new(moved(s.anchor), moved(s.head))).collect();
        self.edit(&edits, after, EditKind::Other, now);
    }

    /// Copies the selected lines above (`down`: below) themselves; the
    /// selections end up on the lower copy when going down.
    pub fn duplicate_lines(&mut self, down: bool, now: Instant) {
        let (first, last) = self.line_block();
        let start = self.line_start(first);
        let block = self.slice(start..self.line_end(last));
        let text = format!("{block}{}", self.break_after(last));
        let shift = if down { text.chars().count() } else { 0 };
        let after = self.sels().iter().map(|s| Sel::new(s.anchor + shift, s.head + shift)).collect();
        self.edit(&[Edit::new(start..start, text)], after, EditKind::Other, now);
    }

    /// Deletes the selected lines, their line breaks included.
    pub fn delete_lines(&mut self, now: Instant) {
        let (first, last) = self.line_block();
        // The cursor lands at the start of the line that takes their place.
        let (range, cursor) = if last + 1 < self.line_count() {
            let start = self.line_start(first);
            (start..self.line_start(last + 1), start)
        } else if first > 0 {
            (self.line_end(first - 1)..self.len_chars(), self.line_start(first - 1))
        } else {
            (0..self.len_chars(), 0)
        };
        self.edit(&[Edit::new(range, "")], vec![Sel::cursor(cursor)], EditKind::Other, now);
    }
}
