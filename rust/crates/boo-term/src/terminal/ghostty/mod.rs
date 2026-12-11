//! The grid over libghostty-vt (Ghostty's terminal core, built from
//! `Vendor/ghostty` by `build.rs`).
//!
//! Ghostty parses and keeps the screen; selection, search and the view's
//! scroll position live here in Rust, so they behave as the alacritty
//! backend's do.
//!
//! Ghostty drops history a whole page at a time, so it keeps more lines than
//! asked for. The rows past the `scrollback` limit stay hidden: screen row
//! `r` here is Ghostty's screen row `hidden() + r`.
//!
//! The viewport is drawn from a render state: [`Grid::take_damage`] moves
//! Ghostty's viewport onto the view's, updates the render state, reads only
//! the rows it reports dirty into [`Grid::frame`] and returns them as the
//! damage. Rows outside that frame (history text, selection, search) are read
//! through grid refs, one cell at a time, copied with another column
//! (`GridRef::x`): Ghostty's refs are opaque in C, but a row's cells share
//! one page node.
//!
//! Known gap: OSC 52 reads are not answered (Boo answers them on neither
//! core).

mod ffi;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;

use super::view::push_runs;
use super::{CellView, Clipboard, Damage, SelectionKind, TermEvent, WIDE_SPACER};
use crate::style::{slot, Color, CursorShape, CursorStyle, Flags, Modes, Rgb, Side};
use crate::TermSize;

/// A screen point: screen row and column, ordered row first.
type At = (usize, usize);

/// What the callbacks fill while Ghostty parses; boxed, so its address is
/// stable as the userdata pointer.
struct Shared {
    events: Vec<TermEvent>,
    size: TermSize,
    cell_px: (u16, u16),
}

/// A selection end: absolute line (see [`Grid::dropped`]), column and side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Anchor {
    line: u64,
    col: usize,
    side: Side,
}

impl Anchor {
    fn pos(&self) -> (u64, usize) {
        (self.line, self.col)
    }
}

#[derive(Clone, Copy, Debug)]
struct Selection {
    kind: SelectionKind,
    start: Anchor,
    end: Anchor,
}

/// A selection as screen points, both ends included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Range {
    start: At,
    end: At,
    block: bool,
}

impl Range {
    fn contains(&self, (row, col): At) -> bool {
        if self.block {
            (self.start.0..=self.end.0).contains(&row) && (self.start.1..=self.end.1).contains(&col)
        } else {
            self.start <= (row, col) && (row, col) <= self.end
        }
    }
}

/// One cell's text: its base char, width kind and combining marks.
struct Glyph {
    c: char,
    wide: i32,
    marks: Vec<char>,
}

impl Glyph {
    fn spacer(&self) -> bool {
        matches!(self.wide, ffi::WIDE_SPACER_TAIL | ffi::WIDE_SPACER_HEAD)
    }
}

/// Chars a double click stops at, as alacritty's default.
const SEMANTIC_ESCAPES: &str = ",│`|:\"' ()[]{}<>\t";

pub(super) struct Grid {
    t: ffi::Terminal,
    render: ffi::RenderState,
    /// Reused handles for reading the render state's rows and their cells.
    row_iter: ffi::RowIterator,
    row_cells: ffi::RowCells,
    /// The viewport rows as of the last [`Grid::take_damage`], selection
    /// left out.
    frame: Vec<Vec<CellView>>,
    /// The screen row of the frame's top; `None` while the grid has changed
    /// since the frame was read, or the frame could not follow the view.
    frame_top: Option<usize>,
    cursor_style: Option<CursorStyle>,
    shared: Box<Shared>,
    /// History lines kept at most.
    scrollback: usize,
    /// Lines the view is scrolled up into history.
    offset: usize,
    /// Lines gone from the top of the visible history, as the terminal counts them.
    dropped: u64,
    selection: Option<Selection>,
    /// The colors OSC 4/10/11/12 set, by color table slot; read on first
    /// use after bytes came in.
    overrides: RefCell<Option<Box<[Option<Rgb>]>>>,
}

// The terminal is owned by this grid alone; Ghostty keeps no thread state.
unsafe impl Send for Grid {}

impl Drop for Grid {
    fn drop(&mut self) {
        unsafe {
            ffi::ghostty_render_state_row_cells_free(self.row_cells);
            ffi::ghostty_render_state_row_iterator_free(self.row_iter);
            ffi::ghostty_render_state_free(self.render);
            ffi::ghostty_terminal_free(self.t);
        }
    }
}

unsafe fn shared<'a>(userdata: *mut c_void) -> &'a mut Shared {
    &mut *(userdata as *mut Shared)
}

unsafe extern "C" fn on_write_pty(_t: ffi::Terminal, userdata: *mut c_void, data: *const u8, len: usize) {
    if data.is_null() || len == 0 {
        return;
    }
    let text = String::from_utf8_lossy(std::slice::from_raw_parts(data, len)).into_owned();
    shared(userdata).events.push(TermEvent::PtyWrite(text));
}

unsafe extern "C" fn on_bell(_t: ffi::Terminal, userdata: *mut c_void) {
    shared(userdata).events.push(TermEvent::Bell);
}

unsafe extern "C" fn on_title(t: ffi::Terminal, userdata: *mut c_void) {
    let mut title = ffi::GString { ptr: std::ptr::null(), len: 0 };
    let title = if ffi::ghostty_terminal_get(t, ffi::DATA_TITLE, &mut title as *mut _ as *mut c_void) == ffi::SUCCESS {
        title.to_string_lossy()
    } else {
        String::new()
    };
    let title = (!title.is_empty()).then_some(title);
    shared(userdata).events.push(TermEvent::Title(title));
}

unsafe extern "C" fn on_size(_t: ffi::Terminal, userdata: *mut c_void, out: *mut ffi::SizeReport) -> bool {
    let shared = shared(userdata);
    if out.is_null() {
        return false;
    }
    *out = ffi::SizeReport {
        rows: shared.size.rows,
        columns: shared.size.cols,
        cell_width: u32::from(shared.cell_px.0),
        cell_height: u32::from(shared.cell_px.1),
    };
    true
}

unsafe extern "C" fn on_clipboard_write(_t: ffi::Terminal, userdata: *mut c_void, request: *const ffi::ClipboardWrite) {
    let Some(req) = request.as_ref() else { return };
    let contents: &[ffi::ClipboardContent] = if req.contents.is_null() || req.contents_len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(req.contents, req.contents_len)
    };
    let text = contents
        .iter()
        .find(|c| c.mime.to_string_lossy().starts_with("text/plain"))
        .or(contents.first())
        .map(|c| c.data.to_string_lossy())
        .unwrap_or_default();
    let target = if req.location == ffi::CLIPBOARD_STANDARD { Clipboard::Clipboard } else { Clipboard::Selection };
    shared(userdata).events.push(TermEvent::ClipboardStore(target, text));
    if let Some(reply) = req.reply {
        let answer = ffi::ClipboardWriteReply {
            size: std::mem::size_of::<ffi::ClipboardWriteReply>(),
            result: ffi::CLIPBOARD_WRITE_SUCCESS,
            remember: false,
        };
        reply(request, &answer);
    }
}

