//! Copy mode: a vi-style keyboard cursor over the whole scrollback that
//! selects and copies text without the mouse (Swift: `CopyMode.swift`).
//!
//! Positions are screen rows (0 = the oldest history line, see
//! `boo_term::Terminal::screen_rows`), so the cursor stays on its text while
//! the view scrolls or new output arrives. This file is the pure logic: keys
//! in, cursor, selection and what to copy out. Rows are read through a
//! callback, so tests run on plain strings. [`view`] ties it to a tab and
//! draws it with egui.

pub mod view;

use std::collections::HashMap;

use boo_term::WIDE_SPACER;

/// A screen row and column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Point {
    pub row: usize,
    pub column: usize,
}

impl Point {
    pub fn new(row: usize, column: usize) -> Self {
        Point { row, column }
    }
}

/// What `v` / `V` started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    None,
    Character,
    Line,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordForward,
    WordBackward,
    WordEnd,
    LineStart,
    FirstNonBlank,
    LineEnd,
    Top,
    Bottom,
    HalfPageUp,
    HalfPageDown,
    PageUp,
    PageDown,
}

/// A key as copy mode sees it: a typed character, Ctrl+letter, or a named key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Char(char),
    Ctrl(char),
    Escape,
    Enter,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
}

/// What a key asks of the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Still in copy mode (redraw).
    Stay,
    /// Copy the text from `.0` to `.1` (inclusive) and leave.
    Copy(Point, Point),
    /// Leave without copying.
    Exit,
}

/// A screen row's cells, one char each; [`WIDE_SPACER`] follows a wide char.
pub type Rows<'a> = &'a dyn Fn(usize) -> Vec<char>;

#[derive(Clone, Debug)]
pub struct CopyMode {
    pub cursor: Point,
    anchor: Option<Point>,
    pub selection: Selection,
    /// Rows in history plus screen, and columns per row.
    pub rows: usize,
    pub columns: usize,
    /// Rows in the view, for page motions.
    pub page_rows: usize,
    /// Digits typed before a motion (`3j`).
    count: String,
}

impl CopyMode {
    pub fn new(cursor: Point, rows: usize, columns: usize, page_rows: usize) -> Self {
        let mut mode = CopyMode {
            cursor,
            anchor: None,
            selection: Selection::None,
            rows: 1,
            columns: 1,
            page_rows: 1,
            count: String::new(),
        };
        mode.resize(rows, columns, page_rows);
        mode
    }

    /// The screen grew, history was trimmed or the view resized.
    pub fn resize(&mut self, rows: usize, columns: usize, page_rows: usize) {
        self.rows = rows.max(1);
        self.columns = columns.max(1);
        self.page_rows = page_rows.max(1);
        self.cursor = self.clamp(self.cursor);
        self.anchor = self.anchor.map(|anchor| self.clamp(anchor));
    }

    fn clamp(&self, point: Point) -> Point {
        Point::new(point.row.min(self.rows - 1), point.column.min(self.columns - 1))
    }

