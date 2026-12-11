//! Terminal emulation over `alacritty_terminal`: feed bytes, read the grid, drain events.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::selection::SelectionType;
use alacritty_terminal::term::{ClipboardType, Config, Term, TermDamage, TermMode};
use alacritty_terminal::vte::ansi::Processor;

use alacritty_terminal::term::cell::Cell;
use alacritty_terminal::vte::ansi::NamedColor;

pub use crate::style::{Color, CursorShape, CursorStyle, Flags, Modes, Rgb, Side};

use crate::program_status::{ProgramStatus, ProgramStatusStore, QUERY_REPLY};
use crate::TermSize;

use osc::{OscHit, OscScanner};
pub use prompt_edit::PromptEdit;

mod convert;
mod marks;
mod osc;
mod prompt_edit;
#[cfg(test)]
mod tests;
mod view;

/// What [`Terminal::screen_row`] puts in the cell after a wide character.
pub const WIDE_SPACER: char = '\0';

/// Which clipboard an OSC 52 request targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clipboard {
    Clipboard,
    Selection,
}

impl From<ClipboardType> for Clipboard {
    fn from(ty: ClipboardType) -> Self {
        match ty {
            ClipboardType::Clipboard => Clipboard::Clipboard,
            ClipboardType::Selection => Clipboard::Selection,
        }
    }
}

/// Something the terminal wants its host to know or do.
#[derive(Clone)]
pub enum TermEvent {
    /// New title; `None` resets to the default.
    Title(Option<String>),
    /// Working directory reported via OSC 7.
    Cwd(String),
    Bell,
    /// Bytes that must be written back to the PTY (query replies).
    PtyWrite(String),
    /// OSC 52 copy.
    ClipboardStore(Clipboard, String),
    /// OSC 52 paste: write `format(contents)` to the PTY.
    ClipboardLoad(Clipboard, Arc<dyn Fn(&str) -> String + Send + Sync>),
    /// Boo's shell integration started a command (`OSC 2 ; BOO_CMD:cmd_start;<command>`).
    CommandStart(String),
    /// The command ended (`BOO_CMD:cmd_end;<exit code>`); `None` when the code does not parse.
    CommandEnd(Option<i32>),
    /// The most urgent program status changed (OSC 7501); `None` when no record is left.
    ProgramStatus(Option<ProgramStatus>),
    /// A program asked to be resumed later (the OSC 7577 body, unverified).
    ProgramResume(String),
}

impl fmt::Debug for TermEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TermEvent::Title(t) => write!(f, "Title({t:?})"),
            TermEvent::Cwd(c) => write!(f, "Cwd({c:?})"),
            TermEvent::Bell => write!(f, "Bell"),
            TermEvent::PtyWrite(s) => write!(f, "PtyWrite({s:?})"),
            TermEvent::ClipboardStore(c, s) => write!(f, "ClipboardStore({c:?}, {s:?})"),
            TermEvent::ClipboardLoad(c, _) => write!(f, "ClipboardLoad({c:?})"),
            TermEvent::CommandStart(c) => write!(f, "CommandStart({c:?})"),
            TermEvent::CommandEnd(c) => write!(f, "CommandEnd({c:?})"),
            TermEvent::ProgramStatus(s) => write!(f, "ProgramStatus({s:?})"),
            TermEvent::ProgramResume(b) => write!(f, "ProgramResume({b:?})"),
        }
    }
}

/// Title prefix of the command reports from Boo's shell integration scripts.
const COMMAND_PREFIX: &str = "BOO_CMD:";

/// `cmd_start;<command>` or `cmd_end;<exit code>`; other actions are dropped.
fn command_event(payload: &str) -> Option<TermEvent> {
    match payload.split_once(';')? {
        ("cmd_start", command) => Some(TermEvent::CommandStart(command.to_string())),
        ("cmd_end", code) => Some(TermEvent::CommandEnd(code.trim().parse().ok())),
        _ => None,
    }
}