impl Grid {
    pub(super) fn new(size: TermSize, scrollback: usize) -> Self {
        let cols = size.cols.max(1);
        let rows = size.rows.max(1);
        let mut t: ffi::Terminal = std::ptr::null_mut();
        let mut render: ffi::RenderState = std::ptr::null_mut();
        let mut row_iter: ffi::RowIterator = std::ptr::null_mut();
        let mut row_cells: ffi::RowCells = std::ptr::null_mut();
        let shared = Box::new(Shared { events: Vec::new(), size, cell_px: (0, 0) });
        unsafe {
            let result = ffi::ghostty_terminal_new(std::ptr::null(), &mut t, cols, rows);
            assert!(result == ffi::SUCCESS && !t.is_null(), "ghostty_terminal_new failed: {result}");
            let result = ffi::ghostty_render_state_new(std::ptr::null(), &mut render);
            assert!(result == ffi::SUCCESS && !render.is_null(), "ghostty_render_state_new failed: {result}");
            let result = ffi::ghostty_render_state_row_iterator_new(std::ptr::null(), &mut row_iter);
            assert!(result == ffi::SUCCESS && !row_iter.is_null(), "row iterator failed: {result}");
            let result = ffi::ghostty_render_state_row_cells_new(std::ptr::null(), &mut row_cells);
            assert!(result == ffi::SUCCESS && !row_cells.is_null(), "row cells failed: {result}");
            let set = |option: i32, value: *const c_void| ffi::ghostty_terminal_set(t, option, value);
            set(ffi::OPT_USERDATA, &*shared as *const Shared as *const c_void);
            set(ffi::OPT_WRITE_PTY, on_write_pty as ffi::WritePtyFn as *const c_void);
            set(ffi::OPT_BELL, on_bell as ffi::BellFn as *const c_void);
            set(ffi::OPT_TITLE_CHANGED, on_title as ffi::TitleChangedFn as *const c_void);
            set(ffi::OPT_SIZE, on_size as ffi::SizeFn as *const c_void);
            set(ffi::OPT_CLIPBOARD_WRITE, on_clipboard_write as ffi::ClipboardWriteFn as *const c_void);
            let lines = scrollback;
            set(ffi::OPT_SCROLLBACK_MAX_LINES, &lines as *const usize as *const c_void);
            let bytes = usize::MAX;
            set(ffi::OPT_SCROLLBACK_MAX_BYTES, &bytes as *const usize as *const c_void);
            // Grapheme clustering (mode 2027) on, like the Ghostty app: emoji
            // sequences and flags take one cell pair instead of one per code point.
            let clusters = ffi::ModeConfig { mode: 2027, value: true };
            set(ffi::OPT_MODE_DEFAULT, &clusters as *const ffi::ModeConfig as *const c_void);
        }
        Grid {
            t,
            render,
            row_iter,
            row_cells,
            frame: Vec::new(),
            frame_top: None,
            cursor_style: None,
            shared,
            scrollback,
            offset: 0,
            dropped: 0,
            selection: None,
            overrides: RefCell::default(),
        }
    }

    /// # Safety
    /// `data` must name a value of type `T` (see [`ffi`]).
    unsafe fn get<T: Copy>(&self, data: i32, init: T) -> Option<T> {
        let mut value = init;
        (ffi::ghostty_terminal_get(self.t, data, &mut value as *mut T as *mut c_void) == ffi::SUCCESS).then_some(value)
    }

    fn mode_set(&self, value: u16) -> bool {
        let config = ffi::ModeConfig { mode: value, value: false };
        unsafe { self.get(ffi::DATA_MODE, config) }.is_some_and(|c| c.value)
    }

    /// History rows Ghostty holds, hidden ones included.
    fn real_history(&self) -> usize {
        unsafe { self.get(ffi::DATA_SCROLLBACK_ROWS, 0usize) }.unwrap_or(0)
    }

    /// History rows past the `scrollback` limit, not shown.
    fn hidden(&self) -> usize {
        self.real_history().saturating_sub(self.scrollback)
    }

    pub(super) fn cols(&self) -> usize {
        unsafe { self.get(ffi::DATA_COLS, 0u16) }.map_or(1, usize::from).max(1)
    }

    pub(super) fn rows(&self) -> usize {
        unsafe { self.get(ffi::DATA_ROWS, 0u16) }.map_or(1, usize::from).max(1)
    }

    pub(super) fn history(&self) -> usize {
        self.real_history().min(self.scrollback)
    }

    pub(super) fn display_offset(&self) -> usize {
        self.offset.min(self.history())
    }

    pub(super) fn alt_screen(&self) -> bool {
        let screen = unsafe { self.get(ffi::DATA_ACTIVE_SCREEN, 0i32) };
        screen == Some(ffi::SCREEN_ALTERNATE)
    }

    /// The cursor in the active area as `(row, col)`.
    pub(super) fn cursor(&self) -> (usize, usize) {
        let row = unsafe { self.get(ffi::DATA_CURSOR_Y, 0u16) }.unwrap_or(0);
        let col = unsafe { self.get(ffi::DATA_CURSOR_X, 0u16) }.unwrap_or(0);
        (usize::from(row), usize::from(col))
    }

    pub(super) fn modes(&self) -> Modes {
        Modes {
            show_cursor: self.mode_set(25),
            app_cursor: self.mode_set(1),
            alt_screen: self.alt_screen(),
            alternate_scroll: self.mode_set(1007),
            bracketed_paste: self.mode_set(2004),
            mouse_click: self.mode_set(1000),
            mouse_drag: self.mode_set(1002),
            mouse_motion: self.mode_set(1003),
            sgr_mouse: self.mode_set(1006),
            utf8_mouse: self.mode_set(1005),
        }
    }

    pub(super) fn cursor_style(&self) -> Option<CursorStyle> {
        self.cursor_style
    }

    /// The cursor style of the render state's last update.
    fn read_cursor_style(&self) -> Option<CursorStyle> {
        let (mut style, mut blinking) = (ffi::CURSOR_BLOCK, false);
        unsafe {
            ffi::ghostty_render_state_get(
                self.render,
                ffi::RENDER_CURSOR_VISUAL_STYLE,
                &mut style as *mut i32 as *mut c_void,
            );
            ffi::ghostty_render_state_get(
                self.render,
                ffi::RENDER_CURSOR_BLINKING,
                &mut blinking as *mut bool as *mut c_void,
            );
        }
        if style == ffi::CURSOR_BLOCK && !blinking {
            return None;
        }
        let shape = match style {
            ffi::CURSOR_BAR => CursorShape::Beam,
            ffi::CURSOR_UNDERLINE => CursorShape::Underline,
            ffi::CURSOR_BLOCK_HOLLOW => CursorShape::HollowBlock,
            _ => CursorShape::Block,
        };
        Some(CursorStyle { shape, blinking })
    }

