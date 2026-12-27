//! A tab's terminal session and how it is drawn with egui's painter.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};

use boo_core::settings::CursorStyle;
use boo_plugin::style::Motion;
use boo_term::{CursorShape, Modes, PromptEdit, Rgb, Session, TermSize, Terminal};
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, pos2, vec2, Color32, FontId, Galley, Painter, Shape, Stroke, StrokeKind};

use crate::keys::{Action, KeyMode};
use crate::layout::CellMetrics;
use crate::mouse::MouseProtocol;
use crate::palette::Palette;
use crate::render::{background_spans, line_spans, style_cell, text_runs, StyledCell};

pub fn color(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb.r, rgb.g, rgb.b)
}

/// One tab's running terminal; the app core owns the session.
#[derive(Clone)]
pub struct TabView {
    session: Arc<Session>,
}

impl TabView {
    pub fn new(session: Arc<Session>) -> Self {
        TabView { session }
    }

    pub fn session(&self) -> Option<&Session> {
        Some(&self.session)
    }

    /// Writes input to the program; a failed write (program gone) is dropped.
    pub fn write(&self, bytes: &[u8]) {
        if let Some(session) = self.session() {
            let _ = session.write_input(bytes);
        }
    }

    /// Writes typed input: jumps back to the live screen first, like other terminals.
    pub fn write_input(&self, bytes: &[u8]) {
        // The first key typed at a fresh prompt shows where the command line
        // starts; a lone control key (Ctrl+L, Enter) may redraw it elsewhere.
        self.before_input(!matches!(bytes, [b] if *b < 0x20 || *b == 0x7f));
        self.write(bytes);
    }

    /// Pastes `text`, bracketed by the mode when it reaches the program.
    pub fn paste_input(&self, text: &str) {
        self.before_input(true);
        if let Some(session) = self.session() {
            let _ = session.paste_input(text);
        }
    }

    fn before_input(&self, starts_line: bool) {
        if let Some(session) = self.session() {
            session.scroll_to_bottom();
        }
        if starts_line {
            self.with_terminal(|t| t.note_input());
        }
    }

    /// Whether the shell waits at a prompt with shell integration.
    pub fn at_prompt(&self) -> bool {
        self.with_terminal(|t| t.at_prompt()).unwrap_or(false)
    }

    /// The keys that put the cursor on the clicked cell of the shell's
    /// command line (viewport `row`/`col`; `after`: its right half).
    pub fn click_to_move(&self, row: usize, col: usize, after: bool, mac: bool) -> Option<Vec<u8>> {
        let edit = self.with_terminal(|t| t.click_to_move(row, col, after)).flatten()?;
        Some(self.edit_keys(edit, mac))
    }

    /// The keys that delete the selected part of the shell's command line,
    /// clearing the selection; `None` when no selection lies on it.
    pub fn take_selection_edit(&self, mac: bool) -> Option<Vec<u8>> {
        let edit = self
            .with_terminal(|t| {
                let edit = t.selection_edit()?;
                t.clear_selection();
                Some(edit)
            })
            .flatten()?;
        Some(self.edit_keys(edit, mac))
    }

    fn edit_keys(&self, edit: PromptEdit, mac: bool) -> Vec<u8> {
        let mode = self.key_mode(mac);
        let key = |key| crate::keys::encode_key(key, egui::Modifiers::NONE, mode).unwrap_or_default();
        let arrow = key(if edit.moves < 0 { egui::Key::ArrowLeft } else { egui::Key::ArrowRight });
        let mut bytes = arrow.repeat(edit.moves.unsigned_abs());
        bytes.extend(key(egui::Key::Backspace).repeat(edit.deletes));
        bytes
    }

    /// Runs `f` on the emulator, if the session started.
    pub fn with_terminal<R>(&self, f: impl FnOnce(&mut Terminal) -> R) -> Option<R> {
        let session = self.session()?;
        let terminal = session.terminal();
        let mut terminal = lock(&terminal);
        Some(f(&mut terminal))
    }

    /// Scrolls the view into history (positive) or back down.
    pub fn scroll_lines(&self, delta: i32) {
        self.with_terminal(|t| t.scroll_lines(delta));
    }

    pub fn scroll_pages(&self, delta: i32) {
        self.with_terminal(|t| t.scroll_pages(delta));
    }

