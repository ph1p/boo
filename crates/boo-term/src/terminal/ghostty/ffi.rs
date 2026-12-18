//! The part of libghostty-vt's C API (`include/ghostty/vt/*.h` in the
//! Ghostty sources) that Boo uses, declared by hand. C enums are `int`;
//! only the values Boo passes or reads are named.

use std::ffi::c_void;

pub type Result = i32;
pub const SUCCESS: Result = 0;
pub const OUT_OF_SPACE: Result = -3;

pub type Terminal = *mut c_void;
pub type TrackedGridRef = *mut c_void;
pub type RenderState = *mut c_void;
/// A cell or row value, read with [`ghostty_cell_get`] / [`ghostty_row_get`].
pub type Cell = u64;
pub type Row = u64;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GString {
    pub ptr: *const u8,
    pub len: usize,
}

impl GString {
    /// # Safety
    /// `ptr` must point at `len` readable bytes (or `len` be 0).
    pub unsafe fn to_string_lossy(self) -> String {
        if self.ptr.is_null() || self.len == 0 {
            return String::new();
        }
        String::from_utf8_lossy(std::slice::from_raw_parts(self.ptr, self.len)).into_owned()
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct ColorRgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

// Points: where a cell is.
/// History and active area as one list, 0 = the oldest history row.
pub const POINT_SCREEN: i32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct PointCoordinate {
    pub x: u16,
    pub y: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union PointValue {
    pub coordinate: PointCoordinate,
    _pad: [u64; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Point {
    pub tag: i32,
    pub value: PointValue,
}

impl Point {
    pub fn new(tag: i32, x: u16, y: u32) -> Self {
        let mut value = PointValue { _pad: [0; 2] };
        value.coordinate = PointCoordinate { x, y };
        Point { tag, value }
    }
}

/// One cell, valid only until the terminal changes.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GridRef {
    pub node: *mut c_void,
    pub x: u16,
    pub y: u16,
}

impl Default for GridRef {
    fn default() -> Self {
        GridRef { node: std::ptr::null_mut(), x: 0, y: 0 }
    }
}

// Scrolling the viewport.
/// To the live screen.
pub const SCROLL_BOTTOM: i32 = 1;
/// Lines; negative goes up into history.
pub const SCROLL_DELTA: i32 = 2;

#[repr(C)]
#[derive(Clone, Copy)]
pub union ScrollValue {
    pub delta: isize,
    _pad: [u64; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ScrollViewport {
    pub tag: i32,
    pub value: ScrollValue,
}

impl ScrollViewport {
    pub fn new(tag: i32, delta: isize) -> Self {
        let mut value = ScrollValue { _pad: [0; 2] };
        value.delta = delta;
        ScrollViewport { tag, value }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Scrollbar {
    /// Rows in history and active area.
    pub total: u64,
    /// The viewport's first row, counted from the oldest history row.
    pub offset: u64,
    /// Rows in the viewport.
    pub len: u64,
}

// Terminal options (ghostty_terminal_set).
pub const OPT_USERDATA: i32 = 1;
pub const OPT_WRITE_PTY: i32 = 2;
pub const OPT_BELL: i32 = 3;
pub const OPT_SIZE: i32 = 7;
pub const OPT_TITLE_CHANGED: i32 = 6;
pub const OPT_CLIPBOARD_WRITE: i32 = 27;
pub const OPT_SCROLLBACK_MAX_BYTES: i32 = 28;
pub const OPT_SCROLLBACK_MAX_LINES: i32 = 29;
/// [`ModeConfig`]: the value a mode starts with and resets to.
pub const OPT_MODE_DEFAULT: i32 = 34;

// Terminal data (ghostty_terminal_get), with the type each one writes.
/// u16
pub const DATA_CURSOR_X: i32 = 3;
/// u16, in the active area.
pub const DATA_CURSOR_Y: i32 = 4;
/// i32: 0 primary, 1 alternate.
pub const DATA_ACTIVE_SCREEN: i32 = 6;
/// [`Scrollbar`]
pub const DATA_SCROLLBAR: i32 = 9;
/// [`GString`]
pub const DATA_TITLE: i32 = 12;
/// usize
pub const DATA_SCROLLBACK_ROWS: i32 = 15;
/// [`ColorRgb`]
pub const DATA_COLOR_FOREGROUND: i32 = 18;
pub const DATA_COLOR_BACKGROUND: i32 = 19;
pub const DATA_COLOR_CURSOR: i32 = 20;
/// [`ColorRgb`; 256]
pub const DATA_COLOR_PALETTE: i32 = 21;
pub const DATA_COLOR_FOREGROUND_DEFAULT: i32 = 22;
pub const DATA_COLOR_BACKGROUND_DEFAULT: i32 = 23;
pub const DATA_COLOR_CURSOR_DEFAULT: i32 = 24;
pub const DATA_COLOR_PALETTE_DEFAULT: i32 = 25;
/// [`ModeConfig`]; set `mode` first.
pub const DATA_MODE: i32 = 37;

pub const SCREEN_ALTERNATE: i32 = 1;

/// A mode: its number, bit 15 set for ANSI modes (DEC private modes clear).
pub type Mode = u16;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ModeConfig {
    pub mode: Mode,
    pub value: bool,
}

// Cell data (ghostty_cell_get).
/// u32, 0 for an empty cell.
#[cfg(test)]
pub const CELL_CODEPOINT: i32 = 1;
/// i32, one of `CONTENT_*`.
#[cfg(test)]
pub const CELL_CONTENT_TAG: i32 = 2;
/// i32, one of `WIDE_*`.
#[cfg(test)]
pub const CELL_WIDE: i32 = 3;
/// u16; 0 is the default style.
#[cfg(test)]
pub const CELL_STYLE_ID: i32 = 6;
/// bool
#[cfg(test)]
pub const CELL_HAS_HYPERLINK: i32 = 7;
/// u8, for a `CONTENT_BG_COLOR_PALETTE` cell.
#[cfg(test)]
pub const CELL_COLOR_PALETTE: i32 = 10;
/// [`ColorRgb`], for a `CONTENT_BG_COLOR_RGB` cell.
#[cfg(test)]
pub const CELL_COLOR_RGB: i32 = 11;

pub const CONTENT_CODEPOINT: i32 = 0;
pub const CONTENT_CODEPOINT_GRAPHEME: i32 = 1;
pub const CONTENT_BG_COLOR_PALETTE: i32 = 2;
pub const CONTENT_BG_COLOR_RGB: i32 = 3;

pub const WIDE_WIDE: i32 = 1;
pub const WIDE_SPACER_TAIL: i32 = 2;
pub const WIDE_SPACER_HEAD: i32 = 3;

// Row data (ghostty_row_get).
/// bool: the row goes on in the next one (soft wrap).
pub const ROW_WRAP: i32 = 1;

// Styles.
pub const STYLE_COLOR_NONE: u8 = 0;
pub const STYLE_COLOR_PALETTE: u8 = 1;
pub const STYLE_COLOR_RGB: u8 = 2;

#[repr(C)]
#[derive(Clone, Copy)]
pub union StyleColorValue {
    pub palette: u8,
    pub rgb: ColorRgb,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StyleColor {
    pub tag: u8,
    pub value: StyleColorValue,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Style {
    pub fg_color: StyleColor,
    pub bg_color: StyleColor,
    pub underline_color: StyleColor,
    pub flags: u16,
    pub reserved: u16,
}

pub const STYLE_BOLD: u16 = 1 << 0;
pub const STYLE_ITALIC: u16 = 1 << 1;
pub const STYLE_FAINT: u16 = 1 << 2;
pub const STYLE_INVERSE: u16 = 1 << 4;
pub const STYLE_INVISIBLE: u16 = 1 << 5;
pub const STYLE_STRIKETHROUGH: u16 = 1 << 6;
/// The underline kind sits in bits 8-10.
pub const STYLE_UNDERLINE_SHIFT: u16 = 8;
pub const UNDERLINE_SINGLE: u16 = 1;
pub const UNDERLINE_DOUBLE: u16 = 2;
pub const UNDERLINE_CURLY: u16 = 3;
pub const UNDERLINE_DOTTED: u16 = 4;
pub const UNDERLINE_DASHED: u16 = 5;

// Effects: callbacks the terminal calls while parsing.
pub type WritePtyFn = unsafe extern "C" fn(Terminal, *mut c_void, *const u8, usize);
pub type BellFn = unsafe extern "C" fn(Terminal, *mut c_void);
pub type TitleChangedFn = unsafe extern "C" fn(Terminal, *mut c_void);
pub type SizeFn = unsafe extern "C" fn(Terminal, *mut c_void, *mut SizeReport) -> bool;
pub type ClipboardWriteFn = unsafe extern "C" fn(Terminal, *mut c_void, *const ClipboardWrite);

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SizeReport {
    pub rows: u16,
    pub columns: u16,
    pub cell_width: u32,
    pub cell_height: u32,
}

pub const CLIPBOARD_STANDARD: i32 = 0;

#[repr(C)]
pub struct ClipboardContent {
    pub mime: GString,
    pub data: GString,
}

#[repr(C)]
pub struct ClipboardWriteReply {
    pub size: usize,
    pub result: i32,
    pub remember: bool,
}

pub const CLIPBOARD_WRITE_SUCCESS: i32 = 0;

#[repr(C)]
pub struct ClipboardWrite {
    pub location: i32,
    pub contents: *const ClipboardContent,
    pub contents_len: usize,
    pub name: GString,
    pub granted: bool,
    pub can_remember: bool,
    pub ctx: *const c_void,
    pub reply: Option<unsafe extern "C" fn(*const ClipboardWrite, *const ClipboardWriteReply)>,
}

// Render state: the viewport rows as of its last update, with what changed.
pub type RowIterator = *mut c_void;
pub type RowCells = *mut c_void;

/// `GhosttyRenderStateDirty`
pub const RENDER_DIRTY_FULL: i32 = 2;

/// Option of `ghostty_render_state_set`: i32, one of the `RENDER_DIRTY_*`
pub const RENDER_OPT_DIRTY: i32 = 1;

/// i32, one of the `RENDER_DIRTY_*`
pub const RENDER_DIRTY: i32 = 3;
/// [`RowIterator`], filled for the rows of the last update
pub const RENDER_ROW_ITERATOR: i32 = 4;
pub const RENDER_CURSOR_VISUAL_STYLE: i32 = 10;
pub const RENDER_CURSOR_BLINKING: i32 = 12;

/// [`RowCells`], filled for the current row
pub const RENDER_ROW_CELLS: i32 = 3;
/// [`CellsView`]: the row's raw cells, valid until the next update
pub const RENDER_ROW_CELLS_RAW: i32 = 5;

/// A borrowed run of raw cells (`GhosttyCellsView`).
#[repr(C)]
pub struct CellsView {
    pub ptr: *const Cell,
    pub len: usize,
}

/// [`Style`]
pub const RENDER_CELL_STYLE: i32 = 2;
/// [`CodepointBuffer`]
pub const RENDER_CELL_GRAPHEMES: i32 = 4;

#[repr(C)]
pub struct CodepointBuffer {
    pub ptr: *mut u32,
    pub cap: usize,
    /// Set to every codepoint of the cell, whether or not they fit.
    pub len: usize,
}

pub const CURSOR_BAR: i32 = 0;
pub const CURSOR_BLOCK: i32 = 1;
pub const CURSOR_UNDERLINE: i32 = 2;
pub const CURSOR_BLOCK_HOLLOW: i32 = 3;

extern "C" {
    pub fn ghostty_terminal_new(alloc: *const c_void, out: *mut Terminal, cols: u16, rows: u16) -> Result;
    pub fn ghostty_terminal_free(t: Terminal);
    pub fn ghostty_terminal_resize(t: Terminal, cols: u16, rows: u16, cell_w: u32, cell_h: u32) -> Result;
    pub fn ghostty_terminal_set(t: Terminal, option: i32, value: *const c_void) -> Result;
    pub fn ghostty_terminal_vt_write(t: Terminal, data: *const u8, len: usize);
    pub fn ghostty_terminal_scroll_viewport(t: Terminal, scroll: ScrollViewport) -> Result;
    pub fn ghostty_terminal_get(t: Terminal, data: i32, out: *mut c_void) -> Result;
    pub fn ghostty_terminal_grid_ref(t: Terminal, point: Point, out: *mut GridRef) -> Result;
    pub fn ghostty_terminal_grid_ref_track(t: Terminal, point: Point, out: *mut TrackedGridRef) -> Result;

    pub fn ghostty_tracked_grid_ref_free(r: TrackedGridRef);
    pub fn ghostty_tracked_grid_ref_point(r: TrackedGridRef, tag: i32, out: *mut PointCoordinate) -> Result;

    pub fn ghostty_grid_ref_cell(r: *const GridRef, out: *mut Cell) -> Result;
    pub fn ghostty_grid_ref_row(r: *const GridRef, out: *mut Row) -> Result;
    pub fn ghostty_grid_ref_graphemes(r: *const GridRef, buf: *mut u32, len: usize, written: *mut usize) -> Result;
    pub fn ghostty_grid_ref_hyperlink_uri(r: *const GridRef, buf: *mut u8, len: usize, written: *mut usize) -> Result;
    pub fn ghostty_grid_ref_style(r: *const GridRef, out: *mut Style) -> Result;

    #[cfg(test)]
    pub fn ghostty_cell_get(cell: Cell, data: i32, out: *mut c_void) -> Result;
    pub fn ghostty_row_get(row: Row, data: i32, out: *mut c_void) -> Result;

    pub fn ghostty_render_state_new(alloc: *const c_void, out: *mut RenderState) -> Result;
    pub fn ghostty_render_state_free(state: RenderState);
    pub fn ghostty_render_state_update(state: RenderState, t: Terminal) -> Result;
    pub fn ghostty_render_state_get(state: RenderState, data: i32, out: *mut c_void) -> Result;
    pub fn ghostty_render_state_clean(state: RenderState) -> Result;
    pub fn ghostty_render_state_set(state: RenderState, option: i32, value: *const c_void) -> Result;

    pub fn ghostty_render_state_row_iterator_new(alloc: *const c_void, out: *mut RowIterator) -> Result;
    pub fn ghostty_render_state_row_iterator_free(it: RowIterator);
    pub fn ghostty_render_state_row_iterator_next_dirty(it: RowIterator, y: *mut u16) -> bool;
    pub fn ghostty_render_state_row_get(it: RowIterator, data: i32, out: *mut c_void) -> Result;

    pub fn ghostty_render_state_row_cells_new(alloc: *const c_void, out: *mut RowCells) -> Result;
    pub fn ghostty_render_state_row_cells_free(cells: RowCells);
    pub fn ghostty_render_state_row_cells_select(cells: RowCells, x: u16) -> Result;
    pub fn ghostty_render_state_row_cells_get(cells: RowCells, data: i32, out: *mut c_void) -> Result;
}

// Key encoding (`vt/key/encoder.h`, `vt/key/event.h`).

pub type KeyEncoder = *mut c_void;
pub type KeyEvent = *mut c_void;

pub const KEY_ENCODER_OPT_MACOS_OPTION_AS_ALT: i32 = 7;
pub const OPTION_AS_ALT_TRUE: i32 = 1;

pub const KEY_ACTION_PRESS: i32 = 1;

pub const MOD_SHIFT: u16 = 1 << 0;
pub const MOD_CTRL: u16 = 1 << 1;
pub const MOD_ALT: u16 = 1 << 2;
pub const MOD_SUPER: u16 = 1 << 3;

/// `GhosttyKey`: W3C key codes, numbered as in `event.h`.
pub const KEY_DIGIT_0: i32 = 6;
pub const KEY_A: i32 = 20;
pub const KEY_BACKSPACE: i32 = 53;
pub const KEY_ENTER: i32 = 58;
pub const KEY_SPACE: i32 = 63;
pub const KEY_TAB: i32 = 64;
pub const KEY_DELETE: i32 = 68;
pub const KEY_END: i32 = 69;
pub const KEY_HOME: i32 = 71;
pub const KEY_INSERT: i32 = 72;
pub const KEY_PAGE_DOWN: i32 = 73;
pub const KEY_PAGE_UP: i32 = 74;
pub const KEY_ARROW_DOWN: i32 = 75;
pub const KEY_ARROW_LEFT: i32 = 76;
pub const KEY_ARROW_RIGHT: i32 = 77;
pub const KEY_ARROW_UP: i32 = 78;
pub const KEY_ESCAPE: i32 = 120;
pub const KEY_F1: i32 = 121;

extern "C" {
    pub fn ghostty_key_encoder_new(alloc: *const c_void, out: *mut KeyEncoder) -> Result;
    pub fn ghostty_key_encoder_free(encoder: KeyEncoder);
    pub fn ghostty_key_encoder_set(encoder: KeyEncoder, option: i32, value: *const c_void) -> Result;
    pub fn ghostty_key_encoder_set_from_terminal(encoder: KeyEncoder, t: Terminal) -> Result;
    pub fn ghostty_key_encoder_encode(
        encoder: KeyEncoder,
        event: KeyEvent,
        buf: *mut u8,
        len: usize,
        written: *mut usize,
    ) -> Result;
    pub fn ghostty_key_event_new(alloc: *const c_void, out: *mut KeyEvent) -> Result;
    pub fn ghostty_key_event_free(event: KeyEvent);
    pub fn ghostty_key_event_set_action(event: KeyEvent, action: i32) -> Result;
    pub fn ghostty_key_event_set_key(event: KeyEvent, key: i32) -> Result;
    pub fn ghostty_key_event_set_mods(event: KeyEvent, mods: u16) -> Result;
    pub fn ghostty_key_event_set_utf8(event: KeyEvent, utf8: GString) -> Result;
    pub fn ghostty_key_event_set_unshifted_codepoint(event: KeyEvent, codepoint: u32) -> Result;
}
