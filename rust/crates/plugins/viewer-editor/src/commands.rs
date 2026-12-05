//! Editing commands: every one acts on all cursors at once. Pure, so the
//! tests drive them without a window.

use std::ops::Range;
use std::time::Instant;

use crate::document::{map_pos, Document, Edit, EditKind};
use crate::selection::Sel;

/// How far a bracket search goes before giving up.
const BRACKET_SCAN: usize = 100_000;

/// A cursor move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Left,
    Right,
    WordLeft,
    WordRight,
    /// Up (negative) or down by that many lines.
    Lines(isize),
    /// To the first non-blank of the line, then to its very start.
    LineStart,
    LineEnd,
    DocStart,
    DocEnd,
}

/// What one cursor replaces: `range` becomes `text`, the cursor ends up
/// `caret` chars into it.
struct Repl {
    range: Range<usize>,
    text: String,
    caret: usize,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Class {
    Word,
    Blank,
    Other,
}

fn class(c: char) -> Class {
    if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else if c == ' ' || c == '\t' || c == '\r' {
        Class::Blank
    } else {
        Class::Other
    }
}

fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

fn closer_of(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    }
}

impl Document {
    // ----- text entry -----

    /// Types `text` over every selection.
    pub fn type_text(&mut self, text: &str, now: Instant) {
        if text.is_empty() {
            return;
        }
        let closing = matches!(text, "}" | ")" | "]");
        let unit = self.indent.chars().count();
        let repls = self
            .sels()
            .iter()
            .map(|sel| {
                let mut start = sel.start();
                if closing && sel.is_empty() {
                    // A closer typed on a line of indent only steps back one level.
                    let line_start = self.line_start(self.line_of(start));
                    let prefix = self.slice(line_start..start);
                    if !prefix.is_empty() && prefix.ends_with(&self.indent) && prefix.chars().all(is_blank) {
                        start -= unit;
                    }
                }
                Repl { range: start..sel.end(), text: text.to_string(), caret: text.chars().count() }
            })
            .collect();
        self.apply_repls(repls, EditKind::Typing, now);
    }

    /// Replaces every selection with a line break that keeps the indent;
    /// between brackets it opens an indented line.
    pub fn newline(&mut self, now: Instant) {
        let python = self.path.extension().is_some_and(|e| e == "py");
        let repls = self
            .sels()
            .iter()
            .map(|sel| {
                let start = sel.start();
                let line = self.line_of(start);
                let line_start = self.line_start(line);
                let before_cursor = self.slice(line_start..start);
                let lead: String = before_cursor.chars().take_while(|c| is_blank(*c)).collect();
                let opener = before_cursor.chars().next_back().filter(|c| closer_of(*c).is_some());
                let colon = python && before_cursor.trim_end().ends_with(':');
                let between = opener.zip(self.char_at(sel.end())).is_some_and(|(o, c)| closer_of(o) == Some(c));
                let (text, caret) = if between {
                    let inner = format!("\n{lead}{}", self.indent);
                    let caret = inner.chars().count();
                    (format!("{inner}\n{lead}"), caret)
                } else if opener.is_some() || colon {
                    let text = format!("\n{lead}{}", self.indent);
                    let caret = text.chars().count();
                    (text, caret)
                } else {
                    let text = format!("\n{lead}");
                    let caret = text.chars().count();
                    (text, caret)
                };
                Repl { range: start..sel.end(), text, caret }
            })
            .collect();
        self.apply_repls(repls, EditKind::Other, now);
    }

    /// Pastes `text`; one line per cursor when the counts match.
    pub fn paste(&mut self, text: &str, now: Instant) {
        let text = text.replace("\r\n", "\n");
        let lines: Vec<&str> = text.split('\n').collect();
        let each = self.sels().len() > 1 && lines.len() == self.sels().len();
        let repls = self
            .sels()
            .iter()
            .enumerate()
            .map(|(i, sel)| {
                let text = if each { lines[i].to_string() } else { text.clone() };
                let caret = text.chars().count();
                Repl { range: sel.range(), text, caret }
            })
            .collect();
        self.apply_repls(repls, EditKind::Other, now);
    }