    /// Runs one of the terminal's own actions (clear, prompt jumps, copy the
    /// last output); `false` for any other action.
    pub fn run_action(&self, ctx: &egui::Context, action: Action) -> bool {
        match action {
            // Swift sends Ctrl+L: the shell clears and redraws its prompt.
            Action::ClearScreen => self.write_input(b"\x0c"),
            Action::ClearScrollback => {
                self.with_terminal(Terminal::clear_scrollback);
            }
            Action::ScrollToTop => self.scroll_lines(i32::MAX / 2),
            Action::ScrollToBottom => {
                self.with_terminal(|t| t.scroll_to_bottom());
            }
            Action::JumpToPrompt { back } => {
                self.with_terminal(|t| t.scroll_to_prompt(back));
            }
            // Nothing finished yet (or no shell integration): the clipboard
            // stays and the system beeps.
            Action::CopyLastOutput => match self.with_terminal(|t| t.last_command_output()).flatten() {
                Some(text) => ctx.copy_text(text),
                None => crate::native::beep::beep(),
            },
            _ => return false,
        }
        ctx.request_repaint();
        true
    }

    pub fn selection_text(&self) -> Option<String> {
        self.session().and_then(Session::selection_text)
    }

    /// What mouse events the program asked for (none: the mouse selects).
    pub fn mouse_protocol(&self) -> MouseProtocol {
        MouseProtocol::from_modes(self.modes())
    }

    /// A full-screen program owns the screen: no history to scroll.
    pub fn alt_screen(&self) -> bool {
        self.modes().alt_screen
    }

    fn modes(&self) -> Modes {
        match self.session() {
            Some(session) => lock(&session.terminal()).modes(),
            None => Modes::default(),
        }
    }

    /// The bytes for pressing `key` with `mods`: the terminal core's
    /// encoder first, which follows the program's keyboard modes (Ctrl+Enter
    /// under Kitty flags), then Boo's own.
    pub fn encode_key(&self, key: egui::Key, mods: egui::Modifiers, mac: bool) -> Option<Vec<u8>> {
        let core = crate::keys::term_key(key, mods)
            .and_then(|(term_key, term_mods)| self.with_terminal(|t| t.encode_key(term_key, term_mods)).flatten());
        core.or_else(|| crate::keys::encode_key(key, mods, self.key_mode(mac)))
    }

    pub fn key_mode(&self, mac: bool) -> KeyMode {
        KeyMode { app_cursor: self.modes().app_cursor, mac }
    }

    pub fn bracketed_paste(&self) -> bool {
        self.modes().bracketed_paste
    }

    /// Whether pasting `text` could run commands at once: it has line breaks
    /// and the program would read them as Return.
    pub fn paste_runs(&self, text: &str) -> bool {
        text.contains(['\n', '\r']) && !self.bracketed_paste()
    }

    /// The wheel moves the cursor instead of history: a full-screen program with
    /// alternate scroll on (less, vim) gets arrow keys.
    pub fn wheel_sends_arrows(&self) -> bool {
        let modes = self.modes();
        modes.alt_screen && modes.alternate_scroll
    }

    /// Resizes the PTY when `size` differs from the current grid.
    pub fn fit(&self, size: TermSize, cell_px: (u16, u16)) {
        let Some(session) = self.session() else { return };
        let changed = {
            let terminal = session.terminal();
            let mut terminal = lock(&terminal);
            terminal.set_cell_size(cell_px.0, cell_px.1);
            terminal.size() != size
        };
        if changed {
            let _ = session.resize(size);
        }
    }
}

fn lock(terminal: &std::sync::Mutex<Terminal>) -> std::sync::MutexGuard<'_, Terminal> {
    terminal.lock().unwrap_or_else(|e| e.into_inner())
}

