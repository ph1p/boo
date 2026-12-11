//! The grid over `alacritty_terminal`.

use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{self, Boundary, Column, Direction, Line, Point};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags as GridFlags, Hyperlink};
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::term::{ClipboardType, Config, Term, TermDamage, TermMode};
use alacritty_terminal::vte::ansi::{ClearMode, Handler, NamedColor, Processor};

use super::{CellView, Clipboard, Damage, SelectionKind, TermEvent, WIDE_SPACER};
use crate::style::{CursorStyle, Modes, Rgb, Side};
use crate::TermSize;

mod convert;

/// A screen point: screen row and column, ordered row first.
type At = (usize, usize);

impl From<ClipboardType> for Clipboard {
    fn from(ty: ClipboardType) -> Self {
        match ty {
            ClipboardType::Clipboard => Clipboard::Clipboard,
            ClipboardType::Selection => Clipboard::Selection,
        }
    }
}

impl From<SelectionKind> for SelectionType {
    fn from(kind: SelectionKind) -> Self {
        match kind {
            SelectionKind::Simple => SelectionType::Simple,
            SelectionKind::Block => SelectionType::Block,
            SelectionKind::Semantic => SelectionType::Semantic,
            SelectionKind::Lines => SelectionType::Lines,
        }
    }
}

#[derive(Clone, Default)]
struct Listener(Arc<Mutex<Vec<Event>>>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        if let Ok(mut events) = self.0.lock() {
            events.push(event);
        }
    }
}

struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

impl From<TermSize> for Size {
    fn from(size: TermSize) -> Self {
        Size { cols: size.cols.max(1) as usize, rows: size.rows.max(1) as usize }
    }
}

pub(super) struct Grid {
    term: Term<Listener>,
    parser: Processor,
    raw: Listener,
    /// History lines kept at most.
    scrollback: usize,
    size: TermSize,
    cell_px: (u16, u16),
}

impl Grid {
    pub(super) fn new(size: TermSize, scrollback: usize) -> Self {
        let raw = Listener::default();
        let config = Config { scrolling_history: scrollback, ..Config::default() };
        let term = Term::new(config, &Size::from(size), raw.clone());
        Grid { term, parser: Processor::new(), raw, scrollback, size, cell_px: (0, 0) }
    }

    pub(super) fn cols(&self) -> usize {
        self.term.columns()
    }

    pub(super) fn rows(&self) -> usize {
        self.term.screen_lines()
    }

    pub(super) fn history(&self) -> usize {
        self.term.grid().history_size()
    }