/// One visible cell, for rendering. `row`/`col` are viewport coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellView {
    pub row: usize,
    pub col: usize,
    pub c: char,
    pub fg: Color,
    pub bg: Color,
    pub flags: Flags,
    /// Combining (zero-width) characters drawn on top of `c`; usually empty.
    pub zerowidth: Vec<char>,
    /// Inside the current selection.
    pub selected: bool,
}

/// How a selection grows from where it started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionKind {
    /// Exactly the cells between start and end.
    Simple,
    /// A rectangle.
    Block,
    /// Whole words (double click).
    Semantic,
    /// Whole lines (triple click).
    Lines,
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

/// Where [`Terminal::generation`] values and terminal ids come from: shared
/// by every terminal, so a value never repeats, even across terminals.
static GENERATIONS: AtomicU64 = AtomicU64::new(1);

fn next_generation() -> u64 {
    GENERATIONS.fetch_add(1, Ordering::Relaxed)
}

/// A terminal emulator: screen, scrollback, title, cwd and pending events.
pub struct Terminal {
    term: Term<Listener>,
    /// Unique among the terminals of this process.
    id: u64,
    /// Bumped whenever what the view shows may have changed.
    generation: u64,
    /// Per viewport row, the [`Terminal::generation`] it last changed in.
    row_generations: Vec<u64>,
    parser: Processor,
    raw: Listener,
    osc: OscScanner,
    events: Vec<TermEvent>,
    /// OSC 7501 records.
    program_status: ProgramStatusStore,
    size: TermSize,
    cell_px: (u16, u16),
    title: Option<String>,
    cwd: Option<String>,
    /// History lines kept at most.
    scrollback: usize,
    /// Lines gone from the top of the primary screen's history (scrolled
    /// out of a full history, or cleared): screen row `r` is absolute line
    /// `dropped + r`, which does not change as output scrolls.
    dropped: u64,
    /// Shell-integration marks, oldest first.
    marks: Vec<Mark>,
    /// The commands Boo's shell integration reported (`cmd_start`), by the
    /// absolute line of their output mark, oldest first.
    commands: Vec<(u64, String)>,
}

/// What a shell-integration mark stands for (OSC 133 / Boo's `BOO_CMD`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarkKind {
    /// `A`: a prompt starts.
    Prompt,
    /// `B`: the command line starts (end of the prompt).
    Input,
    /// `C`: the command runs; its output starts.
    Output,
    /// `D`: the command finished, with its exit code when given.
    End(Option<i32>),
}

/// A mark at an absolute line (see [`Terminal::dropped`]) and column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mark {
    kind: MarkKind,
    line: u64,
    col: usize,
}

/// A finished command that failed, as [`Terminal::failed_block_at`] finds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailedBlock {
    /// The screen row its prompt starts on.
    pub prompt_row: usize,
    pub command: String,
    pub output: String,
    pub exit_code: i32,
}

/// Marks kept at most; the oldest go first.
const MARKS_MAX: usize = 10_000;

impl Terminal {
    /// `scrollback` is the number of history lines kept above the screen.
    pub fn new(size: TermSize, scrollback: usize) -> Self {
        let raw = Listener::default();
        let config = Config { scrolling_history: scrollback, ..Config::default() };
        let term = Term::new(config, &Size::from(size), raw.clone());
        let generation = next_generation();
        Terminal {
            term,
            id: next_generation(),
            generation,
            row_generations: vec![generation; Size::from(size).rows],
            parser: Processor::new(),
            raw,
            osc: OscScanner::default(),
            events: Vec::new(),
            program_status: ProgramStatusStore::default(),
            size,
            cell_px: (0, 0),
            title: None,
            cwd: None,
            scrollback,
            dropped: 0,
            marks: Vec::new(),
            commands: Vec::new(),
        }
    }