/// Font and colors shared by every terminal.
#[derive(Clone)]
pub struct TermStyle {
    pub font: FontId,
    /// The face bold text is drawn in; `None` when the system has no bold
    /// monospace font, and bold text is overstruck by one pixel instead.
    pub bold: Option<BoldFace>,
    pub cell: CellMetrics,
    pub palette: Palette,
    /// Offset that centres the font's row in the (pixel-snapped) cell.
    pub text_dy: f32,
    /// One physical pixel in points.
    pub pixel: f32,
    /// Added after every glyph so a run of text advances by exactly one cell
    /// per character: the cell width is snapped to pixels, the font advance not.
    pub letter_spacing: f32,
    /// Opacity of the default background. Below 1 the grid leaves it to the
    /// pane's fill, which already carries it (Swift clears Ghostty's default
    /// background the same way), so the two do not stack.
    pub background_alpha: f32,
    /// The cursor shape, unless the program picks one (DECSCUSR).
    pub cursor_shape: CursorStyle,
    /// The cursor blinks (setting `cursorBlink`): only in a focused pane,
    /// never while motion is reduced.
    pub cursor_blink: bool,
}

/// A bold monospace face, fitted to the cell grid on its own.
#[derive(Clone, Debug, PartialEq)]
pub struct BoldFace {
    pub font: FontId,
    /// [`TermStyle::letter_spacing`] for this face.
    pub letter_spacing: f32,
    /// [`TermStyle::text_dy`] for this face.
    pub text_dy: f32,
}

impl TermStyle {
    /// The font, glyph spacing and vertical offset text is laid out with,
    /// and whether it is overstruck (bold without a bold face).
    fn face(&self, bold: bool) -> (&FontId, f32, f32, bool) {
        match (&self.bold, bold) {
            (Some(face), true) => (&face.font, face.letter_spacing, face.text_dy, false),
            _ => (&self.font, self.letter_spacing, self.text_dy, bold),
        }
    }

    /// Everything besides the cells that changes how a row's text is laid out.
    fn layout_key(&self, pixels_per_point: f32) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.font.hash(&mut hasher);
        for value in [self.letter_spacing, self.text_dy, self.pixel, pixels_per_point] {
            hasher.write_u32(value.to_bits());
        }
        if let Some(face) = &self.bold {
            face.font.hash(&mut hasher);
            hasher.write_u32(face.letter_spacing.to_bits());
            hasher.write_u32(face.text_dy.to_bits());
        }
        hasher.finish()
    }
}

/// Draws a tab's grid into `rect`.
pub fn paint(painter: &Painter, rect: egui::Rect, view: &TabView, style: &TermStyle, focused: bool) {
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    // Before the lock: output read while we draw wakes the next frame.
    view.session.drawn();
    paint_terminal(&painter, rect, &mut lock(&view.session.terminal()), style, focused);
}

/// Draws why a tab has no terminal into `rect`.
pub fn paint_message(painter: &Painter, rect: egui::Rect, message: &str, style: &TermStyle) {
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    painter.text(
        rect.left_top() + vec2(8.0, 8.0),
        egui::Align2::LEFT_TOP,
        message,
        style.font.clone(),
        color(style.palette.get(9)),
    );
}

/// Where a terminal's cells land on screen.
#[derive(Clone, Copy)]
struct Grid {
    origin: egui::Pos2,
    cell: CellMetrics,
}

impl Grid {
    fn rect(&self, row: usize, col: usize, width: usize) -> egui::Rect {
        egui::Rect::from_min_size(
            pos2(self.origin.x + col as f32 * self.cell.width, self.origin.y + row as f32 * self.cell.height),
            vec2(width as f32 * self.cell.width, self.cell.height),
        )
    }
}