    pub(super) fn color_override(&self, index: usize) -> Option<Rgb> {
        let mut overrides = self.overrides.borrow_mut();
        overrides.get_or_insert_with(|| self.read_overrides()).get(index).copied().flatten()
    }

    /// Every color table slot set apart from its default. The paint asks for
    /// each slot, and one palette read costs as much as one slot.
    fn read_overrides(&self) -> Box<[Option<Rgb>]> {
        let changed = |set: Option<ffi::ColorRgb>, default| set.filter(|&set| Some(set) != default).map(rgb);
        let blank = [ffi::ColorRgb::default(); 256];
        let palette = unsafe { self.get(ffi::DATA_COLOR_PALETTE, blank) };
        let defaults = unsafe { self.get(ffi::DATA_COLOR_PALETTE_DEFAULT, blank) };
        let mut overrides: Vec<_> =
            (0..slot::FOREGROUND).map(|i| changed(palette.map(|p| p[i]), defaults.map(|p| p[i]))).collect();
        // In slot order: FOREGROUND, BACKGROUND, CURSOR.
        for (set, default) in [
            (ffi::DATA_COLOR_FOREGROUND, ffi::DATA_COLOR_FOREGROUND_DEFAULT),
            (ffi::DATA_COLOR_BACKGROUND, ffi::DATA_COLOR_BACKGROUND_DEFAULT),
            (ffi::DATA_COLOR_CURSOR, ffi::DATA_COLOR_CURSOR_DEFAULT),
        ] {
            let get = |data| unsafe { self.get(data, ffi::ColorRgb::default()) };
            overrides.push(changed(get(set), get(default)));
        }
        debug_assert_eq!(overrides.len(), slot::CURSOR + 1);
        overrides.into()
    }

    pub(super) fn resize(&mut self, size: TermSize) {
        self.shared.size = size;
        self.frame_top = None;
        let (w, h) = self.shared.cell_px;
        unsafe {
            ffi::ghostty_terminal_resize(self.t, size.cols.max(1), size.rows.max(1), u32::from(w), u32::from(h));
        }
    }

    pub(super) fn set_cell_size(&mut self, width: u16, height: u16) {
        self.shared.cell_px = (width, height);
    }

    pub(super) fn take_events(&mut self) -> Vec<TermEvent> {
        std::mem::take(&mut self.shared.events)
    }

    /// The viewport rows changed since the last call, read into the frame.
    pub(super) fn take_damage(&mut self) -> Damage {
        let rows = self.rows();
        let top = self.view_top();
        let follows = self.sync_viewport(top);
        if unsafe { ffi::ghostty_render_state_update(self.render, self.t) } != ffi::SUCCESS {
            self.frame_top = None;
            return Damage::Full;
        }
        self.cursor_style = self.read_cursor_style();
        if self.frame.len() != rows {
            self.frame = vec![Vec::new(); rows];
            let full = ffi::RENDER_DIRTY_FULL;
            unsafe {
                ffi::ghostty_render_state_set(self.render, ffi::RENDER_OPT_DIRTY, &full as *const i32 as *const c_void)
            };
        }
        let mut dirty = ffi::RENDER_DIRTY_FULL;
        unsafe { ffi::ghostty_render_state_get(self.render, ffi::RENDER_DIRTY, &mut dirty as *mut i32 as *mut c_void) };
        let changed = self.read_frame();
        unsafe { ffi::ghostty_render_state_clean(self.render) };
        self.frame_top = follows.then_some(top);
        if dirty == ffi::RENDER_DIRTY_FULL || !follows {
            Damage::Full
        } else {
            Damage::Rows(changed)
        }
    }

    /// Scrolls Ghostty's viewport so its top is screen row `top`; false when
    /// it cannot get there.
    fn sync_viewport(&mut self, top: usize) -> bool {
        let target = (self.hidden() + top) as i64;
        let offset = || unsafe { self.get(ffi::DATA_SCROLLBAR, ffi::Scrollbar::default()) }.map(|s| s.offset as i64);
        let Some(now) = offset() else { return false };
        if now != target {
            let scroll = ffi::ScrollViewport::new(ffi::SCROLL_DELTA, (target - now) as isize);
            unsafe { ffi::ghostty_terminal_scroll_viewport(self.t, scroll) };
        }
        offset() == Some(target)
    }

    /// Reads the rows the render state reports dirty into the frame;
    /// returns their viewport rows.
    fn read_frame(&mut self) -> Vec<usize> {
        let mut changed = Vec::new();
        let mut it = self.row_iter;
        let got = unsafe {
            ffi::ghostty_render_state_get(self.render, ffi::RENDER_ROW_ITERATOR, &mut it as *mut _ as *mut c_void)
        };
        if got != ffi::SUCCESS {
            return changed;
        }
        let mut y = 0u16;
        while unsafe { ffi::ghostty_render_state_row_iterator_next_dirty(it, &mut y) } {
            let row = usize::from(y);
            if row >= self.frame.len() {
                break;
            }
            // The raw cells in one call, decoded here; the row cells handle
            // is selected only for a cell's style or graphemes.
            let mut cells = self.row_cells;
            let mut raws = ffi::CellsView { ptr: std::ptr::null(), len: 0 };
            let got = unsafe {
                ffi::ghostty_render_state_row_get(it, ffi::RENDER_ROW_CELLS, &mut cells as *mut _ as *mut c_void)
                    == ffi::SUCCESS
                    && ffi::ghostty_render_state_row_get(
                        it,
                        ffi::RENDER_ROW_CELLS_RAW,
                        &mut raws as *mut _ as *mut c_void,
                    ) == ffi::SUCCESS
            };
            let mut line = std::mem::take(&mut self.frame[row]);
            line.clear();
            if got && !raws.ptr.is_null() {
                // Valid until the next render state update.
                let raws = unsafe { std::slice::from_raw_parts(raws.ptr, raws.len) };
                // A row's cells share one page, so a style id names one
                // style throughout: most cells repeat their neighbour's.
                let mut last_style: Option<(u16, Option<ffi::Style>)> = None;
                for (col, &raw) in raws.iter().enumerate() {
                    let select =
                        || unsafe { ffi::ghostty_render_state_row_cells_select(cells, col as u16) } == ffi::SUCCESS;
                    let style = || {
                        let id = cell_style_id(raw);
                        match last_style {
                            Some((last, style)) if last == id => style,
                            _ => {
                                let style = if select() { render_style(cells) } else { None };
                                last_style = Some((id, style));
                                style
                            }
                        }
                    };
                    let marks = || if select() { render_marks(cells) } else { Vec::new() };
                    line.push(cell_view(raw, row, col, style, marks));
                }
            }
            self.frame[row] = line;
            changed.push(row);
        }
        changed
    }