    fn apply_repls(&mut self, repls: Vec<Repl>, kind: EditKind, now: Instant) {
        let mut edits = Vec::with_capacity(repls.len());
        let mut after = Vec::with_capacity(repls.len());
        let mut delta: isize = 0;
        for repl in repls {
            let inserted = repl.text.chars().count() as isize;
            let caret = ((repl.range.start as isize) + delta) as usize + repl.caret;
            after.push(Sel::cursor(caret));
            delta += inserted - repl.range.len() as isize;
            edits.push(Edit::new(repl.range, repl.text));
        }
        self.edit(&edits, after, kind, now);
    }

    // ----- deleting -----

    /// Deletes every selection, or `range_of(cursor)` where it is empty.
    fn delete_with(&mut self, range_of: impl Fn(&Document, &Sel) -> Range<usize>, now: Instant) {
        let mut repls = Vec::new();
        let mut floor = 0;
        for sel in self.sels() {
            let mut range = if sel.is_empty() { range_of(self, sel) } else { sel.range() };
            range.start = range.start.max(floor);
            range.end = range.end.max(range.start);
            floor = range.end;
            repls.push(Repl { range, text: String::new(), caret: 0 });
        }
        self.apply_repls(repls, EditKind::Deleting, now);
    }

    pub fn backspace(&mut self, now: Instant) {
        self.delete_with(
            |doc, sel| {
                let pos = sel.head;
                if pos == 0 {
                    return 0..0;
                }
                let line_start = doc.line_start(doc.line_of(pos));
                let col = pos - line_start;
                let unit = doc.indent.chars().count();
                let spaces_only =
                    !doc.indent.starts_with('\t') && col > 0 && doc.slice(line_start..pos).chars().all(|c| c == ' ');
                if spaces_only {
                    // Soft tabs go back to the previous indent stop.
                    let step = if col % unit == 0 { unit } else { col % unit };
                    return pos - step..pos;
                }
                let mut start = pos - 1;
                if doc.char_at(start) == Some('\n') && start > 0 && doc.char_at(start - 1) == Some('\r') {
                    start -= 1;
                }
                start..pos
            },
            now,
        );
    }

    pub fn delete_forward(&mut self, now: Instant) {
        self.delete_with(
            |doc, sel| {
                let pos = sel.head;
                let mut end = (pos + 1).min(doc.len_chars());
                if doc.char_at(pos) == Some('\r') && doc.char_at(pos + 1) == Some('\n') {
                    end += 1;
                }
                pos..end.min(doc.len_chars())
            },
            now,
        );
    }

    pub fn delete_word(&mut self, back: bool, now: Instant) {
        self.delete_with(
            |doc, sel| if back { doc.word_left(sel.head)..sel.head } else { sel.head..doc.word_right(sel.head) },
            now,
        );
    }

    /// Deletes from the cursor back to the start of its line.
    pub fn delete_to_line_start(&mut self, now: Instant) {
        self.delete_with(
            |doc, sel| {
                let start = doc.line_start(doc.line_of(sel.head));
                if start == sel.head && start > 0 {
                    doc.line_end(doc.line_of(sel.head) - 1)..sel.head
                } else {
                    start..sel.head
                }
            },
            now,
        );
    }

    // ----- clipboard -----

    /// The text to copy: the selections, or the cursors' lines when none
    /// selects anything.
    pub fn copy_text(&self) -> String {
        if self.sels().iter().all(Sel::is_empty) {
            let mut lines: Vec<usize> = self.sels().iter().map(|s| self.line_of(s.head)).collect();
            lines.dedup();
            return lines.into_iter().map(|l| format!("{}\n", self.line_text(l))).collect();
        }
        self.sels().iter().filter(|s| !s.is_empty()).map(|s| self.slice(s.range())).collect::<Vec<_>>().join("\n")
    }

