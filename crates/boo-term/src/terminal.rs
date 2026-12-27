//! Terminal emulation: feed bytes, read the grid, drain events.
//!
//! The emulator behind the grid is picked at build time: `alacritty_terminal`
//! (the `alacritty` feature, which wins when both are on) or libghostty-vt
//! (the `ghostty` feature, the default). Both offer the same `Grid`; marks,
//! the prompt editing and the events Boo maps live here, shared.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub use crate::style::{Color, CursorShape, CursorStyle, Flags, Modes, Rgb, Side};

use crate::program_status::{ProgramStatus, ProgramStatusStore, QUERY_REPLY};
use crate::TermSize;

pub use key::{KeyMods, TermKey};
use osc::{OscHit, OscScanner};
pub use prompt_edit::PromptEdit;

#[cfg(not(any(feature = "alacritty", feature = "ghostty")))]
compile_error!("boo-term needs a terminal core: enable the `alacritty` or the `ghostty` feature");

#[cfg(all(feature = "alacritty", not(ghostty_core)))]
mod alacritty;
#[cfg(all(feature = "alacritty", not(ghostty_core)))]
use alacritty::Grid;
#[cfg(ghostty_core)]
mod ghostty;
#[cfg(ghostty_core)]
use ghostty::Grid;

mod key;
mod marks;
mod osc;
mod prompt_edit;
mod select;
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
/// The event for an OSC 52 read of `selector`: its reply carries the text in
/// base64 and ends with `terminator`.
fn clipboard_load(selector: char, terminator: &'static str) -> TermEvent {
    use base64::Engine as _;
    let target = if matches!(selector, 'p' | 's') { Clipboard::Selection } else { Clipboard::Clipboard };
    TermEvent::ClipboardLoad(
        target,
        Arc::new(move |text: &str| {
            let encoded = base64::engine::general_purpose::STANDARD.encode(text);
            format!("\x1b]52;{selector};{encoded}{terminator}")
        }),
    )
}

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

/// One screen row's text, as selection, search and prompt editing read it.
#[derive(Clone, Debug, Default)]
struct RowText {
    /// One char per cell; [`WIDE_SPACER`] for the spacer after a wide
    /// character and for the one a wrapped wide character leaves at the end.
    chars: Vec<char>,
    /// The combining marks of the cells that carry any, by column.
    marks: Vec<(usize, Vec<char>)>,
    /// The row goes on in the next one (soft wrap).
    wraps: bool,
    /// The last cell is the spacer of a wide character wrapped to the next row.
    head: bool,
}

impl RowText {
    fn clear(&mut self) {
        self.chars.clear();
        self.marks.clear();
        self.wraps = false;
        self.head = false;
    }

    fn marks_at(&self, col: usize) -> &[char] {
        self.marks.iter().find(|(c, _)| *c == col).map_or(&[], |(_, marks)| marks)
    }
}

/// What changed in the viewport since a grid was last asked.
enum Damage {
    Full,
    /// These viewport rows.
    Rows(Vec<usize>),
}

/// Where [`Terminal::generation`] values and terminal ids come from: shared
/// by every terminal, so a value never repeats, even across terminals.
static GENERATIONS: AtomicU64 = AtomicU64::new(1);

fn next_generation() -> u64 {
    GENERATIONS.fetch_add(1, Ordering::Relaxed)
}

/// How far [`Terminal::row_generations`] is behind the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Stale {
    /// Not at all.
    No,
    /// By the rows the grid recorded as damaged.
    Damaged,
    /// By every row.
    All,
}