    pub(super) fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    pub(super) fn alt_screen(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// The cursor in the active area as `(row, col)`.
    pub(super) fn cursor(&self) -> (usize, usize) {
        let point = self.term.grid().cursor.point;
        (point.line.0.max(0) as usize, point.column.0)
    }

    pub(super) fn modes(&self) -> Modes {
        convert::modes(*self.term.mode())
    }

    pub(super) fn cursor_style(&self) -> Option<CursorStyle> {
        convert::cursor_style(self.term.cursor_style())
    }

    pub(super) fn color_override(&self, index: usize) -> Option<Rgb> {
        let colors = self.term.colors();
        (index < alacritty_terminal::term::color::COUNT).then(|| colors[index]).flatten().map(convert::rgb)
    }

    pub(super) fn resize(&mut self, size: TermSize) {
        self.size = size;
        self.term.resize(Size::from(size));
    }

    pub(super) fn set_cell_size(&mut self, width: u16, height: u16) {
        self.cell_px = (width, height);
    }

    /// The events alacritty sent since the last call; titles as the program
    /// set them, queries already answered.
    pub(super) fn take_events(&mut self) -> Vec<TermEvent> {
        let raw = match self.raw.0.lock() {
            Ok(mut events) => std::mem::take(&mut *events),
            Err(_) => return Vec::new(),
        };
        raw.into_iter()
            .filter_map(|event| {
                Some(match event {
                    Event::Title(title) => TermEvent::Title(Some(title)),
                    Event::ResetTitle => TermEvent::Title(None),
                    Event::Bell => TermEvent::Bell,
                    Event::PtyWrite(text) => TermEvent::PtyWrite(text),
                    Event::ClipboardStore(ty, text) => TermEvent::ClipboardStore(ty.into(), text),
                    Event::ClipboardLoad(ty, format) => TermEvent::ClipboardLoad(ty.into(), format),
                    Event::ColorRequest(index, format) => {
                        let rgb = self.term.colors()[index].unwrap_or_else(|| default_color(index));
                        TermEvent::PtyWrite(format(rgb))
                    }
                    Event::TextAreaSizeRequest(format) => TermEvent::PtyWrite(format(WindowSize {
                        num_lines: self.size.rows,
                        num_cols: self.size.cols,
                        cell_width: self.cell_px.0,
                        cell_height: self.cell_px.1,
                    })),
                    _ => return None,
                })
            })
            .collect()
    }

    /// The viewport rows alacritty recorded as changed since the last call.
    pub(super) fn take_damage(&mut self) -> Damage {
        let damage = match self.term.damage() {
            TermDamage::Full => Damage::Full,
            TermDamage::Partial(lines) => Damage::Rows(lines.map(|line| line.line).collect()),
        };
        self.term.reset_damage();
        damage
    }

    /// Parses `bytes`; returns the lines gone from the top of the history.
    ///
    /// The bytes go in pieces small enough that the bottom screen row cannot
    /// scroll out of a full history within one: each scrolled line takes at
    /// least one byte (a line feed or a wrapping character), so that row is
    /// still in the grid afterwards and tells exactly how far lines moved.
    pub(super) fn advance(&mut self, bytes: &[u8]) -> u64 {
        let mut gone = 0;
        let mut rest = bytes;
        while !rest.is_empty() {
            let limit = (self.history() + self.rows()).saturating_sub(1).max(1);
            let (piece, tail) = rest.split_at(rest.len().min(limit));
            gone += self.advance_piece(piece);
            rest = tail;
        }
        gone
    }

    /// Identity of the row at row index `row` (0 = oldest history line):
    /// alacritty rotates its row ring as lines scroll, so a row's cells stay
    /// where they are in memory until the row is reused at the bottom.
    fn row_identity(&self, row: usize) -> *const Cell {
        let line = Line(row as i32 - self.history() as i32);
        &self.term.grid()[line][Column(0)] as *const Cell
    }

    /// Where the row once at index `before` is now: searched upwards, as
    /// lines only move up (scrolled or cleared away).
    fn find_row(&self, identity: *const Cell, before: usize) -> Option<usize> {
        let total = self.history() + self.rows();
        (0..=before.min(total.saturating_sub(1))).rev().find(|&row| std::ptr::eq(self.row_identity(row), identity))
    }

    fn advance_piece(&mut self, bytes: &[u8]) -> u64 {
        let alt_before = self.alt_screen();
        let history_before = self.history();
        let line_before = self.term.grid().cursor.point.line.0;
        let anchor_row = history_before + self.rows() - 1;
        let anchor = (!alt_before).then(|| self.row_identity(anchor_row));
        self.parser.advance(&mut self.term, bytes);
        if alt_before || self.alt_screen() {
            return 0;
        }
        let history = self.history();
        let moved = anchor.and_then(|anchor| self.find_row(anchor, anchor_row)).map(|row| (anchor_row - row) as u64);
        if let Some(moved) = moved {
            moved
        } else if history < history_before {
            // Cleared (CSI 3 J): the lines above went away.
            (history_before - history) as u64
        } else if history >= self.scrollback {
            // A full history drops a line for each one scrolled in. alacritty
            // does not count them, so estimate from the line feeds the cursor
            // did not move down for (wrapped lines are missed).
            let feeds = bytes.iter().filter(|&&b| matches!(b, b'\n' | 0x0b | 0x0c)).count() as i64;
            let line = self.term.grid().cursor.point.line.0;
            let scrolled = (i64::from(line_before) + feeds - i64::from(line)).max(0);
            (scrolled - (history - history_before) as i64).max(0) as u64
        } else {
            0
        }
    }

    fn screen_line(&self, row: usize) -> Line {
        let row = row.min((self.history() + self.rows()).saturating_sub(1));
        Line(row as i32 - self.history() as i32)
    }

    fn screen_point(&self, point: Point) -> At {
        ((self.history() as i32 + point.line.0).max(0) as usize, point.column.0)
    }

    /// The cells of screen row `row`, drawn on viewport row `view_row`.
    pub(super) fn row_cells(&self, row: usize, view_row: usize, with_selection: bool) -> Vec<CellView> {
        let selection = match &self.term.selection {
            Some(s) if with_selection && !s.is_empty() => s.to_range(&self.term),
            _ => None,
        };
        let line_index = self.screen_line(row);
        let line = &self.term.grid()[line_index];
        (0..self.cols())
            .map(|col| {
                let cell = &line[Column(col)];
                let point = Point::new(line_index, Column(col));
                CellView {
                    row: view_row,
                    col,
                    c: cell.c,
                    fg: convert::color(cell.fg),
                    bg: convert::color(cell.bg),
                    flags: convert::flags(cell.flags),
                    zerowidth: cell.zerowidth().map(<[char]>::to_vec).unwrap_or_default(),
                    selected: selection.is_some_and(|range| range.contains(point)),
                }
            })
            .collect()
    }

    pub(super) fn screen_row(&self, row: usize) -> Vec<char> {
        let line = &self.term.grid()[self.screen_line(row)];
        (0..self.cols())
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

    pub(super) fn screen_row_marks(&self, row: usize) -> Vec<(usize, Vec<char>)> {
        let line = &self.term.grid()[self.screen_line(row)];
        (0..self.cols())
            .filter_map(|col| line[Column(col)].zerowidth().map(|marks| (col, marks.to_vec())))
            .filter(|(_, marks)| !marks.is_empty())
            .collect()
    }

    pub(super) fn wraps(&self, row: usize) -> bool {
        let cols = self.cols();
        cols > 0 && self.term.grid()[self.screen_line(row)][Column(cols - 1)].flags.contains(GridFlags::WRAPLINE)
    }

    pub(super) fn screen_text(&self, start: At, end: At) -> String {
        let last = self.cols().saturating_sub(1);
        let point = |(row, col): At| Point::new(self.screen_line(row), Column(col.min(last)));
        self.term.bounds_to_string(point(start), point(end))
    }

    fn link_at(&self, row: usize, col: usize) -> Option<Hyperlink> {
        if row >= self.rows() || col >= self.cols() {
            return None;
        }
        let line = Line(row as i32 - self.display_offset() as i32);
        self.term.grid()[line][Column(col)].hyperlink()
    }

    pub(super) fn hyperlink_at(&self, row: usize, col: usize) -> Option<String> {
        self.link_at(row, col).map(|link| link.uri().to_string())
    }

    pub(super) fn hyperlink_runs(&self, row: usize, col: usize) -> Vec<(usize, usize, usize)> {
        let Some(link) = self.link_at(row, col) else { return Vec::new() };
        let grid = self.term.grid();
        let offset = self.display_offset() as i32;
        let cols = self.cols();
        let mut runs = Vec::new();
        for r in 0..self.rows() {
            let line = &grid[Line(r as i32 - offset)];
            let mut start = None;
            for c in 0..=cols {
                let same = c < cols && line[Column(c)].hyperlink().as_ref() == Some(&link);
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

    pub(super) fn scroll(&mut self, delta: i32) {
        self.term.scroll_display(Scroll::Delta(delta));
    }

    pub(super) fn scroll_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    pub(super) fn start_selection(&mut self, kind: SelectionKind, at: At, side: Side) {
        let point = Point::new(self.screen_line(at.0), Column(at.1));
        self.term.selection = Some(Selection::new(kind.into(), point, convert::side(side)));
    }

    pub(super) fn update_selection(&mut self, at: At, side: Side) {
        let point = Point::new(self.screen_line(at.0), Column(at.1));
        if let Some(selection) = self.term.selection.as_mut() {
            selection.update(point, convert::side(side));
        }
    }

    pub(super) fn clear_selection(&mut self) -> bool {
        self.term.selection.take().is_some()
    }

    pub(super) fn has_selection(&self) -> bool {
        self.term.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    pub(super) fn selection_range(&self) -> Option<(At, At)> {
        let range = self.term.selection.as_ref().filter(|s| !s.is_empty())?.to_range(&self.term)?;
        Some((self.screen_point(range.start), self.screen_point(range.end)))
    }

    pub(super) fn selection_text(&self) -> Option<String> {
        self.term.selection_to_string()
    }

    pub(super) fn find(&mut self, text: &str, up: bool) -> bool {
        let Ok(mut regex) = RegexSearch::new(&escape_regex(text)) else { return false };
        let last = self.term.selection.as_ref().and_then(|selection| selection.to_range(&self.term));
        let origin = match (last, up) {
            (Some(range), true) => range.start.sub(&self.term, Boundary::None, 1),
            (Some(range), false) => range.end.add(&self.term, Boundary::None, 1),
            (None, true) => {
                let bottom = self.rows() as i32 - 1 - self.display_offset() as i32;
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
        true
    }

    /// Scrolls the screen `shift` lines up, moves the cursor with it and
    /// clears the history.
    pub(super) fn clear_history(&mut self, shift: usize) {
        let cursor = self.term.grid().cursor.point;
        if shift > 0 {
            self.term.scroll_up(shift);
            self.term.goto(cursor.line.0 - shift as i32, cursor.column.0);
        }
        self.term.clear_screen(ClearMode::Saved);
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

/// xterm's default palette; foreground/background and beyond fall back to light gray on black.
fn default_color(index: usize) -> alacritty_terminal::vte::ansi::Rgb {
    const BASE: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (205, 0, 0),
        (0, 205, 0),
        (205, 205, 0),
        (0, 0, 238),
        (205, 0, 205),
        (0, 205, 205),
        (229, 229, 229),
        (127, 127, 127),
        (255, 0, 0),
        (0, 255, 0),
        (255, 255, 0),
        (92, 92, 255),
        (255, 0, 255),
        (0, 255, 255),
        (255, 255, 255),
    ];
    let (r, g, b) = match index {
        0..=15 => BASE[index],
        16..=231 => {
            let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
            let i = index - 16;
            (level(i / 36), level(i / 6 % 6), level(i % 6))
        }
        232..=255 => {
            let v = (8 + (index - 232) * 10) as u8;
            (v, v, v)
        }
        i if i == NamedColor::Background as usize => (0, 0, 0),
        _ => (229, 229, 229),
    };
    alacritty_terminal::vte::ansi::Rgb { r, g, b }
}