    /// Copies, then deletes what was copied.
    pub fn cut(&mut self, now: Instant) -> String {
        let text = self.copy_text();
        self.delete_with(
            |doc, sel| {
                let line = doc.line_of(sel.head);
                let start = doc.line_start(line);
                if line + 1 < doc.line_count() {
                    start..doc.line_start(line + 1)
                } else if line > 0 {
                    doc.line_end(line - 1)..doc.len_chars()
                } else {
                    start..doc.len_chars()
                }
            },
            now,
        );
        text
    }

    // ----- indentation -----

    /// Tab: indents the lines of a multi-line selection, else types a soft tab.
    pub fn indent(&mut self, now: Instant) {
        if self.sels().iter().any(|s| self.line_of(s.start()) != self.line_of(s.end())) {
            self.shift_lines(false, now);
            return;
        }
        let width = self.indent.chars().count();
        let repls = self
            .sels()
            .iter()
            .map(|sel| {
                let text = if self.indent.starts_with('\t') {
                    "\t".to_string()
                } else {
                    " ".repeat(width - self.column_of(sel.start()) % width)
                };
                let caret = text.chars().count();
                Repl { range: sel.range(), text, caret }
            })
            .collect();
        self.apply_repls(repls, EditKind::Other, now);
    }

    /// Shift+Tab: takes one indent level off the lines of every selection.
    pub fn outdent(&mut self, now: Instant) {
        self.shift_lines(true, now);
    }

    fn shift_lines(&mut self, outdent: bool, now: Instant) {
        let mut lines: Vec<usize> = Vec::new();
        for sel in self.sels() {
            let first = self.line_of(sel.start());
            let mut last = self.line_of(sel.end());
            if last > first && sel.end() == self.line_start(last) {
                last -= 1;
            }
            lines.extend(first..=last);
        }
        lines.dedup();
        let width = self.indent.chars().count();
        let mut edits = Vec::new();
        for line in lines {
            let start = self.line_start(line);
            if outdent {
                let lead: Vec<char> = self.slice(start..self.line_end(line).min(start + width)).chars().collect();
                let take = if lead.first() == Some(&'\t') { 1 } else { lead.iter().take_while(|c| **c == ' ').count() };
                if take > 0 {
                    edits.push(Edit::new(start..start + take, ""));
                }
            } else if self.line_end(line) > start {
                edits.push(Edit::new(start..start, self.indent.clone()));
            }
        }
        let after = self.sels().iter().map(|s| Sel::new(map_pos(s.anchor, &edits), map_pos(s.head, &edits))).collect();
        self.edit(&edits, after, EditKind::Other, now);
    }

    // ----- moving -----

    pub fn step_left(&self, pos: usize) -> usize {
        if pos == 0 {
            return 0;
        }
        let line = self.line_of(pos);
        if pos == self.line_start(line) {
            self.line_end(line - 1)
        } else {
            pos - 1
        }
    }

    pub fn step_right(&self, pos: usize) -> usize {
        let line = self.line_of(pos);
        if pos >= self.line_end(line) {
            if line + 1 < self.line_count() {
                self.line_start(line + 1)
            } else {
                pos
            }
        } else {
            pos + 1
        }
    }

    pub fn word_left(&self, pos: usize) -> usize {
        let mut p = pos;
        while p > 0 && self.char_at(p - 1).is_some_and(|c| class(c) == Class::Blank) {
            p -= 1;
        }
        if p == 0 {
            return 0;
        }
        if self.char_at(p - 1) == Some('\n') {
            return self.step_left(p);
        }
        let kind = class(self.char_at(p - 1).unwrap_or(' '));
        while p > 0 && self.char_at(p - 1).is_some_and(|c| class(c) == kind && c != '\n') {
            p -= 1;
        }
        p
    }

    pub fn word_right(&self, pos: usize) -> usize {
        let n = self.len_chars();
        let mut p = pos;
        while p < n && self.char_at(p).is_some_and(|c| class(c) == Class::Blank) {
            p += 1;
        }
        if p >= n {
            return n;
        }
        if self.char_at(p) == Some('\n') {
            return p + 1;
        }
        let kind = class(self.char_at(p).unwrap_or(' '));
        while p < n && self.char_at(p).is_some_and(|c| class(c) == kind && c != '\n') {
            p += 1;
        }
        p
    }