    /// Runs one key. Unknown keys are swallowed.
    pub fn handle(&mut self, input: Input, rows: Rows) -> Outcome {
        let n = self.count.parse::<usize>().unwrap_or(1);
        let motion = match input {
            // Escape drops the selection first, then leaves.
            Input::Escape => {
                self.count.clear();
                if self.selection == Selection::None {
                    return Outcome::Exit;
                }
                self.toggle_selection(self.selection);
                return Outcome::Stay;
            }
            Input::Enter => return self.copy(),
            Input::Left => Some(Motion::Left),
            Input::Right => Some(Motion::Right),
            Input::Down => Some(Motion::Down),
            Input::Up => Some(Motion::Up),
            Input::Home => Some(Motion::LineStart),
            Input::End => Some(Motion::LineEnd),
            Input::PageUp => Some(Motion::PageUp),
            Input::PageDown => Some(Motion::PageDown),
            Input::Ctrl(c) => match c.to_ascii_lowercase() {
                'u' => Some(Motion::HalfPageUp),
                'd' => Some(Motion::HalfPageDown),
                'b' => Some(Motion::PageUp),
                'f' => Some(Motion::PageDown),
                _ => None,
            },
            Input::Char(c) => {
                if c.is_ascii_digit() && (c != '0' || !self.count.is_empty()) {
                    self.count.push(c);
                    return Outcome::Stay;
                }
                match c {
                    'h' => Some(Motion::Left),
                    'l' => Some(Motion::Right),
                    'j' => Some(Motion::Down),
                    'k' => Some(Motion::Up),
                    'w' | 'W' => Some(Motion::WordForward),
                    'b' | 'B' => Some(Motion::WordBackward),
                    'e' | 'E' => Some(Motion::WordEnd),
                    '0' => Some(Motion::LineStart),
                    '^' => Some(Motion::FirstNonBlank),
                    '$' => Some(Motion::LineEnd),
                    'g' => Some(Motion::Top),
                    'G' => Some(Motion::Bottom),
                    'v' => {
                        self.toggle_selection(Selection::Character);
                        None
                    }
                    'V' => {
                        self.toggle_selection(Selection::Line);
                        None
                    }
                    'y' => return self.copy(),
                    'q' => return Outcome::Exit,
                    _ => None,
                }
            }
        };
        self.count.clear();
        if let Some(motion) = motion {
            self.move_by(motion, n, rows);
        }
        Outcome::Stay
    }

    /// The selection, or the cursor's whole line when nothing is selected.
    fn copy(&mut self) -> Outcome {
        self.count.clear();
        match self.range() {
            Some((start, end)) => Outcome::Copy(start, end),
            None => {
                let row = self.cursor.row;
                Outcome::Copy(Point::new(row, 0), Point::new(row, self.columns - 1))
            }
        }
    }

    pub fn move_by(&mut self, motion: Motion, count: usize, rows: Rows) {
        let n = count.max(1);
        let last_row = self.rows - 1;
        let half = (self.page_rows / 2).max(1);
        let cursor = &mut self.cursor;
        match motion {
            Motion::Left => cursor.column = cursor.column.saturating_sub(n),
            Motion::Right => cursor.column = (cursor.column + n).min(self.columns - 1),
            Motion::Up => cursor.row = cursor.row.saturating_sub(n),
            Motion::Down => cursor.row = (cursor.row + n).min(last_row),
            Motion::HalfPageUp => cursor.row = cursor.row.saturating_sub(n * half),
            Motion::HalfPageDown => cursor.row = (cursor.row + n * half).min(last_row),
            Motion::PageUp => cursor.row = cursor.row.saturating_sub(n * self.page_rows),
            Motion::PageDown => cursor.row = (cursor.row + n * self.page_rows).min(last_row),
            Motion::LineStart => cursor.column = 0,
            Motion::FirstNonBlank => {
                cursor.column = rows(cursor.row).iter().position(|&c| char_class(c) != 0).unwrap_or(0);
            }
            Motion::LineEnd => {
                let end = rows(cursor.row).iter().rposition(|&c| char_class(c) != 0).unwrap_or(0);
                cursor.column = end.min(self.columns - 1);
            }
            Motion::Top => *cursor = Point::new(0, 0),
            Motion::Bottom => *cursor = Point::new(last_row, 0),
            Motion::WordForward | Motion::WordBackward | Motion::WordEnd => {
                let mut walk = Walk { rows, total: self.rows, cache: HashMap::new() };
                for _ in 0..n {
                    let next = match motion {
                        Motion::WordForward => walk.word_forward(*cursor),
                        Motion::WordBackward => walk.word_backward(*cursor),
                        _ => walk.word_end(*cursor),
                    };
                    *cursor = next;
                }
            }
        }
        if self.selection == Selection::None {
            self.anchor = None;
        }
    }