    /// Parses `bytes`; returns the lines gone from the top of the history.
    ///
    /// The bytes go in pieces small enough that the bottom screen row cannot
    /// leave the history within one (see the alacritty backend), and a
    /// tracked ref on that row tells how far lines moved.
    pub(super) fn advance(&mut self, bytes: &[u8]) -> u64 {
        self.frame_top = None;
        self.overrides.take();
        let mut gone = 0;
        let mut rest = bytes;
        while !rest.is_empty() {
            let limit = (self.history() + self.rows()).saturating_sub(1).max(1);
            let (piece, tail) = rest.split_at(rest.len().min(limit));
            gone += self.advance_piece(piece);
            rest = tail;
        }
        self.dropped += gone;
        gone
    }

    fn advance_piece(&mut self, bytes: &[u8]) -> u64 {
        let alt_before = self.alt_screen();
        let history_before = self.history();
        let hidden_before = self.hidden();
        let line_before = self.cursor().0;
        let anchor_y = self.real_history() + self.rows() - 1;
        let mut anchor: ffi::TrackedGridRef = std::ptr::null_mut();
        if !alt_before {
            let point = ffi::Point::new(ffi::POINT_SCREEN, 0, anchor_y as u32);
            if unsafe { ffi::ghostty_terminal_grid_ref_track(self.t, point, &mut anchor) } != ffi::SUCCESS {
                anchor = std::ptr::null_mut();
            }
        }
        unsafe { ffi::ghostty_terminal_vt_write(self.t, bytes.as_ptr(), bytes.len()) };
        let moved = (!anchor.is_null()).then(|| {
            let mut at = ffi::PointCoordinate::default();
            let result = unsafe { ffi::ghostty_tracked_grid_ref_point(anchor, ffi::POINT_SCREEN, &mut at) };
            unsafe { ffi::ghostty_tracked_grid_ref_free(anchor) };
            (result == ffi::SUCCESS).then(|| anchor_y.saturating_sub(at.y as usize))
        });
        let history = self.history();
        if alt_before || self.alt_screen() {
            return 0;
        }
        let gone = if let Some(Some(moved)) = moved {
            (moved as i64 + self.hidden() as i64 - hidden_before as i64).max(0) as u64
        } else if history < history_before {
            (history_before - history) as u64
        } else if history >= self.scrollback {
            let feeds = bytes.iter().filter(|&&b| matches!(b, b'\n' | 0x0b | 0x0c)).count() as i64;
            let scrolled = (line_before as i64 + feeds - self.cursor().0 as i64).max(0);
            (scrolled - (history - history_before) as i64).max(0) as u64
        } else {
            0
        };
        // A scrolled view stays on its lines as new ones come in.
        if self.offset != 0 {
            let added = history as i64 - history_before as i64 + gone as i64;
            self.offset = (self.offset as i64 + added).clamp(0, history as i64) as usize;
        }
        gone
    }

    /// A grid ref on the first cell of screen row `row`.
    fn row_ref(&self, row: usize) -> Option<ffi::GridRef> {
        let mut r = ffi::GridRef::default();
        let point = ffi::Point::new(ffi::POINT_SCREEN, 0, (self.hidden() + row) as u32);
        (unsafe { ffi::ghostty_terminal_grid_ref(self.t, point, &mut r) } == ffi::SUCCESS).then_some(r)
    }

    /// The ref of column `col` in the row of `base`.
    fn at_col(base: &ffi::GridRef, col: usize) -> ffi::GridRef {
        ffi::GridRef { x: base.x + col as u16, ..*base }
    }

    fn cell_of(r: &ffi::GridRef) -> ffi::Cell {
        let mut cell: ffi::Cell = 0;
        unsafe { ffi::ghostty_grid_ref_cell(r, &mut cell) };
        cell
    }

    fn glyph(r: &ffi::GridRef) -> Glyph {
        let cell = Self::cell_of(r);
        let (tag, wide) = (cell_tag(cell), cell_wide(cell));
        let c = cell_char(cell);
        let marks = if tag == ffi::CONTENT_CODEPOINT_GRAPHEME { Self::graphemes(r) } else { Vec::new() };
        Glyph { c, wide, marks }
    }

    /// The combining codepoints of the cell (its base char left out).
    fn graphemes(r: &ffi::GridRef) -> Vec<char> {
        let codepoints = read_grown(8, |buf: &mut [u32]| {
            let mut written = 0usize;
            let got = unsafe { ffi::ghostty_grid_ref_graphemes(r, buf.as_mut_ptr(), buf.len(), &mut written) };
            (got, written)
        });
        marks_of(&codepoints.unwrap_or_default())
    }

    fn glyphs(&self, row: usize) -> Vec<Glyph> {
        let cols = self.cols();
        match self.row_ref(row) {
            Some(base) => (0..cols).map(|col| Self::glyph(&Self::at_col(&base, col))).collect(),
            None => (0..cols).map(|_| Glyph { c: ' ', wide: 0, marks: Vec::new() }).collect(),
        }
    }

    fn total_rows(&self) -> usize {
        self.history() + self.rows()
    }

    fn clamp_row(&self, row: usize) -> usize {
        row.min(self.total_rows().saturating_sub(1))
    }

    pub(super) fn screen_row(&self, row: usize) -> Vec<char> {
        self.glyphs(self.clamp_row(row)).into_iter().map(|g| if g.spacer() { WIDE_SPACER } else { g.c }).collect()
    }

    pub(super) fn screen_row_marks(&self, row: usize) -> Vec<(usize, Vec<char>)> {
        self.glyphs(self.clamp_row(row))
            .into_iter()
            .enumerate()
            .filter(|(_, g)| !g.marks.is_empty())
            .map(|(col, g)| (col, g.marks))
            .collect()
    }

    pub(super) fn wraps(&self, row: usize) -> bool {
        let Some(base) = self.row_ref(self.clamp_row(row)) else { return false };
        let mut r: ffi::Row = 0;
        let mut wrap = false;
        unsafe {
            ffi::ghostty_grid_ref_row(&base, &mut r);
            ffi::ghostty_row_get(r, ffi::ROW_WRAP, &mut wrap as *mut bool as *mut c_void);
        }
        wrap
    }

    /// The cells of screen row `row`, drawn on viewport row `view_row`.
    pub(super) fn row_cells(&self, row: usize, view_row: usize, with_selection: bool) -> Vec<CellView> {
        let range = if with_selection { self.range() } else { None };
        let framed = self.frame_top.and_then(|top| self.frame.get(row.checked_sub(top)?));
        let mut cells = match framed {
            Some(line) => line.clone(),
            None => {
                let Some(base) = self.row_ref(row) else { return Vec::new() };
                (0..self.cols())
                    .map(|col| {
                        let r = Self::at_col(&base, col);
                        cell_view(Self::cell_of(&r), view_row, col, || Self::style(&r), || Self::graphemes(&r))
                    })
                    .collect()
            }
        };
        for cell in &mut cells {
            cell.row = view_row;
            cell.selected = range.is_some_and(|range| range.contains((row, cell.col)));
        }
        cells
    }

