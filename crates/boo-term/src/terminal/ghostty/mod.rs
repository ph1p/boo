//! The grid over libghostty-vt (Ghostty's terminal core, built from
//! `Vendor/ghostty` by `build.rs`).
//!
//! Ghostty parses and keeps the screen and the viewport; selection and
//! search are shared with the alacritty core (see `select.rs`).
//!
//! Ghostty drops history a whole page at a time, so it keeps more lines than
//! asked for. The rows past the `scrollback` limit stay hidden: screen row
//! `r` here is Ghostty's screen row `hidden() + r`, and the viewport is kept
//! below them.
//!
//! The viewport is drawn from a render state: [`Grid::take_damage`] updates
//! it, reads only the rows it reports dirty into [`Grid::frame`] and returns
//! them as the damage. Rows outside that frame (history text, selection,
//! search) are read through grid refs, one cell at a time, copied with
//! another column (`GridRef::x`): Ghostty's refs are opaque in C, but a row's
//! cells share one page node.
//!
//! Known gap: OSC 52 reads are not answered (Boo answers them on neither
//! core).

mod ffi;
mod key;

use std::borrow::Cow;
use std::cell::RefCell;
use std::ffi::c_void;

use super::view::push_runs;
use super::{CellView, Clipboard, Damage, RowText, TermEvent, WIDE_SPACER};
use crate::style::{slot, Color, CursorShape, CursorStyle, Flags, Modes, Rgb};
use crate::TermSize;