/// Draws the grid from the rows built in earlier frames: only rows the
/// terminal changed since ([`Terminal::row_generations`]) are styled and
/// built again, so an unchanged screen costs one copy of its shapes.
fn paint_terminal(painter: &Painter, rect: egui::Rect, term: &mut Terminal, style: &TermStyle, focused: bool) {
    let palette = style.palette.with_overrides(|index| term.color_override(index));
    let background = palette.background();
    if style.background_alpha >= 1.0 {
        painter.rect_filled(rect, 0.0, color(background));
    }
    // On a whole pixel, as the cells are: glyphs stay sharp in a pane
    // whose frame falls between pixels.
    let origin = egui::emath::GuiRounding::round_to_pixels(rect.left_top(), painter.pixels_per_point());
    let grid = Grid { origin, cell: style.cell };

    let cache = row_cache(painter.ctx());
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    cache.begin_pass(painter, style);
    let layout_key = style.layout_key(painter.pixels_per_point());
    let key = screen_key(layout_key, &palette, grid);
    let RowCache { tick, rows: texts, screens, .. } = &mut *cache;
    let tick = *tick;
    let screen = screens.entry((painter.ctx().viewport_id(), term.id())).or_default();
    screen.used = tick;
    let generations = term.row_generations().to_vec();
    if screen.key != key || screen.rows.len() != generations.len() {
        screen.key = key;
        screen.rows.clear();
        // Generation 0 is never handed out: every row is built.
        screen.rows.resize_with(generations.len(), ScreenRow::default);
    }
    let stale: Vec<usize> =
        (0..generations.len()).filter(|&row| screen.rows[row].generation != generations[row]).collect();
    if !stale.is_empty() {
        let mut build = |row: usize, cells: &[StyledCell]| {
            let shapes = row_shapes(row, cells, background, grid, style, |cells| {
                text_cache_runs(texts, tick, row_key(cells, layout_key), || {
                    text_runs(cells)
                        .into_iter()
                        .map(|run| (run.col, lay_out(painter, run.text, color(run.fg), run.bold, run.italic, style)))
                        .collect()
                })
            });
            screen.rows[row] = ScreenRow { generation: generations[row], shapes };
        };
        let mut cells: Vec<StyledCell> = Vec::with_capacity(term.size().cols as usize);
        let mut current = None;
        for view in term.cells_in_rows(stale.iter().copied()) {
            if current != Some(view.row) {
                if let Some(row) = current {
                    build(row, &cells);
                }
                cells.clear();
                current = Some(view.row);
            }
            cells.push(style_cell(&view, &palette));
        }
        if let Some(row) = current {
            build(row, &cells);
        }
    }
    for row in &screen.rows {
        painter.extend(row.shapes.iter().cloned());
    }
    drop(cache);

    paint_link_hover(painter, rect, term, grid, &palette, style);
    paint_cursor(painter, term, grid, &palette, style, focused);
    if focused {
        let (row, col) = term.cursor();
        request_ime(painter.ctx(), rect, grid.rect(row, col, 1));
    }
}

/// Turns the input method on while a terminal holds the keyboard. Without it
/// winit skips the input method, and dead keys (Option+N for `~` on macOS)
/// and composed scripts never produce text. Their result arrives as
/// `ImeEvent::Commit`. A focused text field asks for its own.
fn request_ime(ctx: &egui::Context, rect: egui::Rect, cursor: egui::Rect) {
    if ctx.memory(|m| m.focused().is_some()) {
        return;
    }
    ctx.output_mut(|o| {
        o.ime.get_or_insert(egui::output::IMEOutput {
            purpose: egui::IMEPurpose::Terminal,
            rect,
            cursor_rect: cursor,
            should_interrupt_composition: false,
        });
    });
}

/// Underlines the link under the pointer while Cmd (Ctrl elsewhere) is held,
/// an OSC 8 hyperlink or a URL in the text, and shows the pointing hand.
/// Drawn over the cached rows, so hovering never rebuilds one.
fn paint_link_hover(
    painter: &Painter,
    rect: egui::Rect,
    term: &Terminal,
    grid: Grid,
    palette: &Palette,
    style: &TermStyle,
) {
    let ctx = painter.ctx();
    let (pos, command) = ctx.input(|i| (i.pointer.hover_pos(), i.modifiers.command));
    let Some(pos) = pos.filter(|pos| command && rect.contains(*pos) && painter.clip_rect().contains(*pos)) else {
        return;
    };
    // Not under a popup or another window.
    if ctx.layer_id_at(pos).is_some_and(|layer| layer != painter.layer_id() && layer.order != egui::Order::Background) {
        return;
    }
    let row = ((pos.y - grid.origin.y) / grid.cell.height).floor().max(0.0) as usize;
    let col = ((pos.x - grid.origin.x) / grid.cell.width).floor().max(0.0) as usize;
    let mut runs = term.hyperlink_runs(row, col);
    if runs.is_empty() {
        let cells = term.screen_row(term.viewport_top() + row);
        if let Some((_, span)) = crate::quick_select::url_span_at(&cells, col) {
            runs.push((row, span.start, span.end));
        }
    }
    if runs.is_empty() {
        return;
    }
    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    let stroke = Stroke::new(1.0, color(palette.foreground()));
    for (row, start, end) in runs {
        let r = grid.rect(row, start, end - start);
        let y = r.bottom() - style.pixel.max(1.0);
        painter.line_segment([pos2(r.left(), y), pos2(r.right(), y)], stroke);
    }
}