    fn style(r: &ffi::GridRef) -> Option<ffi::Style> {
        let mut style = blank_style();
        (unsafe { ffi::ghostty_grid_ref_style(r, &mut style) } == ffi::SUCCESS).then_some(style)
    }

    fn hyperlink(r: &ffi::GridRef) -> Option<String> {
        let cell = Self::cell_of(r);
        if !cell_has_hyperlink(cell) {
            return None;
        }
        let uri = read_grown(256, |buf: &mut [u8]| {
            let mut written = 0usize;
            let got = unsafe { ffi::ghostty_grid_ref_hyperlink_uri(r, buf.as_mut_ptr(), buf.len(), &mut written) };
            (got, written)
        })?;
        Some(String::from_utf8_lossy(&uri).into_owned())
    }

    /// The screen row at the top of the view.
    fn view_top(&self) -> usize {
        self.history() - self.display_offset()
    }

    fn view_row(&self, row: usize) -> usize {
        self.view_top() + row
    }

    pub(super) fn hyperlink_at(&self, row: usize, col: usize) -> Option<String> {
        if row >= self.rows() || col >= self.cols() {
            return None;
        }
        Self::hyperlink(&Self::at_col(&self.row_ref(self.view_row(row))?, col))
    }

    pub(super) fn hyperlink_runs(&self, row: usize, col: usize) -> Vec<(usize, usize, usize)> {
        let Some(link) = self.hyperlink_at(row, col) else { return Vec::new() };
        let cols = self.cols();
        let mut runs = Vec::new();
        for r in 0..self.rows() {
            let Some(base) = self.row_ref(self.view_row(r)) else { continue };
            let same = (0..cols).map(|c| Self::hyperlink(&Self::at_col(&base, c)).as_ref() == Some(&link));
            push_runs(r, same, &mut runs);
        }
        runs
    }

    pub(super) fn scroll(&mut self, delta: i32) {
        self.offset = (self.display_offset() as i64 + i64::from(delta)).clamp(0, self.history() as i64) as usize;
    }

    pub(super) fn scroll_bottom(&mut self) {
        self.offset = 0;
    }

    /// Scrolls the least that shows screen row `row`.
    fn scroll_to_show(&mut self, row: usize) {
        let top = self.view_top();
        let rows = self.rows();
        if row < top {
            self.scroll((top - row) as i32);
        } else if row >= top + rows {
            self.scroll(-((row - (top + rows - 1)) as i32));
        }
    }

    // Text.

    /// Columns up to the last non-blank cell; every column when the row wraps.
    fn line_length(&self, row: usize, glyphs: &[Glyph]) -> usize {
        if self.wraps(row) {
            return glyphs.len();
        }
        glyphs.iter().rposition(|g| !matches!(g.c, ' ') || !g.marks.is_empty()).map_or(0, |i| i + 1)
    }

    /// Screen row `row` from `start` to `end` (both included), as alacritty
    /// writes a line: a newline after a row that does not wrap.
    fn line_text(&self, row: usize, start: usize, end: usize, include_wrapped_wide: bool) -> String {
        let glyphs = self.glyphs(row);
        let cols = glyphs.len();
        let length = self.line_length(row, &glyphs).min(end + 1);
        let mut start = start.min(cols.saturating_sub(1));
        if start > 0 && glyphs[start].wide == ffi::WIDE_SPACER_TAIL {
            start -= 1;
        }
        let mut text = String::new();
        for glyph in glyphs.iter().take(length).skip(start) {
            if !glyph.spacer() {
                text.push(glyph.c);
                text.extend(&glyph.marks);
            }
        }
        if end + 1 >= cols && !self.wraps(row) {
            text.push('\n');
        }
        if length == cols && cols >= 2 && glyphs[cols - 1].wide == ffi::WIDE_SPACER_HEAD && include_wrapped_wide {
            if let Some(next) = self.row_ref(row + 1) {
                text.push(Self::glyph(&Self::at_col(&next, 0)).c);
            }
        }
        text
    }

    fn bounds_text(&self, start: At, end: At) -> String {
        let last = self.cols() - 1;
        let mut text = String::new();
        for row in start.0..=end.0 {
            let from = if row == start.0 { start.1 } else { 0 };
            let to = if row == end.0 { end.1 } else { last };
            text += &self.line_text(row, from, to, row == end.0);
        }
        text.strip_suffix('\n').map(str::to_owned).unwrap_or(text)
    }

    pub(super) fn screen_text(&self, start: At, end: At) -> String {
        let last = self.cols() - 1;
        let start = (self.clamp_row(start.0), start.1.min(last));
        let end = (self.clamp_row(end.0), end.1.min(last));
        self.bounds_text(start, end)
    }

    // Selection.

    fn anchor(&self, (row, col): At, side: Side) -> Anchor {
        Anchor { line: self.dropped + row as u64, col, side }
    }

    pub(super) fn start_selection(&mut self, kind: SelectionKind, at: At, side: Side) {
        let anchor = self.anchor(at, side);
        self.selection = Some(Selection { kind, start: anchor, end: anchor });
    }

    pub(super) fn update_selection(&mut self, at: At, side: Side) {
        let anchor = self.anchor(at, side);
        if let Some(selection) = self.selection.as_mut() {
            selection.end = anchor;
        }
    }

    pub(super) fn clear_selection(&mut self) -> bool {
        self.selection.take().is_some()
    }

    pub(super) fn has_selection(&self) -> bool {
        self.range().is_some()
    }

    /// The selection as screen points, both ends included; `None` when empty.
    pub(super) fn selection_range(&self) -> Option<(At, At)> {
        self.range().map(|range| (range.start, range.end))
    }