/// What the callbacks fill while Ghostty parses; boxed, so its address is
/// stable as the userdata pointer.
struct Shared {
    events: Vec<TermEvent>,
    size: TermSize,
    cell_px: (u16, u16),
}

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
    /// since the frame was read.
    frame_top: Option<usize>,
    cursor_style: Option<CursorStyle>,
    shared: Box<Shared>,
    /// History lines kept at most.
    scrollback: usize,
    /// History rows Ghostty holds, hidden ones included, as of the last
    /// [`Grid::refresh`].
    real_history: usize,
    /// Lines the view is scrolled up into history, as of the last
    /// [`Grid::refresh`].
    offset: usize,
    /// The colors OSC 4/10/11/12 set, by color table slot; read on first
    /// use after bytes came in.
    overrides: RefCell<Option<Box<[Option<Rgb>]>>>,
    keys: key::KeyEncoder,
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
        let mut grid = Grid {
            t,
            render,
            row_iter,
            row_cells,
            frame: Vec::new(),
            frame_top: None,
            cursor_style: None,
            shared,
            scrollback,
            real_history: 0,
            offset: 0,
            overrides: RefCell::default(),
            keys: key::KeyEncoder::new(),
        };
        grid.refresh();
        grid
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

    /// Re-reads the history and the viewport after the grid changed, and
    /// keeps the viewport off the hidden rows.
    fn refresh(&mut self) {
        self.frame_top = None;
        self.real_history = unsafe { self.get(ffi::DATA_SCROLLBACK_ROWS, 0usize) }.unwrap_or(0);
        let top = || unsafe { self.get(ffi::DATA_SCROLLBAR, ffi::Scrollbar::default()) }.map(|s| s.offset as usize);
        let mut view = top();
        let hidden = self.hidden();
        if let Some(now) = view.filter(|&now| now < hidden) {
            let scroll = ffi::ScrollViewport::new(ffi::SCROLL_DELTA, (hidden - now) as isize);
            unsafe { ffi::ghostty_terminal_scroll_viewport(self.t, scroll) };
            view = top();
        }
        self.offset = view.map_or(0, |view| self.real_history.saturating_sub(view).min(self.history()));
    }

    /// History rows past the `scrollback` limit, not shown.
    fn hidden(&self) -> usize {
        self.real_history.saturating_sub(self.scrollback)
    }

    pub(super) fn size(&self) -> TermSize {
        self.shared.size
    }

    pub(super) fn cols(&self) -> usize {
        usize::from(self.shared.size.cols).max(1)
    }

    pub(super) fn rows(&self) -> usize {
        usize::from(self.shared.size.rows).max(1)
    }

    pub(super) fn history(&self) -> usize {
        self.real_history.min(self.scrollback)
    }

    pub(super) fn display_offset(&self) -> usize {
        self.offset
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

    /// The bytes Ghostty sends for pressing `key` with `mods` now.
    pub(super) fn encode_key(
        &mut self,
        key: crate::terminal::TermKey,
        mods: crate::terminal::KeyMods,
    ) -> Option<Vec<u8>> {
        self.keys.encode(self.t, key, mods)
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
        let (w, h) = self.shared.cell_px;
        unsafe {
            ffi::ghostty_terminal_resize(self.t, size.cols.max(1), size.rows.max(1), u32::from(w), u32::from(h));
        }
        self.refresh();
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
        self.frame_top = Some(self.view_top());
        if dirty == ffi::RENDER_DIRTY_FULL {
            Damage::Full
        } else {
            Damage::Rows(changed)
        }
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

    /// Parses `bytes`; with `track`, returns how far the bottom screen row
    /// moved up, which is the lines gone from the top of the visible
    /// history.
    pub(super) fn advance_piece(&mut self, bytes: &[u8], track: bool) -> Option<u64> {
        self.overrides.take();
        let hidden_before = self.hidden();
        let anchor_y = self.real_history + self.rows() - 1;
        let mut anchor: ffi::TrackedGridRef = std::ptr::null_mut();
        if track {
            let point = ffi::Point::new(ffi::POINT_SCREEN, 0, anchor_y as u32);
            if unsafe { ffi::ghostty_terminal_grid_ref_track(self.t, point, &mut anchor) } != ffi::SUCCESS {
                anchor = std::ptr::null_mut();
            }
        }
        unsafe { ffi::ghostty_terminal_vt_write(self.t, bytes.as_ptr(), bytes.len()) };
        self.refresh();
        if anchor.is_null() {
            return None;
        }
        let mut at = ffi::PointCoordinate::default();
        let result = unsafe { ffi::ghostty_tracked_grid_ref_point(anchor, ffi::POINT_SCREEN, &mut at) };
        unsafe { ffi::ghostty_tracked_grid_ref_free(anchor) };
        let moved = anchor_y.saturating_sub(at.y as usize);
        // Rows that turned hidden left the visible history too.
        (result == ffi::SUCCESS).then(|| (moved + self.hidden()).saturating_sub(hidden_before) as u64)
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

    /// The combining codepoints of the cell (its base char left out).
    fn graphemes(r: &ffi::GridRef) -> Vec<char> {
        let codepoints = read_grown(8, |buf: &mut [u32]| {
            let mut written = 0usize;
            let got = unsafe { ffi::ghostty_grid_ref_graphemes(r, buf.as_mut_ptr(), buf.len(), &mut written) };
            (got, written)
        });
        marks_of(&codepoints.unwrap_or_default())
    }

    /// The frame row of screen row `row`, if the frame is current and holds it.
    fn framed(&self, row: usize) -> Option<&[CellView]> {
        self.frame_top.and_then(|top| self.frame.get(row.checked_sub(top)?)).map(Vec::as_slice)
    }

    /// Reads screen row `row` into `out` (cleared).
    pub(super) fn read_row(&self, row: usize, out: &mut RowText) {
        let spacer = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
        if let Some(line) = self.framed(row) {
            for cell in line {
                out.chars.push(if cell.flags.intersects(spacer) { WIDE_SPACER } else { cell.c });
                if !cell.zerowidth.is_empty() {
                    out.marks.push((cell.col, cell.zerowidth.clone()));
                }
            }
            out.head = line.last().is_some_and(|cell| cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER));
        } else if let Some(base) = self.row_ref(row) {
            let cols = self.cols();
            for col in 0..cols {
                let r = Self::at_col(&base, col);
                let cell = Self::cell_of(&r);
                let wide = cell_wide(cell);
                let is_spacer = matches!(wide, ffi::WIDE_SPACER_TAIL | ffi::WIDE_SPACER_HEAD);
                out.chars.push(if is_spacer { WIDE_SPACER } else { cell_char(cell) });
                if cell_tag(cell) == ffi::CONTENT_CODEPOINT_GRAPHEME {
                    let marks = Self::graphemes(&r);
                    if !marks.is_empty() {
                        out.marks.push((col, marks));
                    }
                }
                out.head = col + 1 == cols && wide == ffi::WIDE_SPACER_HEAD;
            }
        } else {
            out.chars.resize(self.cols(), ' ');
            return;
        }
        out.wraps = self.wraps(row);
    }

    pub(super) fn wraps(&self, row: usize) -> bool {
        let Some(base) = self.row_ref(row) else { return false };
        let mut r: ffi::Row = 0;
        let mut wrap = false;
        unsafe {
            ffi::ghostty_grid_ref_row(&base, &mut r);
            ffi::ghostty_row_get(r, ffi::ROW_WRAP, &mut wrap as *mut bool as *mut c_void);
        }
        wrap
    }

    /// The cells of screen row `row`; their viewport row and selection are
    /// left for the caller.
    pub(super) fn row_cells(&self, row: usize) -> Cow<'_, [CellView]> {
        if let Some(line) = self.framed(row) {
            return Cow::Borrowed(line);
        }
        let Some(base) = self.row_ref(row) else { return Cow::Owned(Vec::new()) };
        (0..self.cols())
            .map(|col| {
                let r = Self::at_col(&base, col);
                cell_view(Self::cell_of(&r), 0, col, || Self::style(&r), || Self::graphemes(&r))
            })
            .collect()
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

    /// Scrolls the view `delta` lines up into history (down when negative).
    pub(super) fn scroll(&mut self, delta: i32) {
        let scroll = ffi::ScrollViewport::new(ffi::SCROLL_DELTA, -(delta as isize));
        unsafe { ffi::ghostty_terminal_scroll_viewport(self.t, scroll) };
        self.refresh();
    }

    pub(super) fn scroll_bottom(&mut self) {
        let scroll = ffi::ScrollViewport::new(ffi::SCROLL_BOTTOM, 0);
        unsafe { ffi::ghostty_terminal_scroll_viewport(self.t, scroll) };
        self.refresh();
    }

    /// Scrolls the screen `shift` lines up, moves the cursor with it and
    /// clears the history: what was above the screen's new top is gone.
    pub(super) fn clear_history(&mut self, shift: usize) {
        let mut bytes = String::new();
        if shift > 0 {
            bytes += &format!("\x1b[{shift}S\x1b[{shift}A");
        }
        bytes += "\x1b[3J";
        unsafe { ffi::ghostty_terminal_vt_write(self.t, bytes.as_ptr(), bytes.len()) };
        self.refresh();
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

    /// Parses `bytes` in pieces, as the terminal does.
    fn feed(grid: &mut Grid, bytes: &[u8]) {
        for piece in bytes.chunks((grid.history() + grid.rows()).saturating_sub(1).max(1)) {
            grid.advance_piece(piece, true);
        }
    }

    fn key(grid: &mut Grid, key: crate::terminal::TermKey, ctrl: bool, shift: bool) -> Option<Vec<u8>> {
        grid.encode_key(key, crate::terminal::KeyMods { ctrl, shift, ..Default::default() })
    }

    #[test]
    fn keys_encode_as_in_legacy_mode_by_default() {
        use crate::terminal::TermKey::*;
        let mut grid = Grid::new(TermSize { cols: 20, rows: 4 }, 100);
        assert_eq!(key(&mut grid, Enter, false, false).as_deref(), Some(&b"\r"[..]));
        assert_eq!(key(&mut grid, Char('a'), true, false).as_deref(), Some(&b"\x01"[..]));
        assert_eq!(key(&mut grid, Tab, false, true).as_deref(), Some(&b"\x1b[Z"[..]));
        assert_eq!(key(&mut grid, Up, false, false).as_deref(), Some(&b"\x1b[A"[..]));
        assert_eq!(key(&mut grid, Backspace, false, false).as_deref(), Some(&b"\x7f"[..]));
        let alt = crate::terminal::KeyMods { alt: true, ..Default::default() };
        assert_eq!(grid.encode_key(Enter, alt).as_deref(), Some(&b"\x1b\r"[..]));
        feed(&mut grid, b"\x1b[?1h");
        assert_eq!(key(&mut grid, Up, false, false).as_deref(), Some(&b"\x1bOA"[..]));
    }

    #[test]
    fn ctrl_enter_follows_the_programs_keyboard_mode() {
        use crate::terminal::TermKey::Enter;
        let mut grid = Grid::new(TermSize { cols: 20, rows: 4 }, 100);
        feed(&mut grid, b"\x1b[>4;2m");
        assert_eq!(key(&mut grid, Enter, true, false).as_deref(), Some(&b"\x1b[27;5;13~"[..]));
        feed(&mut grid, b"\x1b[>4;0m\x1b[>1u");
        assert_eq!(key(&mut grid, Enter, true, false).as_deref(), Some(&b"\x1b[13;5u"[..]));
        assert_eq!(key(&mut grid, Enter, false, true).as_deref(), Some(&b"\x1b[13;2u"[..]));
    }

    /// The viewport rows through grid refs, as the frame should hold them.
    fn by_refs(grid: &mut Grid) -> Vec<Vec<CellView>> {
        let top = grid.view_top();
        let frame_top = grid.frame_top.take();
        let rows = (0..grid.rows()).map(|r| grid.row_cells(top + r).into_owned()).collect();
        grid.frame_top = frame_top;
        rows
    }

    fn by_frame(grid: &Grid) -> Vec<Vec<CellView>> {
        let top = grid.view_top();
        assert_eq!(grid.frame_top, Some(top), "frame does not follow the view");
        (0..grid.rows())
            .map(|r| {
                let mut cells = grid.row_cells(top + r).into_owned();
                cells.iter_mut().for_each(|cell| cell.row = 0);
                cells
            })
            .collect()
    }

    #[test]
    fn frame_matches_grid_refs() {
        let mut grid = Grid::new(TermSize::new(20, 6), 50);
        let steps: [&dyn Fn(&mut Grid); 9] = [
            &|g| {
                feed(g, b"\x1b[1;31mred\x1b[0m \xe4\xb8\xad\xe6\x96\x87 e\xcc\x81\r\n");
            },
            &|g| {
                for i in 0..40 {
                    feed(g, format!("line {i} \x1b[42mbg\x1b[0m\r\n").as_bytes());
                }
            },
            &|g| g.scroll(7),
            &|g| {
                feed(g, b"more\r\n");
            },
            &|g| g.scroll(100),
            &|g| g.scroll(-3),
            &|g| {
                feed(g, b"\x1b[2;5Hx\x1b[44m\x1b[K\x1b[0m");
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
        feed(&mut grid, b"\x1b[1;38;5;196ma\x1b[0m e\xcc\x81 \xe4\xb8\xad\x1b]8;;http://x\x07L\x1b]8;;\x07\r\n");
        feed(&mut grid, b"\x1b[48;5;33m\x1b[K\r\n\x1b[48;2;10;200;30m\x1b[K\x1b[0m\r\n");
        // A wide char that cannot fit leaves a spacer head at the line end.
        feed(&mut grid, b"0123456789a\xe4\xb8\xad");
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
        feed(&mut grid, b"one\r\ntwo");
        assert!(matches!(grid.take_damage(), Damage::Full));
        assert!(matches!(grid.take_damage(), Damage::Rows(r) if r == Vec::new()));
        feed(&mut grid, b"\x1b[4;1Hfour");
        // The row the cursor left is dirty too.
        assert!(matches!(grid.take_damage(), Damage::Rows(r) if r == vec![1, 3]));
    }
}