    /// Moves every cursor; with `extend` the anchors stay put.
    pub fn move_cursors(&mut self, movement: Move, extend: bool) {
        let sels = self
            .sels()
            .iter()
            .map(|s| {
                let collapse = !extend && !s.is_empty();
                let (head, goal) = match movement {
                    Move::Left if collapse => (s.start(), None),
                    Move::Right if collapse => (s.end(), None),
                    Move::Left => (self.step_left(s.head), None),
                    Move::Right => (self.step_right(s.head), None),
                    Move::WordLeft => (self.word_left(s.head), None),
                    Move::WordRight => (self.word_right(s.head), None),
                    Move::Lines(delta) => self.vertical(s, delta),
                    Move::LineStart => (self.home(s.head), None),
                    Move::LineEnd => (self.line_end(self.line_of(s.head)), None),
                    Move::DocStart => (0, None),
                    Move::DocEnd => (self.len_chars(), None),
                };
                if extend {
                    Sel { anchor: s.anchor, head, goal }
                } else {
                    Sel { anchor: head, head, goal }
                }
            })
            .collect();
        self.set_sels(sels, self.primary_index());
        self.break_group();
    }

    fn vertical(&self, sel: &Sel, delta: isize) -> (usize, Option<usize>) {
        let line = self.line_of(sel.head) as isize;
        let column = sel.goal.unwrap_or_else(|| self.column_of(sel.head));
        let target = line + delta;
        if target < 0 {
            return (0, Some(column));
        }
        if target >= self.line_count() as isize {
            return (self.len_chars(), Some(column));
        }
        let target = target as usize;
        ((self.line_start(target) + column).min(self.line_end(target)), Some(column))
    }

    fn home(&self, pos: usize) -> usize {
        let line = self.line_of(pos);
        let start = self.line_start(line);
        let blanks = self.slice(start..self.line_end(line)).chars().take_while(|c| is_blank(*c)).count();
        if pos == start + blanks {
            start
        } else {
            start + blanks
        }
    }

    pub fn select_all(&mut self) {
        let end = self.len_chars();
        self.set_sels(vec![Sel::new(0, end)], 0);
        self.break_group();
    }

    /// Escape: back to one cursor, then to no selection.
    pub fn collapse(&mut self) {
        let primary = self.primary();
        if self.sels().len() > 1 {
            self.set_sels(vec![primary], 0);
        } else {
            self.set_sels(vec![Sel::cursor(primary.head)], 0);
        }
    }

    // ----- multiple cursors -----

    /// Adds a cursor at `pos` (Cmd/Ctrl+click) and makes it the primary.
    pub fn add_cursor(&mut self, pos: usize) {
        let mut sels = self.sels().to_vec();
        sels.push(Sel::cursor(pos));
        let primary = sels.len() - 1;
        self.set_sels(sels, primary);
        self.break_group();
    }

    /// Adds a cursor on the line above or below the outermost one.
    pub fn add_cursor_vertical(&mut self, down: bool) {
        let mut sels = self.sels().to_vec();
        let edge = if down { *sels.last().unwrap() } else { sels[0] };
        let line = self.line_of(edge.head);
        if (down && line + 1 >= self.line_count()) || (!down && line == 0) {
            return;
        }
        let (head, goal) = self.vertical(&edge, if down { 1 } else { -1 });
        sels.push(Sel { anchor: head, head, goal });
        let primary = sels.len() - 1;
        self.set_sels(sels, primary);
        self.break_group();
    }

    /// The run of word chars (or of one other class) around `pos`.
    pub fn word_at(&self, pos: usize) -> Range<usize> {
        let line = self.line_of(pos);
        let (start, end) = (self.line_start(line), self.line_end(line));
        let kind = match self.char_at(pos).filter(|_| pos < end) {
            Some(c) => class(c),
            None if pos > start => class(self.char_at(pos - 1).unwrap_or(' ')),
            None => return pos..pos,
        };
        let (mut from, mut to) = (pos, pos);
        while from > start && self.char_at(from - 1).is_some_and(|c| class(c) == kind) {
            from -= 1;
        }
        while to < end && self.char_at(to).is_some_and(|c| class(c) == kind) {
            to += 1;
        }
        from..to
    }