    fn range(&self) -> Option<Range> {
        let selection = self.selection?;
        let (mut start, mut end) = (selection.start, selection.end);
        if start.pos() > end.pos() {
            std::mem::swap(&mut start, &mut end);
        }
        let cols = self.cols();
        let (start, end, block) = match selection.kind {
            SelectionKind::Simple => {
                let empty = start == end
                    || (start.side == Side::Right
                        && end.side == Side::Left
                        && start.line == end.line
                        && start.col + 1 == end.col);
                if empty {
                    return None;
                }
                let (mut s, mut e) = (start.pos(), end.pos());
                if end.side == Side::Left && start.pos() != end.pos() {
                    if e.1 == 0 {
                        e = (e.0.checked_sub(1)?, cols - 1);
                    } else {
                        e.1 -= 1;
                    }
                }
                if start.side == Side::Right && start.pos() != end.pos() {
                    s.1 += 1;
                    if s.1 >= cols {
                        s = (s.0 + 1, 0);
                    }
                }
                (s, e, false)
            }
            SelectionKind::Block => {
                let (a, b) = (selection.start, selection.end);
                let empty = (a.col == b.col && a.side == b.side)
                    || (a.col + 1 == b.col && a.side == Side::Right && b.side == Side::Left)
                    || (b.col + 1 == a.col && a.side == Side::Left && b.side == Side::Right);
                if empty {
                    return None;
                }
                let (mut start, mut end) = (start, end);
                if start.col > end.col {
                    std::mem::swap(&mut start.side, &mut end.side);
                    std::mem::swap(&mut start.col, &mut end.col);
                }
                let (mut s, mut e) = (start.pos(), end.pos());
                if end.side == Side::Left && start.pos() != end.pos() && e.1 > 0 {
                    e.1 -= 1;
                }
                if start.side == Side::Right && start.pos() != end.pos() {
                    s.1 += 1;
                }
                (s, e, true)
            }
            SelectionKind::Semantic | SelectionKind::Lines => {
                let s = self.to_screen(start.pos())?;
                let e = self.to_screen(end.pos())?;
                let (s, e) = if selection.kind == SelectionKind::Semantic {
                    (self.semantic_left(s), self.semantic_right(e))
                } else {
                    (self.line_left(s), self.line_right(e))
                };
                return Some(Range { start: s, end: e, block: false });
            }
        };
        let end = self.to_screen(end)?;
        let start = self.to_screen(start).unwrap_or((0, 0));
        (start <= end || block).then_some(Range { start, end, block })
    }

    /// Absolute `(line, col)` as a screen point; `None` once gone or past the end.
    fn to_screen(&self, (line, col): (u64, usize)) -> Option<At> {
        let row = line.checked_sub(self.dropped)? as usize;
        (row < self.total_rows()).then(|| (row, col.min(self.cols() - 1)))
    }

    fn escape(c: char) -> bool {
        c != WIDE_SPACER && SEMANTIC_ESCAPES.contains(c)
    }

    fn semantic_left(&self, (row, mut col): At) -> At {
        let last = self.cols() - 1;
        let mut rows: HashMap<usize, Vec<char>> = HashMap::new();
        let mut char_at = |row: usize, col: usize| rows.entry(row).or_insert_with(|| self.screen_row(row))[col];
        if col > 0 && char_at(row, col) == WIDE_SPACER {
            col -= 1;
        }
        let mut at = (row, col);
        if col == last && !self.wraps(row) {
            return at;
        }
        loop {
            let prev = match at {
                (row, col) if col > 0 => (row, col - 1),
                (row, _) if row > 0 => (row - 1, last),
                _ => break,
            };
            if Self::escape(char_at(prev.0, prev.1)) || (prev.1 == last && !self.wraps(prev.0)) {
                break;
            }
            at = prev;
        }
        at
    }

    fn semantic_right(&self, at: At) -> At {
        let last = self.cols() - 1;
        let total = self.total_rows();
        let mut rows: HashMap<usize, Vec<char>> = HashMap::new();
        let mut char_at = |row: usize, col: usize| rows.entry(row).or_insert_with(|| self.screen_row(row))[col];
        let mut at = at;
        if at.1 < last && char_at(at.0, at.1 + 1) == WIDE_SPACER {
            at.1 += 1;
        }
        if at.1 == last && !self.wraps(at.0) {
            return at;
        }
        loop {
            let next = match at {
                (row, col) if col < last => (row, col + 1),
                (row, _) if row + 1 < total => (row + 1, 0),
                _ => break,
            };
            if Self::escape(char_at(next.0, next.1)) {
                break;
            }
            at = next;
            if at.1 == last && !self.wraps(at.0) {
                break;
            }
        }
        at
    }

    fn line_left(&self, (mut row, _): At) -> At {
        while row > 0 && self.wraps(row - 1) {
            row -= 1;
        }
        (row, 0)
    }

    fn line_right(&self, (mut row, _): At) -> At {
        while self.wraps(row) && row + 1 < self.total_rows() {
            row += 1;
        }
        (row, self.cols() - 1)
    }

    pub(super) fn selection_text(&self) -> Option<String> {
        let range = self.range()?;
        let kind = self.selection?.kind;
        let (start, end) = (range.start, range.end);
        let text = match kind {
            SelectionKind::Block => {
                let mut text = String::new();
                for row in start.0..end.0 {
                    text += self.line_text(row, start.1, end.1, start.1 != 0).trim_end();
                    text += "\n";
                }
                text += self.line_text(end.0, start.1, end.1, true).trim_end();
                text
            }
            SelectionKind::Lines => self.bounds_text(start, end) + "\n",
            _ => self.bounds_text(start, end),
        };
        (!text.is_empty()).then_some(text)
    }

    // Search.

    /// Every match of `text` over history and screen, in order, as
    /// `(first cell, last cell)`. Matches run across soft-wrapped rows.
    fn matches(&self, text: &str) -> Vec<(At, At)> {
        let fold = !text.chars().any(char::is_uppercase);
        let norm = |c: char| if fold { c.to_lowercase().next().unwrap_or(c) } else { c };
        let needle: Vec<char> = text.chars().map(norm).collect();
        let mut found = Vec::new();
        let mut line: Vec<(char, At)> = Vec::new();
        let total = self.total_rows();
        for row in 0..total {
            for (col, glyph) in self.glyphs(row).into_iter().enumerate() {
                if !glyph.spacer() {
                    line.push((norm(glyph.c), (row, col)));
                }
            }
            if self.wraps(row) && row + 1 < total {
                continue;
            }
            if line.len() >= needle.len() {
                for i in 0..=line.len() - needle.len() {
                    if line[i..i + needle.len()].iter().map(|(c, _)| *c).eq(needle.iter().copied()) {
                        found.push((line[i].1, line[i + needle.len() - 1].1));
                    }
                }
            }
            line.clear();
        }
        found
    }

    pub(super) fn find(&mut self, text: &str, up: bool) -> bool {
        let matches = self.matches(text);
        let (Some(&first), Some(&last)) = (matches.first(), matches.last()) else { return false };
        let selected = self.range();
        let top = self.view_top();
        let found = if up {
            let before = |m: &&(At, At)| match selected {
                Some(range) => m.1 < range.start,
                None => m.1 <= (top + self.rows() - 1, self.cols() - 1),
            };
            matches.iter().rev().find(before).copied().unwrap_or(last)
        } else {
            let after = |m: &&(At, At)| match selected {
                Some(range) => m.0 > range.end,
                None => m.0 >= (top, 0),
            };
            matches.iter().find(after).copied().unwrap_or(first)
        };
        self.selection = Some(Selection {
            kind: SelectionKind::Simple,
            start: self.anchor(found.0, Side::Left),
            end: self.anchor(found.1, Side::Right),
        });
        self.scroll_to_show(found.0 .0);
        true
    }