    /// Starts, switches or (when already in that kind) ends a selection.
    pub fn toggle_selection(&mut self, kind: Selection) {
        if self.selection == kind {
            self.selection = Selection::None;
            self.anchor = None;
        } else {
            if self.selection == Selection::None {
                self.anchor = Some(self.cursor);
            }
            self.selection = kind;
        }
    }

    /// The selected span, inclusive and ordered; `None` without a selection.
    pub fn range(&self) -> Option<(Point, Point)> {
        if self.selection == Selection::None {
            return None;
        }
        let anchor = self.anchor?;
        let mut start = anchor.min(self.cursor);
        let mut end = anchor.max(self.cursor);
        if self.selection == Selection::Line {
            start.column = 0;
            end.column = self.columns - 1;
        }
        Some((start, end))
    }

    /// The first row to show so the cursor is in a view of `view_rows` rows
    /// starting at `top`; `None` when it already is.
    pub fn scroll_target(&self, top: usize, view_rows: usize) -> Option<usize> {
        let row = self.cursor.row;
        if row < top {
            Some(row)
        } else if row >= top + view_rows.max(1) {
            Some(row + 1 - view_rows.max(1))
        } else {
            None
        }
    }

    /// The badge text: `COPY  12/340`.
    pub fn status(&self) -> String {
        let mode = match self.selection {
            Selection::None => "COPY",
            Selection::Character => "VISUAL",
            Selection::Line => "VISUAL LINE",
        };
        format!("{mode}  {}/{}", self.cursor.row + 1, self.rows)
    }
}

/// 0 blank, 1 word, 2 punctuation. The spacer after a wide character counts
/// as a word so it does not split one.
pub fn char_class(c: char) -> u8 {
    if c == WIDE_SPACER {
        1
    } else if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

/// Walks cells across rows for the word motions, reading each row once.
struct Walk<'a> {
    rows: Rows<'a>,
    total: usize,
    cache: HashMap<usize, Vec<char>>,
}