/// How long the cursor stays on, and off, while it blinks.
const BLINK_SECS: f32 = 0.6;

/// When a terminal's cursor last moved or its screen changed: a blink
/// starts over from there, so the cursor shows while things happen.
#[derive(Clone, Copy)]
struct Blink {
    generation: u64,
    cursor: (usize, usize),
    since: f64,
}

/// Whether a blinking cursor shows this frame; asks for the frame where it
/// flips next, and no other.
fn blink_on(ctx: &egui::Context, term: &Terminal) -> bool {
    let period = f64::from(Motion::secs(ctx, BLINK_SECS));
    if period <= 0.0 {
        return true;
    }
    let now = ctx.input(|i| i.time);
    let id = egui::Id::unique(("boo-cursor-blink", term.id()));
    let (generation, cursor) = (term.generation(), term.cursor());
    let since = match ctx.data(|d| d.get_temp::<Blink>(id)) {
        Some(blink) if blink.generation == generation && blink.cursor == cursor && blink.since <= now => blink.since,
        _ => now,
    };
    ctx.data_mut(|d| d.insert_temp(id, Blink { generation, cursor, since }));
    let phase = ((now - since) / period).floor();
    let next = since + (phase + 1.0) * period;
    ctx.request_repaint_after(std::time::Duration::from_secs_f64((next - now).max(0.001)));
    (phase as u64).is_multiple_of(2)
}

/// The cursor shape a setting stands for.
fn setting_shape(style: CursorStyle) -> CursorShape {
    match style {
        CursorStyle::Block => CursorShape::Block,
        CursorStyle::Beam => CursorShape::Beam,
        CursorStyle::Underline => CursorShape::Underline,
        CursorStyle::BlockOutline => CursorShape::HollowBlock,
    }
}

fn paint_cursor(
    painter: &Painter,
    term: &mut Terminal,
    grid: Grid,
    palette: &Palette,
    style: &TermStyle,
    focused: bool,
) {
    if !term.modes().show_cursor {
        return;
    }
    // A program that picked a cursor (vim's beam in insert mode) wins over the setting.
    let program = term.cursor_style();
    let shape = program.map_or(setting_shape(style.cursor_shape), |p| p.shape);
    let blinks = style.cursor_blink && program.is_none_or(|p| p.blinking);
    if shape == CursorShape::Hidden || (focused && blinks && !blink_on(painter.ctx(), term)) {
        return;
    }
    // Already shifted by the scroll offset; off screen there is no cell.
    let (cursor_row, cursor_col) = term.cursor();
    let Some(under) = term.cell(cursor_row, cursor_col).map(|view| style_cell(&view, palette)) else { return };
    let cursor_rect = grid.rect(cursor_row, cursor_col, if under.wide { 2 } else { 1 });
    let cursor_color = color(palette.cursor());
    // Beam and underline: two pixels, at least one point.
    let thin = (style.pixel * 2.0).max(1.0);
    match shape {
        _ if !focused => {
            painter.rect_stroke(cursor_rect, 0.0, Stroke::new(1.0, cursor_color), StrokeKind::Inside);
        }
        CursorShape::Beam => {
            let bar = egui::Rect::from_min_size(cursor_rect.left_top(), vec2(thin, cursor_rect.height()));
            painter.rect_filled(bar, 0.0, cursor_color);
        }
        CursorShape::Underline => {
            let bar = egui::Rect::from_min_max(pos2(cursor_rect.left(), cursor_rect.bottom() - thin), cursor_rect.max);
            painter.rect_filled(bar, 0.0, cursor_color);
        }
        CursorShape::HollowBlock => {
            painter.rect_stroke(cursor_rect, 0.0, Stroke::new(1.0, cursor_color), StrokeKind::Inside);
        }
        _ => {
            painter.rect_filled(cursor_rect, 0.0, cursor_color);
            if !under.blank && under.c != ' ' {
                let text = std::iter::once(under.c).chain(under.zerowidth.iter().copied()).collect();
                let mut shapes = Vec::new();
                lay_out(painter, text, color(under.bg), under.bold, under.italic, style).push(
                    &mut shapes,
                    cursor_rect.left_top(),
                    style.pixel,
                );
                painter.extend(shapes);
            }
        }
    }
}