    /// Scrolls the screen `shift` lines up, moves the cursor with it and
    /// clears the history: what was above the screen's new top is gone.
    pub(super) fn clear_history(&mut self, shift: usize) {
        self.frame_top = None;
        self.dropped += (self.history() + shift) as u64;
        let mut bytes = String::new();
        if shift > 0 {
            bytes += &format!("\x1b[{shift}S\x1b[{shift}A");
        }
        bytes += "\x1b[3J";
        unsafe { ffi::ghostty_terminal_vt_write(self.t, bytes.as_ptr(), bytes.len()) };
        self.offset = 0;
    }
}

fn blank_style() -> ffi::Style {
    let none = ffi::StyleColor { tag: ffi::STYLE_COLOR_NONE, value: ffi::StyleColorValue { palette: 0 } };
    ffi::Style { fg_color: none, bg_color: none, underline_color: none, flags: 0, reserved: 0 }
}

#[cfg(test)]
/// # Safety
/// `data` must name a value of type `T`.
unsafe fn cell_get<T: Copy>(cell: ffi::Cell, data: i32, init: T) -> T {
    let mut value = init;
    ffi::ghostty_cell_get(cell, data, &mut value as *mut T as *mut c_void);
    value
}

/// The cell drawn from raw cell `cell`; `style` and `marks` (its codepoints
/// after the first) are read only when the cell has them.
fn cell_view(
    cell: ffi::Cell,
    row: usize,
    col: usize,
    style: impl FnOnce() -> Option<ffi::Style>,
    marks: impl FnOnce() -> Vec<char>,
) -> CellView {
    let (tag, wide) = (cell_tag(cell), cell_wide(cell));
    let (mut fg, mut bg, mut flags) = (Color::Foreground, Color::Background, Flags::empty());
    if cell_style_id(cell) != 0 {
        if let Some(style) = style() {
            fg = style_color(style.fg_color).unwrap_or(Color::Foreground);
            bg = style_color(style.bg_color).unwrap_or(Color::Background);
            flags = style_flags(style.flags);
        }
    }
    match tag {
        ffi::CONTENT_BG_COLOR_PALETTE => bg = Color::Indexed(cell_content(cell) as u8),
        ffi::CONTENT_BG_COLOR_RGB => {
            let [r, g, b, _] = cell_content(cell).to_le_bytes();
            bg = Color::Rgb(Rgb { r, g, b });
        }
        _ => {}
    }
    match wide {
        ffi::WIDE_WIDE => flags.insert(Flags::WIDE_CHAR),
        ffi::WIDE_SPACER_TAIL => flags.insert(Flags::WIDE_CHAR_SPACER),
        ffi::WIDE_SPACER_HEAD => flags.insert(Flags::LEADING_WIDE_CHAR_SPACER),
        _ => {}
    }
    let c = cell_char(cell);
    let zerowidth = if tag == ffi::CONTENT_CODEPOINT_GRAPHEME { marks() } else { Vec::new() };
    CellView { row, col, c, fg, bg, flags, zerowidth, selected: false }
}

// Raw cells are decoded here rather than with `ghostty_cell_get`: a frame
// reads every cell, and a call per field cost more than the rest of the
// frame. The layout is Ghostty's packed `page.Cell`, LSB first: content
// tag u2, content u24, style id u16, wide u2, protected u1, hyperlink u1. The C API does not promise
// it, so `decoded_cells_match_cell_get` checks it against the pinned
// sources.

fn cell_tag(cell: ffi::Cell) -> i32 {
    (cell & 0b11) as i32
}

/// The cell's content: a codepoint, palette index or RGB bytes, as its
/// tag says.
fn cell_content(cell: ffi::Cell) -> u32 {
    ((cell >> 2) & 0xff_ffff) as u32
}

/// The cell's codepoint, 0 for a cell holding only a background color.
fn cell_codepoint(cell: ffi::Cell) -> u32 {
    match cell_tag(cell) {
        ffi::CONTENT_CODEPOINT | ffi::CONTENT_CODEPOINT_GRAPHEME => cell_content(cell) & 0x1f_ffff,
        _ => 0,
    }
}

fn cell_style_id(cell: ffi::Cell) -> u16 {
    (cell >> 26) as u16
}

fn cell_has_hyperlink(cell: ffi::Cell) -> bool {
    cell >> 45 & 1 == 1
}

/// The cell's character, a space for an empty cell.
fn cell_char(cell: ffi::Cell) -> char {
    char::from_u32(cell_codepoint(cell)).filter(|&c| c != '\0').unwrap_or(' ')
}

fn rgb(c: ffi::ColorRgb) -> Rgb {
    Rgb { r: c.r, g: c.g, b: c.b }
}

fn cell_wide(cell: ffi::Cell) -> i32 {
    ((cell >> 42) & 0b11) as i32
}

/// The style of the render-state cell `cells` is on.
fn render_style(cells: ffi::RowCells) -> Option<ffi::Style> {
    let mut style = blank_style();
    let got = unsafe {
        ffi::ghostty_render_state_row_cells_get(cells, ffi::RENDER_CELL_STYLE, &mut style as *mut _ as *mut c_void)
    };
    (got == ffi::SUCCESS).then_some(style)
}

/// The codepoints after the first of the render-state cell `cells` is on.
fn render_marks(cells: ffi::RowCells) -> Vec<char> {
    let codepoints = read_grown(8, |buf: &mut [u32]| {
        let mut out = ffi::CodepointBuffer { ptr: buf.as_mut_ptr(), cap: buf.len(), len: 0 };
        let got = unsafe {
            ffi::ghostty_render_state_row_cells_get(
                cells,
                ffi::RENDER_CELL_GRAPHEMES,
                &mut out as *mut _ as *mut c_void,
            )
        };
        (got, out.len)
    });
    marks_of(&codepoints.unwrap_or_default())
}

/// The combining marks of a cluster: its codepoints after the first.
fn marks_of(codepoints: &[u32]) -> Vec<char> {
    codepoints.iter().skip(1).filter_map(|&cp| char::from_u32(cp)).collect()
}

/// What `read` writes into a buffer of `capacity` items; `read` returns its
/// result and the length it wrote or needs. On `OUT_OF_SPACE` the buffer
/// grows to that length and `read` runs once more.
fn read_grown<T: Copy + Default>(capacity: usize, read: impl Fn(&mut [T]) -> (ffi::Result, usize)) -> Option<Vec<T>> {
    let mut buf = vec![T::default(); capacity];
    let (mut got, mut len) = read(&mut buf);
    if got == ffi::OUT_OF_SPACE {
        buf.resize(len, T::default());
        (got, len) = read(&mut buf);
    }
    buf.truncate(len);
    (got == ffi::SUCCESS).then_some(buf)
}

fn style_color(color: ffi::StyleColor) -> Option<Color> {
    unsafe {
        match color.tag {
            ffi::STYLE_COLOR_PALETTE => Some(Color::Indexed(color.value.palette)),
            ffi::STYLE_COLOR_RGB => Some(Color::Rgb(rgb(color.value.rgb))),
            _ => None,
        }
    }
}