    /// Double click: selects the word at `pos`.
    pub fn select_word_at(&mut self, pos: usize) {
        let range = self.word_at(pos);
        self.set_selection(Sel::new(range.start, range.end));
    }

    /// Triple click: selects the line at `pos`, with its line break.
    pub fn select_line_at(&mut self, pos: usize) {
        let line = self.line_of(pos);
        let end = if line + 1 < self.line_count() { self.line_start(line + 1) } else { self.len_chars() };
        self.set_selection(Sel::new(self.line_start(line), end));
    }

    /// Cmd+D: selects the word under an empty cursor, else adds the next
    /// occurrence of the selected text as another selection.
    pub fn select_next_occurrence(&mut self) {
        let primary = self.primary();
        if primary.is_empty() {
            let word = self.word_at(primary.head);
            if word.is_empty() {
                return;
            }
            let mut sels = self.sels().to_vec();
            let index = self.primary_index();
            sels[index] = Sel::new(word.start, word.end);
            self.set_sels(sels, index);
            self.break_group();
            return;
        }
        let needle = self.slice(primary.range());
        let hay = self.text();
        let Some(found) = occurrences(&hay, &needle)
            .into_iter()
            .map(|r| self.to_chars(r))
            .find(|r| r.start >= primary.end() && !self.sels().iter().any(|s| s.range() == *r))
            .or_else(|| {
                occurrences(&hay, &needle)
                    .into_iter()
                    .map(|r| self.to_chars(r))
                    .find(|r| !self.sels().iter().any(|s| s.range() == *r))
            })
        else {
            return;
        };
        let mut sels = self.sels().to_vec();
        sels.push(Sel::new(found.start, found.end));
        let index = sels.len() - 1;
        self.set_sels(sels, index);
        self.break_group();
    }

    /// Cmd+Shift+L: selects every occurrence of the selected text or word.
    pub fn select_all_occurrences(&mut self) {
        let primary = self.primary();
        let range = if primary.is_empty() { self.word_at(primary.head) } else { primary.range() };
        if range.is_empty() {
            return;
        }
        let needle = self.slice(range);
        let sels: Vec<Sel> = occurrences(&self.text(), &needle)
            .into_iter()
            .map(|r| self.to_chars(r))
            .map(|r| Sel::new(r.start, r.end))
            .collect();
        self.set_sels(sels, 0);
        self.break_group();
    }

    fn to_chars(&self, bytes: Range<usize>) -> Range<usize> {
        self.rope().byte_to_char(bytes.start)..self.rope().byte_to_char(bytes.end)
    }

    // ----- brackets -----

    /// The bracket next to the primary cursor and the one it pairs with.
    pub fn matching_bracket(&self) -> Option<(usize, usize)> {
        let head = self.primary().head;
        let candidates = [Some(head), head.checked_sub(1)];
        for pos in candidates.into_iter().flatten() {
            let Some(c) = self.char_at(pos) else { continue };
            if let Some(close) = closer_of(c) {
                let mut depth = 0usize;
                for (i, ch) in self.rope().chars_at(pos + 1).enumerate().take(BRACKET_SCAN) {
                    if ch == c {
                        depth += 1;
                    } else if ch == close {
                        if depth == 0 {
                            return Some((pos, pos + 1 + i));
                        }
                        depth -= 1;
                    }
                }
            } else if let Some(open) = [('(', ')'), ('[', ']'), ('{', '}')].iter().find(|(_, c2)| *c2 == c).map(|p| p.0)
            {
                let mut depth = 0usize;
                let mut chars = self.rope().chars_at(pos);
                let mut i = 0;
                while let Some(ch) = chars.prev() {
                    i += 1;
                    if i > BRACKET_SCAN {
                        break;
                    }
                    if ch == c {
                        depth += 1;
                    } else if ch == open {
                        if depth == 0 {
                            return Some((pos, pos - i));
                        }
                        depth -= 1;
                    }
                }
            }
        }
        None
    }
}