/// The shapes of one row: backgrounds, text (from `runs`, the row's laid
/// out text) and underline and strikeout lines.
fn row_shapes(
    row: usize,
    cells: &[StyledCell],
    background: Rgb,
    grid: Grid,
    style: &TermStyle,
    runs: impl FnOnce(&[StyledCell]) -> Arc<[(usize, LaidOut)]>,
) -> Vec<Shape> {
    let mut shapes = Vec::new();
    for span in background_spans(cells, background) {
        shapes.push(Shape::rect_filled(grid.rect(row, span.col, span.width), 0.0, color(span.color)));
    }
    for cell in cells.iter().filter(|c| !c.blank && crate::render::powerline::is_sprite(c.c)) {
        let rect = grid.rect(row, cell.col, 1);
        shapes.extend(crate::render::powerline::shapes(cell.c, rect, color(cell.fg), 1.0));
    }
    for (col, text) in runs(cells).iter() {
        text.push(&mut shapes, grid.rect(row, *col, 1).left_top(), style.pixel);
    }
    let y_under = grid.origin.y + (row + 1) as f32 * grid.cell.height - style.pixel.max(1.0);
    for span in line_spans(cells, |c| c.underline && !c.blank) {
        let r = grid.rect(row, span.col, span.width);
        shapes.push(Shape::line_segment(
            [pos2(r.left(), y_under), pos2(r.right(), y_under)],
            Stroke::new(1.0, color(span.color)),
        ));
    }
    let y_strike = grid.origin.y + row as f32 * grid.cell.height + grid.cell.height / 2.0;
    for span in line_spans(cells, |c| c.strike && !c.blank) {
        let r = grid.rect(row, span.col, span.width);
        shapes.push(Shape::line_segment(
            [pos2(r.left(), y_strike), pos2(r.right(), y_strike)],
            Stroke::new(1.0, color(span.color)),
        ));
    }
    shapes
}

/// What every row of a screen depends on besides its cells: the text
/// layout, the colors and where the grid sits.
fn screen_key(layout_key: u64, palette: &Palette, grid: Grid) -> u64 {
    let mut hasher = ahash::AHasher::default();
    hasher.write_u64(layout_key);
    for index in 0..crate::palette::COUNT {
        let c = palette.get(index);
        hasher.write_u32(u32::from(c.r) | u32::from(c.g) << 8 | u32::from(c.b) << 16);
    }
    for value in [grid.origin.x, grid.origin.y, grid.cell.width, grid.cell.height] {
        hasher.write_u32(value.to_bits());
    }
    hasher.finish()
}

/// A run of text laid out for a cell, ready to paint at the cell's corner.
struct LaidOut {
    galley: Arc<Galley>,
    color: Color32,
    /// Down from the cell's top to the text's.
    dy: f32,
    /// Drawn twice, one pixel apart: bold without a bold face.
    overstrike: bool,
}

impl LaidOut {
    fn push(&self, shapes: &mut Vec<Shape>, cell_top_left: egui::Pos2, pixel: f32) {
        if self.galley.is_empty() {
            return;
        }
        let pos = cell_top_left + vec2(0.0, self.dy);
        if self.overstrike {
            shapes.push(Shape::galley(pos + vec2(pixel, 0.0), self.galley.clone(), self.color));
        }
        shapes.push(Shape::galley(pos, self.galley.clone(), self.color));
    }
}

fn lay_out(painter: &Painter, text: String, fg: Color32, bold: bool, italic: bool, style: &TermStyle) -> LaidOut {
    let (font, letter_spacing, dy, overstrike) = style.face(bold);
    let format = TextFormat {
        font_id: font.clone(),
        color: fg,
        italics: italic,
        extra_letter_spacing: letter_spacing,
        ..TextFormat::default()
    };
    let galley = painter.fonts_mut(|fonts| fonts.layout_job(LayoutJob::single_section(text, format)));
    LaidOut { galley, color: fg, dy, overstrike }
}

