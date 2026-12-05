//! Terminal emulation over `alacritty_terminal`: feed bytes, read the grid, drain events.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::term::{ClipboardType, Config, Term, TermDamage, TermMode};
use alacritty_terminal::vte::ansi::{ClearMode, Handler, Processor};

/// Which half of a cell a pointer is over; selections include a cell only
/// when they cover the right side of their start and the left of their end.
pub use alacritty_terminal::index::Side;
use alacritty_terminal::term::cell::Cell;
pub use alacritty_terminal::term::cell::Flags;
pub use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

use crate::TermSize;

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
    /// An agent reported its state (OSC 7501, herdr's open agent status protocol).
    AgentStatus {
        state: String,
        app: Option<String>,
        message: Option<String>,
    },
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
            TermEvent::AgentStatus { state, app, message } => {
                write!(f, "AgentStatus({state:?}, {app:?}, {message:?})")
            }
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
        for (end, hit) in self.osc.scan(bytes) {
            match hit {
                OscHit::AgentStatus { state, app, message } => {
                    self.events.push(TermEvent::AgentStatus { state, app, message });
                }
                OscHit::Cwd(cwd) => {
                    self.cwd = Some(cwd.clone());
                    self.events.push(TermEvent::Cwd(cwd));
                }
                OscHit::Marks(kinds) => {
                    self.advance(&bytes[from..end]);
                    from = end;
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

    fn prune_marks(&mut self) {
        let dropped = self.dropped;
        self.marks.retain(|mark| mark.line >= dropped);
        self.commands.retain(|(line, _)| *line >= dropped);
    }

    /// Records a mark at the cursor; marks on the alternate screen are dropped.
    fn add_mark(&mut self, kind: MarkKind) {
        if self.alt_screen() {
            return;
        }
        let (row, col) = self.cursor_screen_point();
        let line = self.dropped + row as u64;
        // A shell can report one boundary twice (its own OSC 133 and Boo's
        // `BOO_CMD`); keep one.
        if self.marks.last().is_some_and(|last| last.kind == kind && last.line == line) {
            return;
        }
        self.marks.push(Mark { kind, line, col });
        if self.marks.len() > MARKS_MAX {
            self.marks.drain(..self.marks.len() - MARKS_MAX);
        }
    }

    /// The screen row of absolute line `line`, if it is still kept.
    fn mark_row(&self, line: u64) -> Option<usize> {
        let row = line.checked_sub(self.dropped)? as usize;
        (row < self.screen_rows()).then_some(row)
    }

    /// Screen rows where a prompt starts (shell integration), top to bottom.
    pub fn prompt_rows(&self) -> Vec<usize> {
        let mut rows: Vec<usize> = self
            .marks
            .iter()
            .filter(|mark| mark.kind == MarkKind::Prompt)
            .filter_map(|mark| self.mark_row(mark.line))
            .collect();
        rows.dedup();
        rows
    }

    /// Scrolls the previous (`up`) or next prompt to the top of the view,
    /// counting from the current top. Past the last prompt, going down shows
    /// the live screen. False when there is nowhere to go.
    pub fn scroll_to_prompt(&mut self, up: bool) -> bool {
        if self.alt_screen() {
            return false;
        }
        let top = self.viewport_top();
        let rows = self.prompt_rows();
        let target = if up {
            rows.iter().rev().find(|&&row| row < top).copied()
        } else {
            rows.iter().find(|&&row| row > top).copied()
        };
        match target {
            Some(row) => {
                let before = self.display_offset();
                self.scroll_to_row(row);
                self.display_offset() != before
            }
            None if !up && self.display_offset() != 0 => {
                self.scroll_to_bottom();
                true
            }
            None => false,
        }
    }

    /// The output of the last finished command that printed any (shell
    /// integration: from its `C` mark to its `D` mark), trailing blanks
    /// removed. `None` without one, or when its output is gone.
    pub fn last_command_output(&self) -> Option<String> {
        if self.alt_screen() {
            return None;
        }
        let last_col = self.term.columns().saturating_sub(1);
        let mut end: Option<&Mark> = None;
        for mark in self.marks.iter().rev() {
            match (mark.kind, end) {
                (MarkKind::End(_), _) => end = Some(mark),
                (MarkKind::Output, Some(stop)) => {
                    end = None;
                    // Output starts on the line after the command line.
                    let start = if mark.col > 0 { (mark.line + 1, 0) } else { (mark.line, 0) };
                    let stop = match stop.col {
                        0 => match stop.line.checked_sub(1) {
                            Some(line) => (line, last_col),
                            None => continue,
                        },
                        col => (stop.line, col - 1),
                    };
                    if stop < start || stop.0 < self.dropped {
                        continue;
                    }
                    let start_row = self.mark_row(start.0.max(self.dropped)).unwrap_or(0);
                    let start_col = if start.0 < self.dropped { 0 } else { start.1 };
                    let Some(stop_row) = self.mark_row(stop.0) else { continue };
                    let text = self.screen_text((start_row, start_col), (stop_row, stop.1));
                    let text = text.trim_end();
                    if !text.is_empty() {
                        return Some(text.to_string());
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// The finished command that failed whose block holds screen row `row`
    /// (from its prompt to its end mark), for the "Ask agent" pill. `None`
    /// on the alternate screen, for a passing or running command, and for a
    /// block with no command (Enter on an empty prompt keeps the last code).
    pub fn failed_block_at(&self, row: usize) -> Option<FailedBlock> {
        if self.alt_screen() {
            return None;
        }
        let line = self.dropped + row as u64;
        let (mut prompt, mut input, mut output) = (None::<Mark>, None::<Mark>, None::<Mark>);
        for mark in &self.marks {
            match mark.kind {
                MarkKind::Prompt => {
                    if mark.line > line {
                        return None;
                    }
                    (prompt, input, output) = (Some(*mark), None, None);
                }
                MarkKind::Input => input = Some(*mark),
                MarkKind::Output => output = Some(*mark),
                MarkKind::End(code) => {
                    // An end at column 0 shares its line with the next prompt.
                    let holds = mark.line > line || (mark.line == line && mark.col > 0);
                    if let Some(prompt) = prompt.filter(|_| holds) {
                        return self.failed_block(prompt, input, output?, *mark, code?);
                    }
                    (prompt, input, output) = (None, None, None);
                }
            }
        }
        None
    }

    fn failed_block(
        &self,
        prompt: Mark,
        input: Option<Mark>,
        output: Mark,
        end: Mark,
        code: i32,
    ) -> Option<FailedBlock> {
        if code == 0 {
            return None;
        }
        let reported = self.commands.iter().rev().find(|(line, _)| *line == output.line).map(|(_, c)| c.clone());
        let command = match reported {
            Some(command) => command,
            None => self.text_between((input?.line, input?.col), self.before(output)?),
        };
        let command = command.split_whitespace().collect::<Vec<_>>().join(" ");
        if command.is_empty() {
            return None;
        }
        // Output starts on the line after the command line.
        let start = if output.col > 0 { (output.line + 1, 0) } else { (output.line, 0) };
        let output = self.before(end).map(|stop| self.text_between(start, stop)).unwrap_or_default();
        Some(FailedBlock { prompt_row: self.mark_row(prompt.line)?, command, output, exit_code: code })
    }

    /// The cell just before `mark`: the end of the line above at column 0.
    fn before(&self, mark: Mark) -> Option<(u64, usize)> {
        match mark.col {
            0 => Some((mark.line.checked_sub(1)?, self.term.columns().saturating_sub(1))),
            col => Some((mark.line, col - 1)),
        }
    }

    /// The text from absolute `(line, col)` `start` to `stop`, both kept,
    /// cut to the lines still held; trailing blanks removed.
    fn text_between(&self, start: (u64, usize), stop: (u64, usize)) -> String {
        if stop < start || stop.0 < self.dropped {
            return String::new();
        }
        let start_row = self.mark_row(start.0.max(self.dropped)).unwrap_or(0);
        let start_col = if start.0 < self.dropped { 0 } else { start.1 };
        let Some(stop_row) = self.mark_row(stop.0) else { return String::new() };
        self.screen_text((start_row, start_col), (stop_row, stop.1)).trim_end().to_string()
    }
    /// Clears the history and moves the current prompt (or the cursor's
    /// line) to the top of the screen. False on the alternate screen.
    pub fn clear_scrollback(&mut self) -> bool {
        if self.alt_screen() {
            return false;
        }
        self.term.scroll_display(Scroll::Bottom);
        let history = self.history_size();
        let cursor = self.term.grid().cursor.point;
        let cursor_row = history + cursor.line.0.max(0) as usize;
        let top = self
            .prompt_rows()
            .into_iter()
            .rev()
            .find(|&row| row <= cursor_row)
            .filter(|&row| row >= history)
            .unwrap_or(cursor_row);
        let shift = top - history;
        if shift > 0 {
            self.term.scroll_up(shift);
            self.term.goto(cursor.line.0 - shift as i32, cursor.column.0);
        }
        self.term.clear_screen(ClearMode::Saved);
        self.dropped += top as u64;
        self.prune_marks();
        self.collect_events();
        self.touch_all();
        true
    }

    /// The OSC 8 hyperlink of the visible cell at viewport `row`/`col`.
    pub fn hyperlink_at(&self, row: usize, col: usize) -> Option<String> {
        self.link_at(row, col).map(|link| link.uri().to_string())
    }

    fn link_at(&self, row: usize, col: usize) -> Option<alacritty_terminal::term::cell::Hyperlink> {
        if row >= self.term.screen_lines() || col >= self.term.columns() {
            return None;
        }
        let line = Line(row as i32 - self.display_offset() as i32);
        self.term.grid()[line][Column(col)].hyperlink()
    }

    /// The visible cells of the OSC 8 hyperlink at viewport `row`/`col`, as
    /// `(row, first column, end column)` runs; empty without a link.
    pub fn hyperlink_runs(&self, row: usize, col: usize) -> Vec<(usize, usize, usize)> {
        let Some(link) = self.link_at(row, col) else { return Vec::new() };
        let grid = self.term.grid();
        let offset = self.display_offset() as i32;
        let mut runs = Vec::new();
        for r in 0..self.term.screen_lines() {
            let line = &grid[Line(r as i32 - offset)];
            let mut start = None;
            for c in 0..=self.term.columns() {
                let same = c < self.term.columns() && line[Column(c)].hyperlink().as_ref() == Some(&link);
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

    /// The live screen's rows joined with `'\n'`, trailing spaces and trailing
    /// blank rows removed. Ignores scrolling, so it always shows the program's screen.
    pub fn visible_text(&self) -> String {
        let mut lines: Vec<String> = Vec::with_capacity(self.term.screen_lines());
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
        if col >= self.term.columns() {
            return None;
        }
        self.cells_in_rows(std::iter::once(row)).nth(col)
    }

    fn cells_at(&self, offset: usize, with_selection: bool) -> impl Iterator<Item = CellView> + '_ {
        self.cells_of(offset, with_selection, 0..self.term.grid().screen_lines())
    }

    fn cells_of<'a>(
        &'a self,
        offset: usize,
        with_selection: bool,
        rows: impl Iterator<Item = usize> + 'a,
    ) -> impl Iterator<Item = CellView> + 'a {
        let grid = self.term.grid();
        let screen_lines = grid.screen_lines();
        let offset = offset as i32;
        let cols = grid.columns();
        let selection = match &self.term.selection {
            Some(s) if with_selection && !s.is_empty() => s.to_range(&self.term),
            _ => None,
        };
        rows.filter(move |row| *row < screen_lines).flat_map(move |row| {
            let line_index = Line(row as i32 - offset);
            let line = &grid[line_index];
            (0..cols).map(move |col| {
                let cell = &line[Column(col)];
                let point = Point::new(line_index, Column(col));
                CellView {
                    row,
                    col,
                    c: cell.c,
                    fg: cell.fg,
                    bg: cell.bg,
                    flags: cell.flags,
                    zerowidth: cell.zerowidth().map(<[char]>::to_vec).unwrap_or_default(),
                    selected: selection.is_some_and(|range| range.contains(point)),
                }
            })
        })
    }

    /// Scrolls the view `delta` lines into history (positive) or back toward
    /// the live screen (negative), clamped to the history kept.
    pub fn scroll_lines(&mut self, delta: i32) {
        self.term.scroll_display(Scroll::Delta(delta));
        self.collect_events();
        self.sync_damage();
    }

    /// Scrolls by whole screens: positive pages go up into history.
    pub fn scroll_pages(&mut self, pages: i32) {
        let rows = self.term.screen_lines() as i32;
        self.scroll_lines(pages.saturating_mul(rows));
    }

    /// Shows the live screen again.
    pub fn scroll_to_bottom(&mut self) {
        if self.display_offset() != 0 {
            self.term.scroll_display(Scroll::Bottom);
            self.collect_events();
            self.sync_damage();
        }
    }

    /// How many lines the view is scrolled up into history; 0 at the bottom.
    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    /// Lines of history above the screen.
    pub fn history_size(&self) -> usize {
        self.term.grid().history_size()
    }

    // Screen rows: history and screen as one list, 0 = the oldest history
    // line. A row keeps its number while output scrolls (until history is
    // full), so a keyboard cursor stays on its text.

    /// History lines plus screen lines.
    pub fn screen_rows(&self) -> usize {
        self.history_size() + self.term.screen_lines()
    }

    /// The screen row at the top of the view.
    pub fn viewport_top(&self) -> usize {
        self.history_size().saturating_sub(self.display_offset())
    }

    /// The program's cursor as a screen row and column.
    pub fn cursor_screen_point(&self) -> (usize, usize) {
        let point = self.term.grid().cursor.point;
        let row = (self.history_size() as i32 + point.line.0).max(0) as usize;
        (row, point.column.0)
    }

    fn screen_line(&self, row: usize) -> Line {
        let row = row.min(self.screen_rows().saturating_sub(1));
        Line(row as i32 - self.history_size() as i32)
    }

    /// One screen row, one char per cell; the spacer after a wide character
    /// is [`WIDE_SPACER`]. Combining marks are left out.
    pub fn screen_row(&self, row: usize) -> Vec<char> {
        let line = &self.term.grid()[self.screen_line(row)];
        (0..self.term.columns())
            .map(|col| {
                let cell = &line[Column(col)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    WIDE_SPACER
                } else {
                    cell.c
                }
            })
            .collect()
    }

    /// Scrolls so screen row `top` is at the top of the view, as far as history allows.
    pub fn scroll_to_row(&mut self, top: usize) {
        let offset = self.history_size().saturating_sub(top) as i32;
        let delta = offset - self.display_offset() as i32;
        if delta != 0 {
            self.scroll_lines(delta);
        }
    }

    /// The text from screen point `start` to `end` (`(row, column)`, both
    /// inclusive), lines joined with `'\n'`, trailing blanks dropped.
    /// The combining marks on screen row `row`, as `(column, marks)` for the
    /// cells that carry any; [`Terminal::screen_row`] holds only base chars.
    pub fn screen_row_marks(&self, row: usize) -> Vec<(usize, Vec<char>)> {
        let line = &self.term.grid()[self.screen_line(row)];
        (0..self.term.columns())
            .filter_map(|col| line[Column(col)].zerowidth().map(|marks| (col, marks.to_vec())))
            .filter(|(_, marks)| !marks.is_empty())
            .collect()
    }

    pub fn screen_text(&self, start: (usize, usize), end: (usize, usize)) -> String {
        let last = self.term.columns().saturating_sub(1);
        let point = |(row, col): (usize, usize)| Point::new(self.screen_line(row), Column(col.min(last)));
        self.term.bounds_to_string(point(start), point(end))
    }

    /// Grid point for viewport `row`/`col`, clamped to the screen.
    fn point(&self, row: usize, col: usize) -> Point {
        let rows = self.term.screen_lines().max(1);
        let cols = self.term.columns().max(1);
        let line = row.min(rows - 1) as i32 - self.display_offset() as i32;
        Point::new(Line(line), Column(col.min(cols - 1)))
    }

    /// Starts a selection at viewport `row`/`col`, replacing any other.
    pub fn start_selection(&mut self, kind: SelectionKind, row: usize, col: usize, side: Side) {
        let point = self.point(row, col);
        self.term.selection = Some(Selection::new(kind.into(), point, side));
        self.touch_all();
    }

    /// Moves the end of the selection to viewport `row`/`col`.
    pub fn update_selection(&mut self, row: usize, col: usize, side: Side) {
        let point = self.point(row, col);
        if let Some(selection) = self.term.selection.as_mut() {
            selection.update(point, side);
            self.touch_all();
        }
    }

    pub fn clear_selection(&mut self) {
        if self.term.selection.take().is_some() {
            self.touch_all();
        }
    }

    /// True when a non-empty selection exists.
    pub fn has_selection(&self) -> bool {
        self.term.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    /// The selected text, lines joined with `'\n'`; `None` without a selection.
    pub fn selection_text(&self) -> Option<String> {
        if !self.has_selection() {
            return None;
        }
        self.term.selection_to_string().filter(|text| !text.is_empty())
    }

    /// Finds `text` as typed (case-insensitive unless it has a capital), over
    /// the whole history. It starts next to the selection (the last match) or,
    /// without one, at the bottom of the view going `up` and at its top going
    /// down, and wraps around. A match is selected and scrolled into view;
    /// false when there is none.
    pub fn find(&mut self, text: &str, up: bool) -> bool {
        if text.is_empty() {
            return false;
        }
        let Ok(mut regex) = RegexSearch::new(&escape_regex(text)) else { return false };
        let last = self.term.selection.as_ref().and_then(|selection| selection.to_range(&self.term));
        let origin = match (last, up) {
            (Some(range), true) => range.start.sub(&self.term, Boundary::None, 1),
            (Some(range), false) => range.end.add(&self.term, Boundary::None, 1),
            (None, true) => {
                let bottom = self.term.screen_lines() as i32 - 1 - self.display_offset() as i32;
                Point::new(Line(bottom), self.term.last_column())
            }
            (None, false) => Point::new(Line(-(self.display_offset() as i32)), Column(0)),
        };
        let (direction, side) = if up { (Direction::Left, Side::Right) } else { (Direction::Right, Side::Left) };
        let Some(found) = self.term.search_next(&mut regex, origin, direction, side, None) else {
            return false;
        };
        let mut selection = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
        selection.update(*found.end(), Side::Right);
        self.term.selection = Some(selection);
        self.term.scroll_to_point(*found.start());
        self.touch_all();
        true
    }

    /// Takes every event queued since the last call.
    pub fn drain_events(&mut self) -> Vec<TermEvent> {
        std::mem::take(&mut self.events)
    }

    /// The underlying `alacritty_terminal` state, for rendering details not wrapped here.
    pub fn inner(&self) -> &Term<impl EventListener> {
        &self.term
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

fn default_color(index: usize) -> Rgb {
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
    Rgb { r, g, b }
}

/// What [`OscScanner`] found in an OSC sequence.
#[derive(Debug, PartialEq, Eq)]
enum OscHit {
    /// OSC 7: the working directory.
    Cwd(String),
    /// OSC 133, or Boo's `BOO_CMD` command reports: shell-integration marks.
    Marks(Vec<MarkKind>),
    /// Boo's `cmd_start`: the output starts; the command it reported.
    Start(String),
    /// OSC 7501: an agent status report.
    AgentStatus { state: String, app: Option<String>, message: Option<String> },
}

/// Finds the OSC sequences alacritty does not handle for us (OSC 7, OSC 133
/// and Boo's `BOO_CMD` titles) in a byte stream, across `feed` boundaries.
#[derive(Default)]
struct OscScanner {
    state: OscState,
    buf: Vec<u8>,
}

#[derive(Default, PartialEq, Eq)]
enum OscState {
    #[default]
    Ground,
    Esc,
    Osc,
    OscEsc,
}

const OSC_MAX: usize = 4096;

impl OscScanner {
    /// The sequences that end in `bytes`, with the offset just past each.
    fn scan(&mut self, bytes: &[u8]) -> Vec<(usize, OscHit)> {
        let mut found = Vec::new();
        for (i, &b) in bytes.iter().enumerate() {
            self.state = match (&self.state, b) {
                (OscState::Ground, 0x1b) => OscState::Esc,
                (OscState::Ground, 0x9d) => self.start(),
                (OscState::Ground, _) => OscState::Ground,
                (OscState::Esc, b']') => self.start(),
                (OscState::Esc, 0x1b) => OscState::Esc,
                (OscState::Esc, _) => OscState::Ground,
                (OscState::Osc, 0x07 | 0x9c) => self.finish(i + 1, &mut found),
                (OscState::Osc, 0x1b) => OscState::OscEsc,
                (OscState::Osc, _) => {
                    if self.buf.len() < OSC_MAX {
                        self.buf.push(b);
                    }
                    OscState::Osc
                }
                (OscState::OscEsc, b'\\') => self.finish(i + 1, &mut found),
                (OscState::OscEsc, b']') => self.start(),
                (OscState::OscEsc, _) => OscState::Ground,
            };
        }
        found
    }

    fn start(&mut self) -> OscState {
        self.buf.clear();
        OscState::Osc
    }

    fn finish(&mut self, end: usize, found: &mut Vec<(usize, OscHit)>) -> OscState {
        if let Some(hit) = osc_hit(&self.buf) {
            found.push((end, hit));
        }
        self.buf.clear();
        OscState::Ground
    }
}

fn osc_hit(payload: &[u8]) -> Option<OscHit> {
    if let Some(fields) = payload.strip_prefix(b"7501;") {
        return parse_agent_status(fields);
    }
    if let Some(url) = payload.strip_prefix(b"7;") {
        return parse_file_url(url).map(OscHit::Cwd);
    }
    if let Some(mark) = payload.strip_prefix(b"133;") {
        let mut fields = mark.split(|&b| b == b';');
        let kind = match fields.next()? {
            b"A" => MarkKind::Prompt,
            b"B" => MarkKind::Input,
            b"C" => MarkKind::Output,
            b"D" => MarkKind::End(fields.next().and_then(|code| std::str::from_utf8(code).ok()?.trim().parse().ok())),
            _ => return None,
        };
        return Some(OscHit::Marks(vec![kind]));
    }
    // Boo's own scripts send no OSC 133: `cmd_start` (preexec) is where the
    // output starts, `cmd_end` (precmd) where it ends and the next prompt starts.
    let report = payload.strip_prefix(b"2;").or_else(|| payload.strip_prefix(b"0;"))?;
    let report = report.strip_prefix(COMMAND_PREFIX.as_bytes())?;
    if let Some(command) = report.strip_prefix(b"cmd_start;") {
        Some(OscHit::Start(String::from_utf8_lossy(command).into_owned()))
    } else if let Some(code) = report.strip_prefix(b"cmd_end;") {
        let code = std::str::from_utf8(code).ok().and_then(|code| code.trim().parse().ok());
        Some(OscHit::Marks(vec![MarkKind::End(code), MarkKind::Prompt]))
    } else {
        None
    }
}

/// `state=blocked:app=x` (fields split by `:` or `;`) to a status; unknown keys
/// are ignored and a missing or empty `state` drops the report.
fn parse_agent_status(fields: &[u8]) -> Option<OscHit> {
    let text = String::from_utf8_lossy(fields);
    let (mut state, mut app, mut message) = (None, None, None);
    // `message=` may itself hold `:`; it takes the rest of the payload.
    let mut rest: &str = &text;
    while !rest.is_empty() {
        let (field, tail) = match rest.find([':', ';']) {
            Some(i) if !is_message_field(rest) => (&rest[..i], &rest[i + 1..]),
            _ => (rest, ""),
        };
        rest = tail;
        let Some((key, value)) = field.split_once('=') else { continue };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "state" => state = Some(value.to_ascii_lowercase()),
            "app" => app = Some(value.to_string()),
            "message" | "msg" => message = Some(value.to_string()),
            _ => {}
        }
    }
    Some(OscHit::AgentStatus { state: state?, app, message })
}

fn is_message_field(field: &str) -> bool {
    field.starts_with("message=") || field.starts_with("msg=")
}

/// `file://host/path` (or a bare path) to a decoded path; `/C:/x` becomes `C:/x`.
fn parse_file_url(url: &[u8]) -> Option<String> {
    let url = std::str::from_utf8(url).ok()?;
    let path = match url.strip_prefix("file://") {
        Some(rest) => &rest[rest.find('/')?..],
        None if url.starts_with('/') => url,
        None => return None,
    };
    let decoded = percent_decode(path)?;
    let bytes = decoded.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        return Some(decoded[1..].to_string());
    }
    Some(decoded)
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
        if let (b'%', Some(Ok(byte))) = (bytes[i], hex.map(|h| u8::from_str_radix(h, 16))) {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term() -> Terminal {
        Terminal::new(TermSize::new(20, 5), 100)
    }

    #[test]
    fn visible_text_joins_rows() {
        let mut t = term();
        t.feed(b"hello\r\nworld");
        assert_eq!(t.visible_text(), "hello\nworld");
        assert_eq!(t.cursor(), (1, 5));
    }

    #[test]
    fn title_from_osc_0_and_2() {
        let mut t = term();
        t.feed(b"\x1b]0;first\x07");
        assert_eq!(t.title().as_deref(), Some("first"));
        t.feed(b"\x1b]2;second\x1b\\");
        assert_eq!(t.title().as_deref(), Some("second"));
        let events = t.drain_events();
        assert!(
            matches!(events.as_slice(), [TermEvent::Title(Some(a)), TermEvent::Title(Some(b))] if a == "first" && b == "second")
        );
        assert!(t.drain_events().is_empty());
    }

    #[test]
    fn resize_rewraps_grid() {
        let mut t = term();
        t.feed(b"abc");
        t.resize(TermSize::new(40, 10));
        assert_eq!(t.size(), TermSize::new(40, 10));
        assert_eq!(t.inner().columns(), 40);
        assert_eq!(t.inner().screen_lines(), 10);
        assert_eq!(t.cells().count(), 400);
        assert_eq!(t.visible_text(), "abc");
    }

    #[test]
    fn cwd_from_osc_7_split_across_feeds() {
        let mut t = term();
        t.feed(b"\x1b]7;file://host/Users/me/My%20");
        assert_eq!(t.cwd(), None);
        t.feed(b"Dir\x07");
        assert_eq!(t.cwd().as_deref(), Some("/Users/me/My Dir"));
        assert!(t.drain_events().iter().any(|e| matches!(e, TermEvent::Cwd(c) if c == "/Users/me/My Dir")));
        assert_eq!(parse_file_url(b"file:///C:/x").as_deref(), Some("C:/x"));
    }

    #[test]
    fn agent_status_osc_7501() {
        let mut t = term();
        t.feed(b"\x1b]7501;state=blocked:app=my-agent\x1b\\");
        t.feed(b"\x1b]7501;state=working;app=x;msg=a:b\x07");
        t.feed(b"\x1b]7501;app=x\x07\x1b]7501;state=idle:foo=1\x07");
        let events = t.drain_events();
        let want = [("blocked", Some("my-agent"), None), ("working", Some("x"), Some("a:b")), ("idle", None, None)];
        assert_eq!(events.len(), want.len());
        for (event, (s, a, m)) in events.iter().zip(want) {
            match event {
                TermEvent::AgentStatus { state, app, message } => {
                    assert_eq!(state, s);
                    assert_eq!(app.as_deref(), a);
                    assert_eq!(message.as_deref(), m);
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn queries_become_pty_writes() {
        let mut t = term();
        t.feed(b"\x07\x1b[6n");
        let events = t.drain_events();
        assert!(matches!(events[0], TermEvent::Bell));
        assert!(matches!(&events[1], TermEvent::PtyWrite(s) if s == "\x1b[1;1R"));
    }

    fn row_text(t: &Terminal, row: usize) -> String {
        t.cells().filter(|c| c.row == row).map(|c| c.c).collect::<String>().trim_end().to_string()
    }

    #[test]
    fn scrolls_through_history() {
        let mut t = term();
        for i in 0..10 {
            t.feed(format!("line{i}\r\n").as_bytes());
        }
        // 5 rows: line6..line9 and the empty prompt row; 6 lines of history.
        assert_eq!(t.history_size(), 6);
        assert_eq!(row_text(&t, 0), "line6");
        t.scroll_lines(2);
        assert_eq!(t.display_offset(), 2);
        assert_eq!(row_text(&t, 0), "line4");
        // The live screen is unaffected.
        assert!(t.visible_text().starts_with("line6"));
        t.scroll_lines(100);
        assert_eq!(t.display_offset(), 6);
        assert_eq!(row_text(&t, 0), "line0");
        t.scroll_pages(-1);
        assert_eq!(t.display_offset(), 1);
        t.scroll_to_bottom();
        assert_eq!(t.display_offset(), 0);
        assert_eq!(row_text(&t, 0), "line6");
    }

    #[test]
    fn screen_rows_span_history_and_screen() {
        let mut t = term();
        for i in 0..10 {
            t.feed(format!("line{i}\r\n").as_bytes());
        }
        t.feed("ab\u{4e2d}c".as_bytes());
        assert_eq!(t.screen_rows(), 11);
        assert_eq!(t.viewport_top(), 6);
        assert_eq!(t.cursor_screen_point(), (10, 5));
        let row = |r: usize| t.screen_row(r).into_iter().collect::<String>();
        assert!(row(0).starts_with("line0 "));
        assert!(row(10).starts_with("ab\u{4e2d}\0c"));
        assert_eq!(t.screen_text((1, 0), (2, 19)), "line1\nline2");
        assert_eq!(t.screen_text((0, 2), (0, 3)), "ne");
        t.scroll_to_row(2);
        assert_eq!(t.viewport_top(), 2);
        assert_eq!(row_text(&t, 0), "line2");
        t.scroll_to_row(100);
        assert_eq!(t.display_offset(), 0);
    }

    #[test]
    fn simple_semantic_and_line_selection() {
        let mut t = term();
        t.feed(b"hello big world\r\nsecond");
        assert_eq!(t.selection_text(), None);
        t.start_selection(SelectionKind::Simple, 0, 6, Side::Left);
        assert!(!t.has_selection());
        t.update_selection(0, 8, Side::Right);
        assert_eq!(t.selection_text().as_deref(), Some("big"));
        let selected: Vec<usize> = t.cells().filter(|c| c.selected).map(|c| c.col).collect();
        assert_eq!(selected, vec![6, 7, 8]);

        t.start_selection(SelectionKind::Semantic, 0, 12, Side::Left);
        assert_eq!(t.selection_text().as_deref(), Some("world"));

        t.start_selection(SelectionKind::Lines, 1, 2, Side::Left);
        assert_eq!(t.selection_text().as_deref(), Some("second\n"));

        t.start_selection(SelectionKind::Simple, 0, 0, Side::Left);
        t.update_selection(1, 1, Side::Right);
        assert_eq!(t.selection_text().as_deref(), Some("hello big world\nse"));
        t.clear_selection();
        assert_eq!(t.selection_text(), None);
        assert!(t.cells().all(|c| !c.selected));
    }

    /// The grid line of the selected match (0 is the top of the screen).
    fn found_line(t: &Terminal) -> i32 {
        t.term.selection.as_ref().and_then(|s| s.to_range(&t.term)).map(|r| r.start.line.0).unwrap()
    }

    #[test]
    fn find_walks_matches_through_history_and_wraps() {
        let mut t = term();
        for i in 0..10 {
            t.feed(format!("item{i} a.b\r\n").as_bytes());
        }
        // The screen shows item6..item9 on lines 0..3; item0 is line -6.
        assert!(t.find("item9", true));
        assert_eq!(t.selection_text().as_deref(), Some("item9"));
        t.clear_selection();
        // Up from the bottom: the newest match first, then older ones.
        assert!(t.find("item", true));
        assert_eq!(found_line(&t), 3);
        assert!(t.find("item", true));
        assert_eq!(found_line(&t), 2);
        // item0 is in history: the view scrolls to it.
        for _ in 0..8 {
            assert!(t.find("item", true));
        }
        assert_eq!(found_line(&t), -6);
        assert!(t.display_offset() > 0);
        // Past the oldest it wraps to the newest; down goes back.
        assert!(t.find("item", true));
        assert_eq!(found_line(&t), 3);
        assert!(t.find("item", false));
        assert_eq!(found_line(&t), -6);
        // Literal text: dots are dots; a capital makes it case-sensitive.
        assert!(t.find("a.b", true));
        assert!(!t.find("a.c", true));
        assert!(!t.find("Item", true));
        assert!(!t.find("", true));
    }

    #[test]
    fn selection_in_scrolled_view_uses_history() {
        let mut t = term();
        for i in 0..10 {
            t.feed(format!("line{i}\r\n").as_bytes());
        }
        t.scroll_lines(6);
        t.start_selection(SelectionKind::Lines, 0, 0, Side::Left);
        assert_eq!(t.selection_text().as_deref(), Some("line0\n"));
    }

    #[test]
    fn combining_chars_ride_on_their_cell() {
        let mut t = term();
        t.feed("e\u{301}x".as_bytes());
        let cells: Vec<CellView> = t.cells().take(2).collect();
        assert_eq!(cells[0].c, 'e');
        assert_eq!(cells[0].zerowidth, vec!['\u{301}']);
        assert!(cells[1].zerowidth.is_empty());
        assert_eq!(t.visible_text(), "e\u{301}x");
    }

    #[test]
    fn title_reset() {
        let mut t = term();
        // Push the (unset) title, set one, pop: the title resets.
        t.feed(b"\x1b[22;0t\x1b]2;y\x07\x1b[23;0t");
        assert_eq!(t.title(), None);
        let events = t.drain_events();
        assert!(matches!(events.as_slice(), [TermEvent::Title(Some(y)), TermEvent::Title(None)] if y == "y"));
    }

    #[test]
    fn shell_integration_commands_are_not_titles() {
        let mut t = term();
        t.feed(b"\x1b]2;BOO_CMD:cmd_start;ls -la; echo\x07\x1b]2;BOO_CMD:cmd_end;2\x07\x1b]2;BOO_CMD:other;x\x07");
        assert_eq!(t.title(), None);
        let events = t.drain_events();
        assert!(matches!(
            events.as_slice(),
            [TermEvent::CommandStart(c), TermEvent::CommandEnd(Some(2))] if c == "ls -la; echo"
        ));
    }

    #[test]
    fn cells_carry_attributes() {
        let mut t = term();
        t.feed(b"\x1b[1;31mX");
        let cell = t.cells().next().unwrap();
        assert_eq!(cell.c, 'X');
        assert!(cell.flags.contains(Flags::BOLD));
        assert_eq!(cell.fg, Color::Named(NamedColor::Red));
    }

    #[test]
    fn osc_hits_cover_133_boo_cmd_and_cwd() {
        assert_eq!(osc_hit(b"133;A;cl=m"), Some(OscHit::Marks(vec![MarkKind::Prompt])));
        assert_eq!(osc_hit(b"133;B"), Some(OscHit::Marks(vec![MarkKind::Input])));
        assert_eq!(osc_hit(b"133;C"), Some(OscHit::Marks(vec![MarkKind::Output])));
        assert_eq!(osc_hit(b"133;D;2;aid=7"), Some(OscHit::Marks(vec![MarkKind::End(Some(2))])));
        assert_eq!(osc_hit(b"133;D"), Some(OscHit::Marks(vec![MarkKind::End(None)])));
        assert_eq!(osc_hit(b"133;Z"), None);
        assert_eq!(osc_hit(b"2;BOO_CMD:cmd_start;ls"), Some(OscHit::Start("ls".into())));
        assert_eq!(
            osc_hit(b"2;BOO_CMD:cmd_end;1"),
            Some(OscHit::Marks(vec![MarkKind::End(Some(1)), MarkKind::Prompt]))
        );
        assert_eq!(osc_hit(b"2;BOO_CMD:other;x"), None);
        assert_eq!(osc_hit(b"2;plain title"), None);
        assert_eq!(osc_hit(b"7;file://h/tmp"), Some(OscHit::Cwd("/tmp".into())));
    }

    /// One zsh round as Boo's own integration reports it.
    fn boo_round(t: &mut Terminal, command: &str, output: &str) {
        t.feed(format!("{command}\r\n\x1b]2;BOO_CMD:cmd_start;{command}\x07{output}").as_bytes());
        t.feed(b"\x1b]2;BOO_CMD:cmd_end;0\x07$ ");
    }

    #[test]
    fn last_output_from_boo_cmd_reports() {
        let mut t = term();
        t.feed(b"\x1b]2;BOO_CMD:cmd_end;0\x07$ ");
        assert_eq!(t.last_command_output(), None);
        boo_round(&mut t, "ls", "a\r\nb\r\n");
        assert_eq!(t.last_command_output().as_deref(), Some("a\nb"));
        // A command without output leaves the last output in place.
        boo_round(&mut t, "true", "");
        assert_eq!(t.last_command_output().as_deref(), Some("a\nb"));
        // Output without a final newline ends at the cursor.
        boo_round(&mut t, "printf x", "x");
        assert_eq!(t.last_command_output().as_deref(), Some("x"));
        assert_eq!(t.prompt_rows(), vec![0, 3, 4, 5]);
    }

    #[test]
    fn failed_blocks_from_boo_cmd_reports() {
        let mut t = term();
        t.feed(b"\x1b]2;BOO_CMD:cmd_end;0\x07$ ");
        boo_round(&mut t, "ls", "a\r\n");
        t.feed(b"make\r\n\x1b]2;BOO_CMD:cmd_start;make\x07error: x\r\nstop\r\n\x1b]2;BOO_CMD:cmd_end;2\x07$ ");
        // Rows: 0 "$ ls", 1 "a", 2 "$ make", 3 "error: x", 4 "stop", 5 "$ ".
        assert_eq!(t.failed_block_at(0), None);
        assert_eq!(t.failed_block_at(1), None);
        let block =
            FailedBlock { prompt_row: 2, command: "make".into(), output: "error: x\nstop".into(), exit_code: 2 };
        for row in 2..=4 {
            assert_eq!(t.failed_block_at(row).as_ref(), Some(&block), "row {row}");
        }
        // The next prompt is not part of the block.
        assert_eq!(t.failed_block_at(5), None);
        // Enter on an empty prompt reports the code again, with no command.
        t.feed(b"\r\n\x1b]2;BOO_CMD:cmd_end;2\x07$ ");
        assert_eq!(t.failed_block_at(5), None);
    }

    #[test]
    fn failed_blocks_from_osc_133() {
        let mut t = Terminal::new(TermSize::new(20, 10), 100);
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07false  x\r\n\x1b]133;C\x07no\r\n\x1b]133;D;1\x07");
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07true\r\n\x1b]133;C\x07\x1b]133;D;0\x07\x1b]133;A\x07$ ");
        let block = t.failed_block_at(1).unwrap();
        assert_eq!((block.prompt_row, block.command.as_str(), block.output.as_str()), (0, "false x", "no"));
        assert_eq!(block.exit_code, 1);
        assert_eq!(t.failed_block_at(2), None);
        // A running command has no code yet.
        t.feed(b"\x1b]133;B\x07sleep\r\n\x1b]133;C\x07");
        assert_eq!(t.failed_block_at(4), None);
    }
    #[test]
    fn last_output_from_osc_133_split_across_feeds() {
        let mut t = Terminal::new(TermSize::new(20, 10), 100);
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07echo hi\r\n\x1b]1");
        t.feed(b"33;C\x07hi\r\nthere\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ");
        assert_eq!(t.last_command_output().as_deref(), Some("hi\nthere"));
        assert_eq!(t.prompt_rows(), vec![0, 3]);
        // A running command (C without D) is not finished yet.
        t.feed(b"sleep\r\n\x1b]133;C\x07zzz");
        assert_eq!(t.last_command_output().as_deref(), Some("hi\nthere"));
    }

    #[test]
    fn prompts_scroll_into_view() {
        let mut t = term();
        for i in 0..4 {
            boo_round(&mut t, &format!("c{i}"), "1\r\n2\r\n3\r\n");
        }
        let prompts = t.prompt_rows();
        assert_eq!(prompts.len(), 4);
        let bottom = t.viewport_top();
        assert!(t.scroll_to_prompt(true));
        let first = t.viewport_top();
        assert!(first < bottom && prompts.contains(&first));
        assert!(t.scroll_to_prompt(true));
        assert!(t.viewport_top() < first);
        assert!(t.scroll_to_prompt(false));
        assert_eq!(t.viewport_top(), first);
        while t.scroll_to_prompt(false) {}
        assert_eq!(t.display_offset(), 0);
    }

    #[test]
    fn marks_follow_a_full_history() {
        let mut t = Terminal::new(TermSize::new(20, 5), 3);
        t.feed(b"\x1b]133;A\x07$ one\r\n1\r\n2\r\n3\r\n");
        assert_eq!((t.history_size(), t.prompt_rows()), (0, vec![0]));
        t.feed(b"4\r\n5\r\n");
        // Two lines scrolled into history; the prompt keeps its row.
        assert_eq!((t.history_size(), t.prompt_rows()), (2, vec![0]));
        assert_eq!(t.screen_row(0).iter().collect::<String>().trim_end(), "$ one");
        t.feed(b"6\r\n");
        assert_eq!((t.history_size(), t.prompt_rows()), (3, vec![0]));
        t.feed(b"7\r\n");
        // History is full: the prompt line scrolled out.
        assert!(t.prompt_rows().is_empty());
        t.feed(b"\x1b]133;A\x07$ two");
        assert_eq!(t.prompt_rows(), vec![7]);
        t.feed(b"\r\n9\r\n10\r\n");
        assert_eq!(t.prompt_rows(), vec![4]);
        assert_eq!(t.screen_row(4).iter().collect::<String>().trim_end(), "$ two");
    }

    /// Wrapped lines and `CSI S` scroll without line feeds; the marks still
    /// stay on their prompt once the history is full.
    #[test]
    fn marks_do_not_drift_on_wraps_in_a_full_history() {
        let mut t = Terminal::new(TermSize::new(10, 6), 5);
        for n in 0..12 {
            t.feed(format!("{n}\r\n").as_bytes());
        }
        assert_eq!(t.history_size(), 5);
        t.feed(b"\x1b]133;A\x07$ one\r\n");
        let text = |t: &Terminal, row: usize| t.screen_row(row).iter().collect::<String>().trim_end().to_string();
        let prompt = |t: &Terminal| t.prompt_rows().first().map(|&row| text(t, row));
        assert_eq!(prompt(&t), Some("$ one".into()));
        // 25 characters wrap over three rows with one line feed.
        t.feed(&[b'x'; 25]);
        t.feed(b"\r\n");
        assert_eq!(prompt(&t), Some("$ one".into()));
        // Scroll up two lines with no line feed at all.
        t.feed(b"\x1b[2S");
        assert_eq!(prompt(&t), Some("$ one".into()));
        // A large burst in one feed, all of it wrapping.
        t.feed(&[b'y'; 15]);
        assert_eq!(prompt(&t), Some("$ one".into()));
        t.feed(b"\r\n\x1b]133;A\x07$ two\r\n");
        assert_eq!(t.prompt_rows().iter().map(|&row| text(&t, row)).collect::<Vec<_>>(), ["$ one", "$ two"]);
        // 30 wrapped rows in one feed push both prompts out of the 11 rows kept.
        t.feed(&[b'z'; 300]);
        assert!(t.prompt_rows().is_empty());
        t.feed(b"\r\n\x1b]133;A\x07$ three");
        assert_eq!(prompt(&t), Some("$ three".into()));
    }

    #[test]
    fn clear_scrollback_keeps_the_prompt_on_top() {
        let mut t = term();
        t.feed(b"\x1b]2;BOO_CMD:cmd_end;0\x07$ ");
        for i in 0..5 {
            boo_round(&mut t, &format!("c{i}"), "out\r\n");
        }
        assert!(t.history_size() > 0);
        t.feed(b"partial");
        assert!(t.clear_scrollback());
        assert_eq!(t.history_size(), 0);
        assert_eq!(t.visible_text(), "$ partial");
        assert_eq!(t.cursor(), (0, 9));
        assert_eq!(t.prompt_rows(), vec![0]);
        assert_eq!(t.last_command_output(), None);
        // Output after the clear lands below the prompt.
        t.feed(b"\r\nnext");
        assert_eq!(t.visible_text(), "$ partial\nnext");
    }

    #[test]
    fn clear_scrollback_without_marks_keeps_the_cursor_line() {
        let mut t = term();
        t.feed(b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n> x");
        assert!(t.clear_scrollback());
        assert_eq!(t.visible_text(), "> x");
        assert_eq!(t.cursor(), (0, 3));
        t.feed(b"\x1b[?1049h");
        assert!(!t.clear_scrollback());
    }

    #[test]
    fn osc_8_hyperlinks_ride_on_cells() {
        let mut t = term();
        t.feed(b"\x1b]8;;https://x.y/\x1b\\link\x1b]8;;\x1b\\ no");
        assert_eq!(t.hyperlink_at(0, 0).as_deref(), Some("https://x.y/"));
        assert_eq!(t.hyperlink_at(0, 3).as_deref(), Some("https://x.y/"));
        assert_eq!(t.hyperlink_at(0, 5), None);
        assert_eq!(t.hyperlink_at(9, 0), None);
        assert_eq!(t.hyperlink_runs(0, 1), vec![(0, 0, 4)]);
        assert!(t.hyperlink_runs(0, 6).is_empty());
    }
}