/// A terminal emulator: screen, scrollback, title, cwd and pending events.
pub struct Terminal {
    grid: Grid,
    /// Unique among the terminals of this process.
    id: u64,
    /// Bumped whenever what the view shows may have changed.
    generation: u64,
    /// Per viewport row, the [`Terminal::generation`] it last changed in.
    /// Behind the grid while `stale` says so.
    row_generations: Vec<u64>,
    /// What changed since the rows were last read off the grid.
    stale: Stale,
    osc: OscScanner,
    events: Vec<TermEvent>,
    /// OSC 7501 records.
    program_status: ProgramStatusStore,
    /// History lines kept at most.
    scrollback: usize,
    title: Option<String>,
    cwd: Option<String>,
    /// Lines gone from the top of the primary screen's history (scrolled
    /// out of a full history, or cleared): screen row `r` is absolute line
    /// `dropped + r`, which does not change as output scrolls.
    dropped: u64,
    /// Shell-integration marks, oldest first.
    marks: Vec<Mark>,
    /// The commands Boo's shell integration reported (`cmd_start`), by the
    /// absolute line of their output mark, oldest first.
    commands: Vec<(u64, String)>,
    selection: Option<select::Selection>,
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

/// A command whose output runs past the top of the view, as
/// [`Terminal::command_above`] finds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandAbove {
    /// The screen row its prompt starts on.
    pub prompt_row: usize,
    pub command: String,
    /// `None` while it runs, or when the shell did not say.
    pub exit_code: Option<i32>,
    pub running: bool,
}

/// Marks kept at most; the oldest go first.
const MARKS_MAX: usize = 10_000;