/// What a row's text looks like: the position, characters, color and
/// text attributes of every cell that draws a glyph, on top of `layout_key`.
/// Spaces and spacer cells draw none and stay out of it, as do backgrounds,
/// underlines and strikeouts: those are drawn from the cells each frame.
fn row_key(cells: &[StyledCell], layout_key: u64) -> u64 {
    let mut hasher = ahash::AHasher::default();
    hasher.write_u64(layout_key);
    for cell in cells.iter().filter(|c| !c.blank && (c.c != ' ' || !c.zerowidth.is_empty())) {
        let fg = u32::from(cell.fg.r) | u32::from(cell.fg.g) << 8 | u32::from(cell.fg.b) << 16;
        let flags =
            u32::from(cell.bold) | u32::from(cell.italic) << 1 | u32::from(cell.wide) << 2 | u32::from(cell.blank) << 3;
        hasher.write_u64(cell.col as u64);
        hasher.write_u64(u64::from(cell.c as u32) | u64::from(fg | flags << 24) << 32);
        hasher.write_usize(cell.zerowidth.len());
        for c in &cell.zerowidth {
            hasher.write_u32(*c as u32);
        }
    }
    hasher.finish()
}

/// Passes a row's text stays cached without being drawn: a few frames of
/// each open viewport (main window, detached panes, quick terminal).
const ROW_KEEP_PASSES: u64 = 8;

/// The laid-out text runs of the rows on screen, by [`row_key`]: a row that
/// did not change is drawn from its galleys without building, hashing and
/// looking up a layout job per run. Shared by every terminal of the app.
#[derive(Default)]
struct RowCache {
    /// Counts viewport passes that drew a terminal.
    tick: u64,
    /// The last pass seen per viewport.
    passes: HashMap<egui::ViewportId, u64>,
    /// A galley egui lays out from its own cache each pass, per viewport.
    probes: HashMap<egui::ViewportId, Arc<Galley>>,
    rows: HashMap<u64, CachedRow>,
    /// Each terminal's rows as shapes, per viewport.
    screens: HashMap<(egui::ViewportId, u64), Screen>,
}

/// A terminal's rows as last drawn in one viewport.
#[derive(Default)]
struct Screen {
    /// The pass that drew it last.
    used: u64,
    /// [`screen_key`] of the rows.
    key: u64,
    rows: Vec<ScreenRow>,
}

#[derive(Default)]
struct ScreenRow {
    /// The terminal's row generation the shapes show; 0 for none.
    generation: u64,
    shapes: Vec<Shape>,
}

struct CachedRow {
    used: u64,
    runs: Arc<[(usize, LaidOut)]>,
}

fn row_cache(ctx: &egui::Context) -> Arc<Mutex<RowCache>> {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<RowCache>>>(egui::Id::unique("boo-term-rows")).clone())
}

impl RowCache {
    /// Once per viewport pass: drops rows not drawn lately, and every row
    /// when egui dropped its own galleys (a new font atlas, scale or fonts):
    /// ours point into the old atlas then. egui returns the same galley for
    /// the probe while its cache keeps it, a new one after it was dropped.
    fn begin_pass(&mut self, painter: &Painter, style: &TermStyle) {
        let ctx = painter.ctx();
        let viewport = ctx.viewport_id();
        let pass = ctx.cumulative_pass_nr();
        if self.passes.insert(viewport, pass) == Some(pass) {
            return;
        }
        self.tick += 1;
        let probe = painter.fonts_mut(|fonts| {
            fonts.layout_job(LayoutJob::simple_singleline("M".into(), style.font.clone(), Color32::WHITE))
        });
        if self.probes.insert(viewport, probe.clone()).is_some_and(|last| !Arc::ptr_eq(&last, &probe)) {
            self.rows.clear();
            self.screens.clear();
        }
        let tick = self.tick;
        self.rows.retain(|_, row| row.used + ROW_KEEP_PASSES >= tick);
        self.screens.retain(|_, screen| screen.used + ROW_KEEP_PASSES >= tick);
    }
}

/// The laid-out text runs of a row from `rows`, laid out when missing.
fn text_cache_runs(
    rows: &mut HashMap<u64, CachedRow>,
    tick: u64,
    key: u64,
    lay_out: impl FnOnce() -> Vec<(usize, LaidOut)>,
) -> Arc<[(usize, LaidOut)]> {
    let row = rows.entry(key).or_insert_with(|| CachedRow { used: tick, runs: lay_out().into() });
    row.used = tick;
    row.runs.clone()
}

#[cfg(test)]
mod bench;