    /// Parses output bytes from the PTY.
    pub fn feed(&mut self, bytes: &[u8]) {
        // Marks belong where the cursor is when their sequence ends, so the
        // bytes are parsed in pieces split right after each mark.
        let mut from = 0;
        // The status before the first report in these bytes; most have none.
        let mut status_before = None;
        for (end, hit) in self.osc.scan(bytes) {
            match hit {
                OscHit::Status(report) => {
                    status_before.get_or_insert_with(|| self.program_status.summary());
                    self.program_status.apply(report);
                }
                OscHit::StatusQuery(terminator) => {
                    self.events.push(TermEvent::PtyWrite(format!("\x1b]7501;{QUERY_REPLY}{terminator}")));
                }
                OscHit::Resume(body) => self.events.push(TermEvent::ProgramResume(body)),
                OscHit::Reset => {
                    status_before.get_or_insert_with(|| self.program_status.summary());
                    self.program_status.reset();
                }
                OscHit::Cwd(cwd) => {
                    self.cwd = Some(cwd.clone());
                    self.events.push(TermEvent::Cwd(cwd));
                }
                OscHit::Marks(kinds) => {
                    self.advance(&bytes[from..end]);
                    from = end;
                    if kinds.contains(&MarkKind::Prompt) {
                        status_before.get_or_insert_with(|| self.program_status.summary());
                        self.program_status.program_ended();
                    }
                    for kind in kinds {
                        self.add_mark(kind);
                    }
                }
                OscHit::Start(command) => {
                    self.advance(&bytes[from..end]);
                    from = end;
                    self.add_mark(MarkKind::Output);
                    if let Some(mark) = self.marks.last().filter(|mark| mark.kind == MarkKind::Output) {
                        self.commands.push((mark.line, command));
                        if self.commands.len() > MARKS_MAX {
                            self.commands.drain(..self.commands.len() - MARKS_MAX);
                        }
                    }
                }
            }
        }
        self.advance(&bytes[from..]);
        if let Some(before) = status_before {
            let summary = self.program_status.summary();
            if summary != before {
                self.events.push(TermEvent::ProgramStatus(summary));
            }
        }
        self.collect_events();
        self.sync_damage();
    }

