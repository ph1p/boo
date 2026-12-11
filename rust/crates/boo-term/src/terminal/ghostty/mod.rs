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
//! Known gaps of this first version:
//! - Damage is always full: every row redraws after a feed.
//! - Cells are read one FFI call at a time, through a grid ref copied with
//!   another column (`GridRef::x`): Ghostty's refs are opaque in C, but a
//!   row's cells share one page node.
//! - OSC 52 reads are not answered (Ghostty reads the clipboard
//!   synchronously; Boo answers asynchronously).
//! - The cursor style is read from a render state, updated on each call.

mod ffi;

use std::collections::HashMap;
use std::ffi::c_void;

use super::{CellView, Clipboard, Damage, SelectionKind, TermEvent, WIDE_SPACER};
use crate::style::{Color, CursorShape, CursorStyle, Flags, Modes, Rgb, Side};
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
    shared: Box<Shared>,
    /// History lines kept at most.
    scrollback: usize,
    /// Lines the view is scrolled up into history.
    offset: usize,
    /// Lines gone from the top of the visible history, as the terminal counts them.
    dropped: u64,
    selection: Option<Selection>,
}

// The terminal is owned by this grid alone; Ghostty keeps no thread state.
unsafe impl Send for Grid {}

impl Drop for Grid {
    fn drop(&mut self) {
        unsafe {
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

fn mode(value: u16) -> ffi::Mode {
    value
}

impl Grid {
    pub(super) fn new(size: TermSize, scrollback: usize) -> Self {
        let cols = size.cols.max(1);
        let rows = size.rows.max(1);
        let mut t: ffi::Terminal = std::ptr::null_mut();
        let mut render: ffi::RenderState = std::ptr::null_mut();
        let shared = Box::new(Shared { events: Vec::new(), size, cell_px: (0, 0) });
        unsafe {
            let result = ffi::ghostty_terminal_new(std::ptr::null(), &mut t, cols, rows);
            assert!(result == ffi::SUCCESS && !t.is_null(), "ghostty_terminal_new failed: {result}");
            let result = ffi::ghostty_render_state_new(std::ptr::null(), &mut render);
            assert!(result == ffi::SUCCESS && !render.is_null(), "ghostty_render_state_new failed: {result}");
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
        Grid { t, render, shared, scrollback, offset: 0, dropped: 0, selection: None }
    }

    /// # Safety
    /// `data` must name a value of type `T` (see [`ffi`]).
    unsafe fn get<T: Copy>(&self, data: i32, init: T) -> Option<T> {
        let mut value = init;
        (ffi::ghostty_terminal_get(self.t, data, &mut value as *mut T as *mut c_void) == ffi::SUCCESS).then_some(value)
    }

    fn mode_set(&self, value: u16) -> bool {
        let config = ffi::ModeConfig { mode: mode(value), value: false };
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
        let (mut style, mut blinking) = (ffi::CURSOR_BLOCK, false);
        unsafe {
            if ffi::ghostty_render_state_update(self.render, self.t) != ffi::SUCCESS {
                return None;
            }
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
        let rgb = |c: ffi::ColorRgb| Rgb { r: c.r, g: c.g, b: c.b };
        let (set, default) = match index {
            0..=255 => {
                let blank = [ffi::ColorRgb::default(); 256];
                let set = unsafe { self.get(ffi::DATA_COLOR_PALETTE, blank) }?[index];
                let default = unsafe { self.get(ffi::DATA_COLOR_PALETTE_DEFAULT, blank) }.map(|p| p[index]);
                (set, default)
            }
            256..=258 => {
                let (data, default) = [
                    (ffi::DATA_COLOR_FOREGROUND, ffi::DATA_COLOR_FOREGROUND_DEFAULT),
                    (ffi::DATA_COLOR_BACKGROUND, ffi::DATA_COLOR_BACKGROUND_DEFAULT),
                    (ffi::DATA_COLOR_CURSOR, ffi::DATA_COLOR_CURSOR_DEFAULT),
                ][index - 256];
                let set = unsafe { self.get(data, ffi::ColorRgb::default()) }?;
                (set, unsafe { self.get(default, ffi::ColorRgb::default()) })
            }
            _ => return None,
        };
        (default != Some(set)).then(|| rgb(set))
    }

    pub(super) fn resize(&mut self, size: TermSize) {
        self.shared.size = size;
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

    pub(super) fn take_damage(&mut self) -> Damage {
        Damage::Full
    }

    /// Parses `bytes`; returns the lines gone from the top of the history.
    ///
    /// The bytes go in pieces small enough that the bottom screen row cannot
    /// leave the history within one (see the alacritty backend), and a
    /// tracked ref on that row tells how far lines moved.
    pub(super) fn advance(&mut self, bytes: &[u8]) -> u64 {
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

    /// # Safety
    /// `data` must name a value of type `T`.
    unsafe fn cell_get<T: Copy>(cell: ffi::Cell, data: i32, init: T) -> T {
        let mut value = init;
        ffi::ghostty_cell_get(cell, data, &mut value as *mut T as *mut c_void);
        value
    }

    fn glyph(r: &ffi::GridRef) -> Glyph {
        let cell = Self::cell_of(r);
        let (cp, tag, wide) = unsafe {
            (
                Self::cell_get(cell, ffi::CELL_CODEPOINT, 0u32),
                Self::cell_get(cell, ffi::CELL_CONTENT_TAG, 0i32),
                Self::cell_get(cell, ffi::CELL_WIDE, 0i32),
            )
        };
        let c = char::from_u32(cp).filter(|&c| c != '\0').unwrap_or(' ');
        let marks = if tag == ffi::CONTENT_CODEPOINT_GRAPHEME { Self::graphemes(r) } else { Vec::new() };
        Glyph { c, wide, marks }
    }

    /// The combining codepoints of the cell (its base char left out).
    fn graphemes(r: &ffi::GridRef) -> Vec<char> {
        let mut buf = [0u32; 8];
        let mut written = 0usize;
        let mut result = unsafe { ffi::ghostty_grid_ref_graphemes(r, buf.as_mut_ptr(), buf.len(), &mut written) };
        let mut heap;
        let codepoints: &[u32] = if result == ffi::OUT_OF_SPACE {
            heap = vec![0u32; written];
            result = unsafe { ffi::ghostty_grid_ref_graphemes(r, heap.as_mut_ptr(), heap.len(), &mut written) };
            &heap[..written.min(heap.len())]
        } else {
            &buf[..written.min(buf.len())]
        };
        if result != ffi::SUCCESS {
            return Vec::new();
        }
        codepoints.iter().skip(1).filter_map(|&cp| char::from_u32(cp)).collect()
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
        let cols = self.cols();
        let Some(base) = self.row_ref(row) else { return Vec::new() };
        let range = if with_selection { self.range() } else { None };
        (0..cols)
            .map(|col| {
                let r = Self::at_col(&base, col);
                let glyph = Self::glyph(&r);
                let cell = Self::cell_of(&r);
                let (mut fg, mut bg, mut flags) = (Color::Foreground, Color::Background, Flags::empty());
                let style_id = unsafe { Self::cell_get(cell, ffi::CELL_STYLE_ID, 0u16) };
                if style_id != 0 {
                    if let Some(style) = Self::style(&r) {
                        fg = style_color(style.fg_color).unwrap_or(Color::Foreground);
                        bg = style_color(style.bg_color).unwrap_or(Color::Background);
                        flags = style_flags(style.flags);
                    }
                }
                match unsafe { Self::cell_get(cell, ffi::CELL_CONTENT_TAG, 0i32) } {
                    ffi::CONTENT_BG_COLOR_PALETTE => {
                        bg = Color::Indexed(unsafe { Self::cell_get(cell, ffi::CELL_COLOR_PALETTE, 0u8) });
                    }
                    ffi::CONTENT_BG_COLOR_RGB => {
                        let c = unsafe { Self::cell_get(cell, ffi::CELL_COLOR_RGB, ffi::ColorRgb::default()) };
                        bg = Color::Rgb(Rgb { r: c.r, g: c.g, b: c.b });
                    }
                    _ => {}
                }
                match glyph.wide {
                    ffi::WIDE_WIDE => flags.insert(Flags::WIDE_CHAR),
                    ffi::WIDE_SPACER_TAIL => flags.insert(Flags::WIDE_CHAR_SPACER),
                    ffi::WIDE_SPACER_HEAD => flags.insert(Flags::LEADING_WIDE_CHAR_SPACER),
                    _ => {}
                }
                CellView {
                    row: view_row,
                    col,
                    c: glyph.c,
                    fg,
                    bg,
                    flags,
                    zerowidth: glyph.marks,
                    selected: range.is_some_and(|range| range.contains((row, col))),
                }
            })
            .collect()
    }

    fn style(r: &ffi::GridRef) -> Option<ffi::Style> {
        let none = ffi::StyleColor { tag: ffi::STYLE_COLOR_NONE, value: ffi::StyleColorValue { palette: 0 } };
        let mut style = ffi::Style { fg_color: none, bg_color: none, underline_color: none, flags: 0, reserved: 0 };
        (unsafe { ffi::ghostty_grid_ref_style(r, &mut style) } == ffi::SUCCESS).then_some(style)
    }

    fn hyperlink(r: &ffi::GridRef) -> Option<String> {
        let cell = Self::cell_of(r);
        if !unsafe { Self::cell_get(cell, ffi::CELL_HAS_HYPERLINK, false) } {
            return None;
        }
        let mut buf = vec![0u8; 256];
        let mut written = 0usize;
        let mut result = unsafe { ffi::ghostty_grid_ref_hyperlink_uri(r, buf.as_mut_ptr(), buf.len(), &mut written) };
        if result == ffi::OUT_OF_SPACE {
            buf.resize(written, 0);
            result = unsafe { ffi::ghostty_grid_ref_hyperlink_uri(r, buf.as_mut_ptr(), buf.len(), &mut written) };
        }
        (result == ffi::SUCCESS).then(|| String::from_utf8_lossy(&buf[..written.min(buf.len())]).into_owned())
    }

    fn view_row(&self, row: usize) -> usize {
        self.history() - self.display_offset() + row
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
            let mut start = None;
            for c in 0..=cols {
                let same = c < cols && Self::hyperlink(&Self::at_col(&base, c)).as_ref() == Some(&link);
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
        self.offset = (self.display_offset() as i64 + i64::from(delta)).clamp(0, self.history() as i64) as usize;
    }

    pub(super) fn scroll_bottom(&mut self) {
        self.offset = 0;
    }

    /// Scrolls the least that shows screen row `row`.
    fn scroll_to_show(&mut self, row: usize) {
        let top = self.history() - self.display_offset();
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
            if let Some(next) = self.glyphs(row + 1).first() {
                text.push(next.c);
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
        let top = self.history() - self.display_offset();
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

fn style_color(color: ffi::StyleColor) -> Option<Color> {
    unsafe {
        match color.tag {
            ffi::STYLE_COLOR_PALETTE => Some(Color::Indexed(color.value.palette)),
            ffi::STYLE_COLOR_RGB => {
                let c = color.value.rgb;
                Some(Color::Rgb(Rgb { r: c.r, g: c.g, b: c.b }))
            }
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