impl Terminal {
    /// `scrollback` is the number of history lines kept above the screen.
    pub fn new(size: TermSize, scrollback: usize) -> Self {
        let grid = Grid::new(size, scrollback);
        let generation = next_generation();
        Terminal {
            row_generations: vec![generation; grid.rows()],
            stale: Stale::All,
            grid,
            id: next_generation(),
            generation,
            osc: OscScanner::default(),
            events: Vec::new(),
            program_status: ProgramStatusStore::default(),
            scrollback,
            title: None,
            cwd: None,
            dropped: 0,
            marks: Vec::new(),
            commands: Vec::new(),
            selection: None,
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
                // Alacritty answers OSC 52 reads itself. Ghostty only answers
                // them synchronously, so its core leaves them to the host,
                // which asks the user before it writes the reply.
                OscHit::ClipboardQuery(selector, terminator) => {
                    if cfg!(ghostty_core) {
                        self.events.push(clipboard_load(selector, terminator));
                    }
                }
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
        self.touch();
    }

    fn alt_screen(&self) -> bool {
        self.grid.alt_screen()
    }

    /// Parses `bytes` and keeps [`Terminal::dropped`] up to date.
    ///
    /// The bytes go in pieces small enough that the bottom screen row cannot
    /// scroll out of a full history within one: each scrolled line takes at
    /// least one byte (a line feed or a wrapping character), so that row is
    /// still in the grid afterwards and tells exactly how far lines moved.
    fn advance(&mut self, bytes: &[u8]) {
        let mut gone = 0;
        let mut rest = bytes;
        while !rest.is_empty() {
            let limit = (self.grid.history() + self.grid.rows()).saturating_sub(1).max(1);
            let (piece, tail) = rest.split_at(rest.len().min(limit));
            gone += self.advance_piece(piece);
            rest = tail;
        }
        if gone > 0 {
            self.dropped += gone;
            self.prune_marks();
        }
    }

    /// Parses one piece; returns the lines gone from the top of the history.
    fn advance_piece(&mut self, bytes: &[u8]) -> u64 {
        let alt_before = self.alt_screen();
        let history_before = self.grid.history();
        let line_before = self.grid.cursor().0;
        let moved = self.grid.advance_piece(bytes, !alt_before);
        let alt = self.alt_screen();
        if alt != alt_before {
            // The selection's lines belong to the screen just left.
            self.selection = None;
        }
        if alt_before || alt {
            return 0;
        }
        let history = self.grid.history();
        if let Some(moved) = moved {
            moved
        } else if history < history_before {
            // Cleared (CSI 3 J): the lines above went away.
            (history_before - history) as u64
        } else if history >= self.scrollback {
            // A full history drops a line for each one scrolled in. Without
            // the bottom row to tell, estimate from the line feeds the cursor
            // did not move down for (wrapped lines are missed).
            let feeds = bytes.iter().filter(|&&b| matches!(b, b'\n' | 0x0b | 0x0c)).count() as i64;
            let scrolled = (line_before as i64 + feeds - self.grid.cursor().0 as i64).max(0);
            (scrolled - (history - history_before) as i64).max(0) as u64
        } else {
            0
        }
    }

    pub fn resize(&mut self, size: TermSize) {
        if size.cols != self.size().cols {
            // Rows rewrap: the selection's lines no longer hold its text.
            self.selection = None;
        }
        // Marks hold absolute lines, which a reflow moves; anchor them on the
        // cursor, which the grid carries along.
        let places = (size.cols != self.size().cols && !self.alt_screen()).then(|| self.mark_places());
        self.grid.resize(size);
        if let Some(places) = places {
            self.remap_marks(places);
        }
        self.touch_all();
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
    pub fn row_generations(&mut self) -> &[u64] {
        self.sync_damage();
        &self.row_generations
    }

    /// What the view shows may have changed. Only notes it: copying the
    /// changed rows off the grid costs far more than parsing the output, so
    /// that waits until someone draws them.
    fn touch(&mut self) {
        self.generation = next_generation();
        self.stale = self.stale.max(Stale::Damaged);
    }

    /// Every row changed: the selection moved, which damage does not track,
    /// or the grid has a new size.
    fn touch_all(&mut self) {
        self.touch();
        self.stale = Stale::All;
    }

    /// Moves what the grid recorded as damaged since the last call into
    /// [`Terminal::row_generations`].
    fn sync_damage(&mut self) {
        let stale = std::mem::replace(&mut self.stale, Stale::No);
        if stale == Stale::No {
            return;
        }
        let generation = self.generation;
        self.row_generations.resize(self.grid.rows(), generation);
        match self.grid.take_damage() {
            _ if stale == Stale::All => self.row_generations.fill(generation),
            Damage::Full => self.row_generations.fill(generation),
            Damage::Rows(rows) => {
                for row in rows {
                    if let Some(row) = self.row_generations.get_mut(row) {
                        *row = generation;
                    }
                }
            }
        }
    }

    pub fn size(&self) -> TermSize {
        self.grid.size()
    }

    /// Cell size in pixels, used to answer text-area size queries (CSI 14 t).
    pub fn set_cell_size(&mut self, width: u16, height: u16) {
        self.grid.set_cell_size(width, height);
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
        let (row, col) = self.grid.cursor();
        (row + self.grid.display_offset(), col)
    }

    /// Takes every event queued since the last call.
    pub fn drain_events(&mut self) -> Vec<TermEvent> {
        std::mem::take(&mut self.events)
    }

    /// The bytes for pressing `key` with `mods`, encoded by the core from
    /// the program's keyboard modes (Kitty flags, modifyOtherKeys), or
    /// `None` when the core leaves the key to the frontend's own encoder.
    pub fn encode_key(&mut self, key: TermKey, mods: KeyMods) -> Option<Vec<u8>> {
        self.grid.encode_key(key, mods)
    }

    /// The modes the program set that a frontend acts on.
    pub fn modes(&self) -> Modes {
        self.grid.modes()
    }

    /// The cursor the program picked (DECSCUSR); `None` when it picked none.
    pub fn cursor_style(&mut self) -> Option<CursorStyle> {
        self.sync_damage();
        self.grid.cursor_style()
    }

    /// The color the program set for color table entry `index` (OSC 4, or
    /// OSC 10/11/12 for the [`crate::style::slot`] entries); `None` when unset.
    pub fn color_override(&self, index: usize) -> Option<Rgb> {
        self.grid.color_override(index)
    }

    fn collect_events(&mut self) {
        for event in self.grid.take_events() {
            let mapped = match event {
                // The shell integration reports commands as titles; they never reach the title bar.
                TermEvent::Title(Some(title)) if title.starts_with(COMMAND_PREFIX) => {
                    match command_event(&title[COMMAND_PREFIX.len()..]) {
                        Some(event) => event,
                        None => continue,
                    }
                }
                TermEvent::Title(title) => {
                    self.title = title.clone();
                    TermEvent::Title(title)
                }
                event => event,
            };
            self.events.push(mapped);
        }
    }
}
