//! The grid over `alacritty_terminal`.

use std::borrow::Cow;
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags as GridFlags, Hyperlink};
use alacritty_terminal::term::{ClipboardType, Config, Osc52, Term, TermDamage, TermMode};
use alacritty_terminal::vte::ansi::{ClearMode, Handler, NamedColor, Processor};

use super::view::push_runs;
use super::{CellView, Clipboard, Damage, RowText, TermEvent, WIDE_SPACER};
use crate::style::{CursorStyle, Modes, Rgb};
use crate::TermSize;

mod convert;

impl From<ClipboardType> for Clipboard {
    fn from(ty: ClipboardType) -> Self {
        match ty {
            ClipboardType::Clipboard => Clipboard::Clipboard,
            ClipboardType::Selection => Clipboard::Selection,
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
    size: TermSize,
    cell_px: (u16, u16),
}

impl Grid {
    pub(super) fn new(size: TermSize, scrollback: usize) -> Self {
        let raw = Listener::default();
        // Reads come through too: the app asks the user before it answers one.
        let config = Config { scrolling_history: scrollback, osc52: Osc52::CopyPaste, ..Config::default() };
        let term = Term::new(config, &Size::from(size), raw.clone());
        Grid { term, parser: Processor::new(), raw, size, cell_px: (0, 0) }
    }

    pub(super) fn size(&self) -> TermSize {
        self.size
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

    /// Alacritty's encoder lives in its frontend: the GUI encodes keys itself.
    pub(super) fn encode_key(&mut self, _key: super::TermKey, _mods: super::KeyMods) -> Option<Vec<u8>> {
        None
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

    /// Parses `bytes`; with `track`, returns how far the bottom screen row
    /// moved up, which is the lines gone from the top of a full history.
    pub(super) fn advance_piece(&mut self, bytes: &[u8], track: bool) -> Option<u64> {
        let anchor_row = self.history() + self.rows() - 1;
        let anchor = track.then(|| self.row_identity(anchor_row));
        self.parser.advance(&mut self.term, bytes);
        let row = self.find_row(anchor?, anchor_row)?;
        Some((anchor_row - row) as u64)
    }

    fn screen_line(&self, row: usize) -> Line {
        let row = row.min((self.history() + self.rows()).saturating_sub(1));
        Line(row as i32 - self.history() as i32)
    }

    /// The cells of screen row `row`; their viewport row and selection are
    /// left for the caller.
    pub(super) fn row_cells(&self, row: usize) -> Cow<'_, [CellView]> {
        let line = &self.term.grid()[self.screen_line(row)];
        (0..self.cols())
            .map(|col| {
                let cell = &line[Column(col)];
                CellView {
                    row: 0,
                    col,
                    c: cell.c,
                    fg: convert::color(cell.fg),
                    bg: convert::color(cell.bg),
                    flags: convert::flags(cell.flags),
                    zerowidth: cell.zerowidth().map(<[char]>::to_vec).unwrap_or_default(),
                    selected: false,
                }
            })
            .collect()
    }

    /// Reads screen row `row` into `out` (cleared).
    pub(super) fn read_row(&self, row: usize, out: &mut RowText) {
        let line = &self.term.grid()[self.screen_line(row)];
        for col in 0..self.cols() {
            let cell = &line[Column(col)];
            let spacer = cell.flags.intersects(GridFlags::WIDE_CHAR_SPACER | GridFlags::LEADING_WIDE_CHAR_SPACER);
            out.chars.push(if spacer { WIDE_SPACER } else { cell.c });
            if let Some(marks) = cell.zerowidth().filter(|marks| !marks.is_empty()) {
                out.marks.push((col, marks.to_vec()));
            }
        }
        if let Some(last) = self.cols().checked_sub(1).map(|col| &line[Column(col)]) {
            out.wraps = last.flags.contains(GridFlags::WRAPLINE);
            out.head = last.flags.contains(GridFlags::LEADING_WIDE_CHAR_SPACER);
        }
    }

    pub(super) fn wraps(&self, row: usize) -> bool {
        let cols = self.cols();
        cols > 0 && self.term.grid()[self.screen_line(row)][Column(cols - 1)].flags.contains(GridFlags::WRAPLINE)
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
            let same = (0..cols).map(|c| line[Column(c)].hyperlink().as_ref() == Some(&link));
            push_runs(r, same, &mut runs);
        }
        runs
    }

    pub(super) fn scroll(&mut self, delta: i32) {
        self.term.scroll_display(Scroll::Delta(delta));
    }

    pub(super) fn scroll_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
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