    fn alt_screen(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// Parses `bytes` and keeps [`Terminal::dropped`] up to date.
    ///
    /// The bytes go in pieces small enough that the bottom screen row cannot
    /// scroll out of a full history within one: each scrolled line takes at
    /// least one byte (a line feed or a wrapping character), so that row is
    /// still in the grid afterwards and tells exactly how far lines moved.
    fn advance(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while !rest.is_empty() {
            let limit = (self.history_size() + self.term.screen_lines()).saturating_sub(1).max(1);
            let (piece, tail) = rest.split_at(rest.len().min(limit));
            self.advance_piece(piece);
            rest = tail;
        }
    }

    /// Identity of the row at row index `row` (0 = oldest history line):
    /// alacritty rotates its row ring as lines scroll, so a row's cells stay
    /// where they are in memory until the row is reused at the bottom.
    fn row_identity(&self, row: usize) -> *const Cell {
        let line = Line(row as i32 - self.history_size() as i32);
        &self.term.grid()[line][Column(0)] as *const Cell
    }

    /// Where the row once at index `before` is now: searched upwards, as
    /// lines only move up (scrolled or cleared away).
    fn find_row(&self, identity: *const Cell, before: usize) -> Option<usize> {
        let total = self.history_size() + self.term.screen_lines();
        (0..=before.min(total.saturating_sub(1))).rev().find(|&row| std::ptr::eq(self.row_identity(row), identity))
    }

    fn advance_piece(&mut self, bytes: &[u8]) {
        let alt_before = self.alt_screen();
        let history_before = self.history_size();
        let line_before = self.term.grid().cursor.point.line.0;
        let anchor_row = history_before + self.term.screen_lines() - 1;
        let anchor = (!alt_before).then(|| self.row_identity(anchor_row));
        self.parser.advance(&mut self.term, bytes);
        if alt_before || self.alt_screen() {
            return;
        }
        let history = self.history_size();
        let moved = anchor.and_then(|anchor| self.find_row(anchor, anchor_row)).map(|row| (anchor_row - row) as u64);
        let gone = if let Some(moved) = moved {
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
        };
        if gone > 0 {
            self.dropped += gone;
            self.prune_marks();
        }
    }

    pub fn resize(&mut self, size: TermSize) {
        self.size = size;
        self.term.resize(Size::from(size));
        self.sync_damage();
    }

    /// Unique among the terminals of this process: a key for caches of what
    /// a terminal drew.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Grows whenever what the view shows may have changed: output, a
    /// resize, scrolling or the selection. Values never repeat, not even
    /// across terminals.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Per viewport row, the [`Terminal::generation`] it last changed in: a
    /// row whose value is unchanged since it was drawn still looks the same.
    /// The cursor is not part of it; it moves on its own.
    pub fn row_generations(&self) -> &[u64] {
        &self.row_generations
    }

    /// Moves what alacritty recorded as damaged since the last call into
    /// [`Terminal::row_generations`].
    fn sync_damage(&mut self) {
        let generation = next_generation();
        self.generation = generation;
        let rows = self.term.screen_lines();
        self.row_generations.resize(rows, generation);
        match self.term.damage() {
            TermDamage::Full => self.row_generations.fill(generation),
            TermDamage::Partial(lines) => {
                for line in lines {
                    if let Some(row) = self.row_generations.get_mut(line.line) {
                        *row = generation;
                    }
                }
            }
        }
        self.term.reset_damage();
    }

    /// Every row changed: the selection moved, which damage does not track.
    fn touch_all(&mut self) {
        self.sync_damage();
        let generation = self.generation;
        self.row_generations.fill(generation);
    }

    pub fn size(&self) -> TermSize {
        self.size
    }

    /// Cell size in pixels, used to answer text-area size queries (CSI 14 t).
    pub fn set_cell_size(&mut self, width: u16, height: u16) {
        self.cell_px = (width, height);
    }

    pub fn title(&self) -> Option<String> {
        self.title.clone()
    }

    /// Working directory from the last OSC 7 (`file://host/path`), percent-decoded.
    pub fn cwd(&self) -> Option<String> {
        self.cwd.clone()
    }

    /// Cursor position in the viewport as `(row, col)`.
    pub fn cursor(&self) -> (usize, usize) {
        let point = self.term.grid().cursor.point;
        let row = point.line.0 + self.term.grid().display_offset() as i32;
        (row.max(0) as usize, point.column.0)
    }

    /// Takes every event queued since the last call.
    pub fn drain_events(&mut self) -> Vec<TermEvent> {
        std::mem::take(&mut self.events)
    }

    /// The modes the program set that a frontend acts on.
    pub fn modes(&self) -> Modes {
        convert::modes(*self.term.mode())
    }

    /// The cursor the program picked (DECSCUSR); `None` when it picked none.
    pub fn cursor_style(&self) -> Option<CursorStyle> {
        convert::cursor_style(self.term.cursor_style())
    }

    /// The color the program set for color table entry `index` (OSC 4, or
    /// OSC 10/11/12 for the [`crate::style::slot`] entries); `None` when unset.
    pub fn color_override(&self, index: usize) -> Option<Rgb> {
        let colors = self.term.colors();
        (index < alacritty_terminal::term::color::COUNT).then(|| colors[index]).flatten().map(convert::rgb)
    }

    fn collect_events(&mut self) {
        let raw = match self.raw.0.lock() {
            Ok(mut events) => std::mem::take(&mut *events),
            Err(_) => return,
        };
        for event in raw {
            let mapped = match event {
                // The shell integration reports commands as titles; they never reach the title bar.
                Event::Title(title) if title.starts_with(COMMAND_PREFIX) => {
                    match command_event(&title[COMMAND_PREFIX.len()..]) {
                        Some(event) => event,
                        None => continue,
                    }
                }
                Event::Title(title) => {
                    self.title = Some(title.clone());
                    TermEvent::Title(Some(title))
                }
                Event::ResetTitle => {
                    self.title = None;
                    TermEvent::Title(None)
                }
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
                _ => continue,
            };
            self.events.push(mapped);
        }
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