fn style_flags(bits: u16) -> Flags {
    const MAP: [(u16, Flags); 6] = [
        (ffi::STYLE_BOLD, Flags::BOLD),
        (ffi::STYLE_ITALIC, Flags::ITALIC),
        (ffi::STYLE_FAINT, Flags::DIM),
        (ffi::STYLE_INVERSE, Flags::INVERSE),
        (ffi::STYLE_INVISIBLE, Flags::HIDDEN),
        (ffi::STYLE_STRIKETHROUGH, Flags::STRIKEOUT),
    ];
    let mut flags = Flags::empty();
    for (bit, flag) in MAP {
        flags.set(flag, bits & bit != 0);
    }
    match (bits >> ffi::STYLE_UNDERLINE_SHIFT) & 7 {
        ffi::UNDERLINE_SINGLE => flags.insert(Flags::UNDERLINE),
        ffi::UNDERLINE_DOUBLE => flags.insert(Flags::DOUBLE_UNDERLINE),
        ffi::UNDERLINE_CURLY => flags.insert(Flags::UNDERCURL),
        ffi::UNDERLINE_DOTTED => flags.insert(Flags::DOTTED_UNDERLINE),
        ffi::UNDERLINE_DASHED => flags.insert(Flags::DASHED_UNDERLINE),
        _ => {}
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The viewport rows through grid refs, as the frame should hold them.
    fn by_refs(grid: &mut Grid) -> Vec<Vec<CellView>> {
        let top = grid.view_top();
        let frame_top = grid.frame_top.take();
        let rows = (0..grid.rows()).map(|r| grid.row_cells(top + r, r, false)).collect();
        grid.frame_top = frame_top;
        rows
    }

    fn by_frame(grid: &Grid) -> Vec<Vec<CellView>> {
        let top = grid.view_top();
        assert_eq!(grid.frame_top, Some(top), "frame does not follow the view");
        (0..grid.rows()).map(|r| grid.row_cells(top + r, r, false)).collect()
    }

    #[test]
    fn frame_matches_grid_refs() {
        let mut grid = Grid::new(TermSize::new(20, 6), 50);
        let steps: [&dyn Fn(&mut Grid); 9] = [
            &|g| {
                g.advance(b"\x1b[1;31mred\x1b[0m \xe4\xb8\xad\xe6\x96\x87 e\xcc\x81\r\n");
            },
            &|g| {
                for i in 0..40 {
                    g.advance(format!("line {i} \x1b[42mbg\x1b[0m\r\n").as_bytes());
                }
            },
            &|g| g.scroll(7),
            &|g| {
                g.advance(b"more\r\n");
            },
            &|g| g.scroll(100),
            &|g| g.scroll(-3),
            &|g| {
                g.advance(b"\x1b[2;5Hx\x1b[44m\x1b[K\x1b[0m");
            },
            &|g| g.scroll_bottom(),
            &|g| g.resize(TermSize::new(14, 4)),
        ];
        for (i, step) in steps.iter().enumerate() {
            step(&mut grid);
            grid.take_damage();
            assert_eq!(by_frame(&grid), by_refs(&mut grid), "after step {i}");
        }
    }

    /// The Rust decoding of raw cells agrees with `ghostty_cell_get`, for
    /// every content kind and width.
    #[test]
    fn decoded_cells_match_cell_get() {
        let mut grid = Grid::new(TermSize::new(12, 6), 0);
        grid.advance(b"\x1b[1;38;5;196ma\x1b[0m e\xcc\x81 \xe4\xb8\xad\x1b]8;;http://x\x07L\x1b]8;;\x07\r\n");
        grid.advance(b"\x1b[48;5;33m\x1b[K\r\n\x1b[48;2;10;200;30m\x1b[K\x1b[0m\r\n");
        // A wide char that cannot fit leaves a spacer head at the line end.
        grid.advance(b"0123456789a\xe4\xb8\xad");
        let mut kinds = std::collections::HashSet::new();
        let mut links = 0;
        for row in 0..grid.rows() {
            let base = grid.row_ref(row).expect("row ref");
            for col in 0..grid.cols() {
                let cell = Grid::cell_of(&Grid::at_col(&base, col));
                let (tag, wide) =
                    unsafe { (cell_get(cell, ffi::CELL_CONTENT_TAG, 0i32), cell_get(cell, ffi::CELL_WIDE, 0i32)) };
                assert_eq!(cell_tag(cell), tag, "tag at {row},{col}");
                assert_eq!(cell_wide(cell), wide, "wide at {row},{col}");
                assert_eq!(cell_style_id(cell), unsafe { cell_get(cell, ffi::CELL_STYLE_ID, 0u16) });
                assert_eq!(cell_has_hyperlink(cell), unsafe { cell_get(cell, ffi::CELL_HAS_HYPERLINK, false) });
                links += usize::from(cell_has_hyperlink(cell));
                match tag {
                    ffi::CONTENT_BG_COLOR_PALETTE => {
                        assert_eq!(cell_content(cell) as u8, unsafe { cell_get(cell, ffi::CELL_COLOR_PALETTE, 0u8) })
                    }
                    ffi::CONTENT_BG_COLOR_RGB => {
                        let c = unsafe { cell_get(cell, ffi::CELL_COLOR_RGB, ffi::ColorRgb::default()) };
                        assert_eq!(cell_content(cell).to_le_bytes()[..3], [c.r, c.g, c.b]);
                    }
                    _ => assert_eq!(cell_codepoint(cell), unsafe { cell_get(cell, ffi::CELL_CODEPOINT, 0u32) }),
                }
                kinds.insert((tag, wide));
            }
        }
        for kind in [
            (ffi::CONTENT_CODEPOINT, 0),
            (ffi::CONTENT_CODEPOINT_GRAPHEME, 0),
            (ffi::CONTENT_BG_COLOR_PALETTE, 0),
            (ffi::CONTENT_BG_COLOR_RGB, 0),
            (ffi::CONTENT_CODEPOINT, ffi::WIDE_WIDE),
            (ffi::CONTENT_CODEPOINT, ffi::WIDE_SPACER_TAIL),
            (ffi::CONTENT_CODEPOINT, ffi::WIDE_SPACER_HEAD),
        ] {
            assert!(kinds.contains(&kind), "no cell of kind {kind:?}");
        }
        assert_eq!(links, 1, "one linked cell");
        // A styled cell has a non-zero style id.
        let first = Grid::cell_of(&grid.row_ref(0).expect("row ref"));
        assert_ne!(cell_style_id(first), 0);
    }

    #[test]
    fn damage_names_changed_rows() {
        let mut grid = Grid::new(TermSize::new(20, 6), 50);
        grid.advance(b"one\r\ntwo");
        assert!(matches!(grid.take_damage(), Damage::Full));
        assert!(matches!(grid.take_damage(), Damage::Rows(r) if r == Vec::new()));
        grid.advance(b"\x1b[4;1Hfour");
        // The row the cursor left is dirty too.
        assert!(matches!(grid.take_damage(), Damage::Rows(r) if r == vec![1, 3]));
    }
}