impl Walk<'_> {
    fn len(&mut self, row: usize) -> usize {
        self.line(row).len()
    }

    fn line(&mut self, row: usize) -> &Vec<char> {
        let rows = self.rows;
        self.cache.entry(row).or_insert_with(|| rows(row))
    }

    fn class(&mut self, point: Point) -> u8 {
        self.line(point.row).get(point.column).map_or(0, |&c| char_class(c))
    }

    fn next(&mut self, point: Point) -> Option<Point> {
        if point.column + 1 < self.len(point.row).max(1) {
            return Some(Point::new(point.row, point.column + 1));
        }
        (point.row + 1 < self.total).then(|| Point::new(point.row + 1, 0))
    }

    fn previous(&mut self, point: Point) -> Option<Point> {
        if point.column > 0 {
            let last = self.len(point.row).saturating_sub(1);
            return Some(Point::new(point.row, (point.column - 1).min(last)));
        }
        if point.row == 0 {
            return None;
        }
        Some(Point::new(point.row - 1, self.len(point.row - 1).saturating_sub(1)))
    }

    /// `w`: the start of the next word or punctuation run, across rows.
    fn word_forward(&mut self, cursor: Point) -> Point {
        let mut point = cursor;
        let start = self.class(point);
        if start != 0 {
            while let Some(n) = self.next(point).filter(|n| n.row == point.row) {
                if self.class(n) != start {
                    break;
                }
                point = n;
            }
        }
        let Some(mut p) = self.next(point) else { return cursor };
        while self.class(p) == 0 {
            match self.next(p) {
                Some(n) => p = n,
                None => break,
            }
        }
        if self.class(p) != 0 {
            p
        } else {
            cursor
        }
    }

    /// `b`: the start of this or the previous word.
    fn word_backward(&mut self, cursor: Point) -> Point {
        let Some(mut point) = self.previous(cursor) else { return cursor };
        while self.class(point) == 0 {
            match self.previous(point) {
                Some(p) => point = p,
                None => break,
            }
        }
        let kind = self.class(point);
        while let Some(p) = self.previous(point).filter(|p| p.row == point.row) {
            if self.class(p) != kind {
                break;
            }
            point = p;
        }
        point
    }

    /// `e`: the end of this or the next word.
    fn word_end(&mut self, cursor: Point) -> Point {
        let Some(mut point) = self.next(cursor) else { return cursor };
        while self.class(point) == 0 {
            match self.next(point) {
                Some(n) => point = n,
                None => break,
            }
        }
        let kind = self.class(point);
        while let Some(n) = self.next(point).filter(|n| n.row == point.row) {
            if self.class(n) != kind {
                break;
            }
            point = n;
        }
        if kind != 0 {
            point
        } else {
            cursor
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &[&str]) -> Vec<Vec<char>> {
        text.iter().map(|line| line.chars().collect()).collect()
    }

    fn mode(text: &[Vec<char>], cursor: Point) -> CopyMode {
        let columns = text.iter().map(Vec::len).max().unwrap_or(1);
        CopyMode::new(cursor, text.len(), columns, 4)
    }

    fn press(mode: &mut CopyMode, text: &[Vec<char>], keys: &str) -> Outcome {
        let rows = |row: usize| text.get(row).cloned().unwrap_or_default();
        let mut outcome = Outcome::Stay;
        for c in keys.chars() {
            outcome = mode.handle(Input::Char(c), &rows);
        }
        outcome
    }

    #[test]
    fn hjkl_and_counts_clamp_to_the_grid() {
        let text = lines(&["abcdef", "ghijkl", "mnopqr"]);
        let mut m = mode(&text, Point::new(0, 0));
        press(&mut m, &text, "lll");
        assert_eq!(m.cursor, Point::new(0, 3));
        press(&mut m, &text, "j");
        assert_eq!(m.cursor, Point::new(1, 3));
        press(&mut m, &text, "9l");
        assert_eq!(m.cursor, Point::new(1, 5));
        press(&mut m, &text, "12j");
        assert_eq!(m.cursor, Point::new(2, 5));
        press(&mut m, &text, "h0");
        assert_eq!(m.cursor, Point::new(2, 0), "0 without a count is line start");
        press(&mut m, &text, "gk");
        assert_eq!(m.cursor, Point::new(0, 0));
        press(&mut m, &text, "G");
        assert_eq!(m.cursor, Point::new(2, 0));
    }

    #[test]
    fn line_motions_skip_blanks() {
        let text = lines(&["   foo bar   "]);
        let mut m = mode(&text, Point::new(0, 6));
        press(&mut m, &text, "^");
        assert_eq!(m.cursor.column, 3);
        press(&mut m, &text, "$");
        assert_eq!(m.cursor.column, 9);
        press(&mut m, &text, "0");
        assert_eq!(m.cursor.column, 0);
    }

    #[test]
    fn word_motions_cross_rows_and_punctuation() {
        let text = lines(&["foo.bar  baz", "  qux"]);
        let mut m = mode(&text, Point::new(0, 0));
        press(&mut m, &text, "w");
        assert_eq!(m.cursor, Point::new(0, 3), "punctuation is its own word");
        press(&mut m, &text, "w");
        assert_eq!(m.cursor, Point::new(0, 4));
        press(&mut m, &text, "w");
        assert_eq!(m.cursor, Point::new(0, 9));
        press(&mut m, &text, "w");
        assert_eq!(m.cursor, Point::new(1, 2), "next row, past the indent");
        press(&mut m, &text, "b");
        assert_eq!(m.cursor, Point::new(0, 9));
        press(&mut m, &text, "2b");
        assert_eq!(m.cursor, Point::new(0, 3));
        press(&mut m, &text, "e");
        assert_eq!(m.cursor, Point::new(0, 6));
        press(&mut m, &text, "e");
        assert_eq!(m.cursor, Point::new(0, 11));
        // At the very end nothing moves.
        let mut end = mode(&text, Point::new(1, 4));
        press(&mut end, &text, "w");
        assert_eq!(end.cursor, Point::new(1, 4));
    }

    #[test]
    fn wide_spacers_do_not_split_words() {
        let text = vec![vec!['a', '\u{4e2d}', WIDE_SPACER, 'b', ' ', 'c']];
        let mut m = mode(&text, Point::new(0, 0));
        press(&mut m, &text, "w");
        assert_eq!(m.cursor, Point::new(0, 5));
    }

    #[test]
    fn page_motions_use_the_view_height() {
        let text: Vec<Vec<char>> = (0..20).map(|_| vec!['x']).collect();
        let mut m = mode(&text, Point::new(10, 0));
        let rows = |row: usize| text[row].clone();
        m.handle(Input::Ctrl('u'), &rows);
        assert_eq!(m.cursor.row, 8);
        m.handle(Input::Ctrl('d'), &rows);
        m.handle(Input::Ctrl('f'), &rows);
        assert_eq!(m.cursor.row, 14);
        m.handle(Input::PageUp, &rows);
        assert_eq!(m.cursor.row, 10);
        m.handle(Input::Ctrl('x'), &rows);
        assert_eq!(m.cursor.row, 10);
    }

    #[test]
    fn visual_selection_orders_and_toggles() {
        let text = lines(&["abcdef", "ghijkl"]);
        let mut m = mode(&text, Point::new(1, 3));
        assert_eq!(m.range(), None);
        press(&mut m, &text, "vkh");
        assert_eq!(m.selection, Selection::Character);
        assert_eq!(m.range(), Some((Point::new(0, 2), Point::new(1, 3))));
        press(&mut m, &text, "V");
        assert_eq!(m.range(), Some((Point::new(0, 0), Point::new(1, 5))), "line mode keeps the anchor");
        assert_eq!(m.status(), "VISUAL LINE  1/2");
        press(&mut m, &text, "V");
        assert_eq!(m.range(), None, "the same key ends it");
        press(&mut m, &text, "l");
        press(&mut m, &text, "v");
        assert_eq!(m.range(), Some((Point::new(0, 3), Point::new(0, 3))), "a new anchor");
    }

    #[test]
    fn yank_escape_and_quit() {
        let text = lines(&["abcdef", "ghijkl"]);
        let rows = |row: usize| text[row].clone();
        let mut m = mode(&text, Point::new(1, 2));
        // Nothing selected: the cursor's line.
        assert_eq!(press(&mut m, &text, "y"), Outcome::Copy(Point::new(1, 0), Point::new(1, 5)));
        press(&mut m, &text, "vl");
        assert_eq!(m.handle(Input::Enter, &rows), Outcome::Copy(Point::new(1, 2), Point::new(1, 3)));
        // Escape drops the selection, then leaves.
        assert_eq!(m.handle(Input::Escape, &rows), Outcome::Stay);
        assert_eq!(m.range(), None);
        assert_eq!(m.handle(Input::Escape, &rows), Outcome::Exit);
        assert_eq!(press(&mut m, &text, "q"), Outcome::Exit);
        assert_eq!(press(&mut m, &text, "z"), Outcome::Stay, "unknown keys are swallowed");
    }

    #[test]
    fn scrolls_only_when_the_cursor_leaves_the_view() {
        let mut m = CopyMode::new(Point::new(50, 0), 100, 10, 20);
        assert_eq!(m.scroll_target(40, 20), None);
        assert_eq!(m.scroll_target(51, 20), Some(50));
        assert_eq!(m.scroll_target(20, 20), Some(31));
        m.resize(30, 5, 10);
        assert_eq!(m.cursor, Point::new(29, 0), "history trimmed: the cursor stays on screen");
    }
}