/// Byte ranges of `needle` in `hay`, case-sensitive.
fn occurrences(hay: &str, needle: &str) -> Vec<Range<usize>> {
    crate::document::find_matches(hay, needle, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Document, Loaded};
    use std::path::PathBuf;
    use std::time::Duration;

    fn doc(text: &str) -> Document {
        Document::new(PathBuf::from("/nonexistent/t.txt"), Loaded { text: text.into(), blocked: None, modified: None })
    }

    fn at(doc: &mut Document, positions: &[usize]) {
        doc.set_sels(positions.iter().map(|p| Sel::cursor(*p)).collect(), 0);
    }

    fn now() -> Instant {
        Instant::now()
    }

    #[test]
    fn typing_and_deleting_at_one_cursor() {
        let mut d = doc("ac");
        at(&mut d, &[1]);
        d.type_text("b", now());
        assert_eq!(d.text(), "abc");
        assert_eq!(d.primary(), Sel::cursor(2));
        d.backspace(now());
        d.delete_forward(now());
        assert_eq!(d.text(), "a");
        d.backspace(now());
        d.backspace(now());
        assert_eq!(d.text(), "");
    }

    #[test]
    fn multi_cursor_typing_inserts_at_every_cursor() {
        let mut d = doc("a\nb\nc");
        at(&mut d, &[1, 3, 5]);
        d.type_text("!", now());
        assert_eq!(d.text(), "a!\nb!\nc!");
        assert_eq!(d.sels().iter().map(|s| s.head).collect::<Vec<_>>(), vec![2, 5, 8]);
        d.backspace(now());
        assert_eq!(d.text(), "a\nb\nc");
        assert_eq!(d.sels().iter().map(|s| s.head).collect::<Vec<_>>(), vec![1, 3, 5]);
    }

    #[test]
    fn multi_cursor_typing_replaces_every_selection() {
        let mut d = doc("foo bar foo");
        d.set_sels(vec![Sel::new(0, 3), Sel::new(8, 11)], 0);
        d.type_text("x", now());
        assert_eq!(d.text(), "x bar x");
        assert_eq!(d.sels().len(), 2);
        d.undo();
        assert_eq!(d.text(), "foo bar foo");
        assert_eq!(d.sels()[1], Sel::new(8, 11));
    }

    #[test]
    fn backspacing_cursors_into_each_other_merges_them() {
        let mut d = doc("ab");
        at(&mut d, &[1, 2]);
        d.backspace(now());
        assert_eq!(d.text(), "");
        assert_eq!(d.sels().len(), 1);
    }

    #[test]
    fn cmd_d_selects_the_word_then_each_next_occurrence_with_wrap() {
        let mut d = doc("foo bar foo baz foo");
        at(&mut d, &[1]);
        d.select_next_occurrence();
        assert_eq!(d.sels(), &[Sel::new(0, 3)]);
        d.select_next_occurrence();
        assert_eq!(d.sels().iter().map(Sel::range).collect::<Vec<_>>(), vec![0..3, 8..11]);
        d.select_next_occurrence();
        assert_eq!(d.sels().len(), 3);
        // Nothing new left.
        d.select_next_occurrence();
        assert_eq!(d.sels().len(), 3);
        d.type_text("x", now());
        assert_eq!(d.text(), "x bar x baz x");
    }

    #[test]
    fn cmd_click_adds_a_cursor_and_escape_drops_it() {
        let mut d = doc("abc\ndef");
        at(&mut d, &[0]);
        d.add_cursor(5);
        assert_eq!(d.sels().len(), 2);
        assert_eq!(d.primary(), Sel::cursor(5));
        d.collapse();
        assert_eq!(d.sels(), &[Sel::cursor(5)]);
        d.add_cursor(0);
        d.add_cursor(0);
        assert_eq!(d.sels().len(), 2);
        d.add_cursor_vertical(true);
        assert_eq!(d.sels().len(), 2, "no line below the last cursor");
    }

    #[test]
    fn select_all_occurrences() {
        let mut d = doc("ab ab\nab");
        at(&mut d, &[0]);
        d.select_all_occurrences();
        assert_eq!(d.sels().len(), 3);
    }

    #[test]
    fn enter_keeps_the_indent_and_opens_blocks() {
        let mut d = doc("    foo");
        at(&mut d, &[7]);
        d.newline(now());
        assert_eq!(d.text(), "    foo\n    ");
        assert_eq!(d.primary(), Sel::cursor(12));

        let mut d = doc("fn x() {");
        at(&mut d, &[8]);
        d.newline(now());
        assert_eq!(d.text(), "fn x() {\n    ");

        let mut d = doc("  {}");
        at(&mut d, &[3]);
        d.newline(now());
        assert_eq!(d.text(), "  {\n    \n  }");
        assert_eq!(d.primary(), Sel::cursor(8));
        d.undo();
        assert_eq!(d.text(), "  {}");
    }

    #[test]
    fn a_closer_on_an_indent_only_line_steps_back() {
        let mut d = doc("{\n    ");
        at(&mut d, &[6]);
        d.type_text("}", now());
        assert_eq!(d.text(), "{\n}");
    }

    #[test]
    fn tab_indents_selected_lines_and_shift_tab_outdents() {
        let mut d = doc("a\nb\n\nc");
        d.set_sels(vec![Sel::new(0, 6)], 0);
        d.indent(now());
        assert_eq!(d.text(), "    a\n    b\n\n    c");
        assert_eq!(d.primary(), Sel::new(4, 18));
        d.outdent(now());
        assert_eq!(d.text(), "a\nb\n\nc");
        d.outdent(now());
        assert_eq!(d.text(), "a\nb\n\nc");
        d.undo();
        d.undo();
        assert_eq!(d.text(), "a\nb\n\nc");
    }

    #[test]
    fn selection_ending_at_a_line_start_leaves_that_line_alone() {
        let mut d = doc("a\nb\nc");
        d.set_sels(vec![Sel::new(0, 4)], 0);
        d.indent(now());
        assert_eq!(d.text(), "    a\n    b\nc");
    }

    #[test]
    fn tab_without_a_selection_types_a_soft_tab_to_the_next_stop() {
        let mut d = doc("ab");
        at(&mut d, &[2]);
        d.indent(now());
        assert_eq!(d.text(), "ab  ");
        d.backspace(now());
        assert_eq!(d.text(), "ab ");
        let mut d = doc("\tx");
        at(&mut d, &[0]);
        assert_eq!(d.indent, "\t");
        d.indent(now());
        assert_eq!(d.text(), "\t\tx");
    }

    #[test]
    fn backspace_in_indent_goes_back_one_stop() {
        let mut d = doc("        x");
        at(&mut d, &[8]);
        d.backspace(now());
        assert_eq!(d.text(), "    x");
    }

    #[test]
    fn moves_by_word_line_and_document() {
        let mut d = doc("foo.bar  baz\n  qux");
        at(&mut d, &[0]);
        d.move_cursors(Move::WordRight, false);
        assert_eq!(d.primary().head, 3);
        d.move_cursors(Move::WordRight, false);
        assert_eq!(d.primary().head, 4);
        d.move_cursors(Move::WordRight, false);
        d.move_cursors(Move::WordRight, false);
        assert_eq!(d.primary().head, 12);
        d.move_cursors(Move::WordRight, false);
        assert_eq!(d.primary().head, 13);
        d.move_cursors(Move::WordLeft, false);
        assert_eq!(d.primary().head, 12);
        d.move_cursors(Move::LineStart, false);
        assert_eq!(d.primary().head, 0);
        d.move_cursors(Move::LineEnd, true);
        assert_eq!(d.primary(), Sel::new(0, 12));
        d.move_cursors(Move::DocEnd, false);
        assert_eq!(d.primary().head, 18);
        d.move_cursors(Move::LineStart, false);
        assert_eq!(d.primary().head, 15, "first non-blank");
        d.move_cursors(Move::LineStart, false);
        assert_eq!(d.primary().head, 13);
        d.move_cursors(Move::DocStart, false);
        assert_eq!(d.primary().head, 0);
    }

    #[test]
    fn vertical_moves_keep_the_goal_column() {
        let mut d = doc("abcdef\nab\nabcdef");
        at(&mut d, &[5]);
        d.move_cursors(Move::Lines(1), false);
        assert_eq!(d.primary().head, 9);
        d.move_cursors(Move::Lines(1), false);
        assert_eq!(d.primary().head, 15);
        d.move_cursors(Move::Lines(1), false);
        assert_eq!(d.primary().head, 16);
        d.move_cursors(Move::Lines(-9), false);
        assert_eq!(d.primary().head, 0);
    }

    #[test]
    fn left_and_right_cross_lines_and_collapse_selections() {
        let mut d = doc("ab\r\ncd");
        at(&mut d, &[2]);
        d.move_cursors(Move::Right, false);
        assert_eq!(d.primary().head, 4);
        d.move_cursors(Move::Left, false);
        assert_eq!(d.primary().head, 2);
        d.set_sels(vec![Sel::new(0, 2)], 0);
        d.move_cursors(Move::Right, false);
        assert_eq!(d.primary(), Sel::cursor(2));
    }

    #[test]
    fn copy_cut_and_paste_across_cursors() {
        let mut d = doc("one two");
        d.set_sels(vec![Sel::new(0, 3), Sel::new(4, 7)], 0);
        assert_eq!(d.copy_text(), "one\ntwo");
        d.paste("a\nb", now());
        assert_eq!(d.text(), "a b");
        d.paste("z", now());
        assert_eq!(d.text(), "az bz");

        let mut d = doc("l1\nl2\nl3");
        at(&mut d, &[4]);
        assert_eq!(d.copy_text(), "l2\n");
        assert_eq!(d.cut(now()), "l2\n");
        assert_eq!(d.text(), "l1\nl3");
        at(&mut d, &[4]);
        d.cut(now());
        assert_eq!(d.text(), "l1");
    }

    #[test]
    fn word_deletion() {
        let mut d = doc("foo bar");
        at(&mut d, &[7]);
        d.delete_word(true, now());
        assert_eq!(d.text(), "foo ");
        at(&mut d, &[0]);
        d.delete_word(false, now());
        assert_eq!(d.text(), " ");
    }

    #[test]
    fn double_and_triple_click_selection() {
        let mut d = doc("foo bar\nbaz");
        d.select_word_at(5);
        assert_eq!(d.primary().range(), 4..7);
        d.select_line_at(2);
        assert_eq!(d.primary().range(), 0..8);
    }

    #[test]
    fn bracket_matching_both_ways_and_nested() {
        let mut d = doc("f(a, [b], (c))");
        at(&mut d, &[1]);
        assert_eq!(d.matching_bracket(), Some((1, 13)));
        at(&mut d, &[14]);
        assert_eq!(d.matching_bracket(), Some((13, 1)));
        at(&mut d, &[5]);
        assert_eq!(d.matching_bracket(), Some((5, 7)));
        at(&mut d, &[0]);
        assert_eq!(d.matching_bracket(), None);
        let mut d = doc("(((");
        at(&mut d, &[0]);
        assert_eq!(d.matching_bracket(), None);
    }

    #[test]
    fn undo_restores_the_cursors_of_a_multi_cursor_burst() {
        let mut d = doc("a\nb");
        at(&mut d, &[1, 3]);
        let t0 = now();
        d.type_text("x", t0);
        d.type_text("y", t0 + Duration::from_millis(100));
        assert_eq!(d.text(), "axy\nbxy");
        d.undo();
        assert_eq!(d.text(), "a\nb");
        assert_eq!(d.sels().iter().map(|s| s.head).collect::<Vec<_>>(), vec![1, 3]);
    }
}
