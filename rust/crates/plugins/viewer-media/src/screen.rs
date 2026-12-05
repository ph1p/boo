//! Paints a boo-term grid with egui shapes.

use boo_plugin::egui::text::{ByteIndex, LayoutJob, TextFormat};
use boo_plugin::egui::{Color32, FontId, Painter, Pos2, Rect, Stroke, Vec2};
use boo_plugin::Theme;
use boo_term::{CellView, Color, Flags, NamedColor, Terminal};

/// Colour of xterm 256-colour palette entry `index`, with the first 16
/// taken from the theme.
pub fn indexed(index: u8, theme: &Theme) -> Color32 {
    match index {
        0..=15 => theme.ansi[index as usize],
        16..=231 => {
            let i = index - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
            Color32::from_rgb(level(i / 36), level((i / 6) % 6), level(i % 6))
        }
        _ => {
            let v = 8 + 10 * (index - 232);
            Color32::from_rgb(v, v, v)
        }
    }
}

/// Resolves a cell colour; `None` means the default background (not painted).
pub fn resolve(color: Color, theme: &Theme, foreground: bool) -> Option<Color32> {
    match color {
        Color::Spec(rgb) => Some(Color32::from_rgb(rgb.r, rgb.g, rgb.b)),
        Color::Indexed(i) => Some(indexed(i, theme)),
        Color::Named(named) => match named {
            NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::Cursor => Some(theme.foreground),
            NamedColor::DimForeground => Some(theme.muted),
            NamedColor::Background => foreground.then_some(theme.background),
            other => {
                let n = other as usize;
                if n < 16 {
                    Some(theme.ansi[n])
                } else {
                    // Dim black..white follow the brights in alacritty's numbering.
                    let base = n.saturating_sub(NamedColor::DimBlack as usize).min(7);
                    Some(theme.ansi[base].gamma_multiply(0.66))
                }
            }
        },
    }
}

/// Foreground and optional background of `cell`, after inverse, dim and hidden.
pub fn cell_colors(cell: &CellView, theme: &Theme) -> (Color32, Option<Color32>) {
    let mut fg = resolve(cell.fg, theme, true).unwrap_or(theme.foreground);
    let mut bg = resolve(cell.bg, theme, false);
    if cell.flags.contains(Flags::INVERSE) {
        let old_bg = bg.unwrap_or(theme.background);
        bg = Some(fg);
        fg = old_bg;
    }
    if cell.flags.contains(Flags::DIM) {
        fg = fg.gamma_multiply(0.6);
    }
    if cell.flags.contains(Flags::HIDDEN) {
        fg = bg.unwrap_or(theme.background);
    }
    (fg, bg)
}

/// Point size for a `cols` x `rows` grid to fit `space`, at most `max`.
pub fn fit_font(space: Vec2, cols: u16, rows: u16, cell_at_one: Vec2, max: f32) -> f32 {
    let w = space.x / (f32::from(cols.max(1)) * cell_at_one.x);
    let h = space.y / (f32::from(rows.max(1)) * cell_at_one.y);
    w.min(h).clamp(4.0, max)
}

/// Draws the visible screen of `term` with its top-left at `origin`.
pub fn paint(painter: &Painter, term: &Terminal, origin: Pos2, cell: Vec2, font: &FontId, theme: &Theme) {
    let size = term.size();
    let grid = Rect::from_min_size(origin, Vec2::new(cell.x * f32::from(size.cols), cell.y * f32::from(size.rows)));
    painter.rect_filled(grid, 0.0, theme.background);
    let mut row_jobs: Vec<LayoutJob> = (0..size.rows).map(|_| LayoutJob::default()).collect();
    for view in term.cells() {
        let Some(job) = row_jobs.get_mut(view.row) else { continue };
        if view.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let (fg, bg) = cell_colors(&view, theme);
        let width = if view.flags.contains(Flags::WIDE_CHAR) { 2.0 } else { 1.0 };
        if let Some(bg) = bg {
            let min = origin + Vec2::new(view.col as f32 * cell.x, view.row as f32 * cell.y);
            painter.rect_filled(Rect::from_min_size(min, Vec2::new(cell.x * width, cell.y)), 0.0, bg);
        }
        let mut text = String::new();
        text.push(if view.c == '\0' || view.c == '\t' { ' ' } else { view.c });
        text.extend(view.zerowidth.iter());
        let underline = if view.flags.intersects(Flags::ALL_UNDERLINES) { Stroke::new(1.0, fg) } else { Stroke::NONE };
        let strike = if view.flags.contains(Flags::STRIKEOUT) { Stroke::new(1.0, fg) } else { Stroke::NONE };
        let format = TextFormat {
            font_id: font.clone(),
            color: fg,
            italics: view.flags.contains(Flags::ITALIC),
            underline,
            strikethrough: strike,
            line_height: Some(cell.y),
            ..Default::default()
        };
        // Join runs of the same look; a new section costs more than a char.
        match job.sections.last() {
            Some(last) if last.format == format && width == 1.0 => {
                job.text.push_str(&text);
                if let Some(last) = job.sections.last_mut() {
                    last.byte_range.end = ByteIndex(job.text.len());
                }
            }
            _ => job.append(&text, 0.0, format),
        }
    }
    for (row, job) in row_jobs.into_iter().enumerate() {
        if job.text.trim().is_empty() {
            continue;
        }
        let galley = painter.layout_job(job);
        painter.galley(origin + Vec2::new(0.0, row as f32 * cell.y), galley, theme.foreground);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_term::Rgb;

    #[test]
    fn palette() {
        let theme = Theme::default();
        assert_eq!(indexed(3, &theme), theme.ansi[3]);
        assert_eq!(indexed(16, &theme), Color32::from_rgb(0, 0, 0));
        assert_eq!(indexed(231, &theme), Color32::from_rgb(255, 255, 255));
        assert_eq!(indexed(196, &theme), Color32::from_rgb(255, 0, 0));
        assert_eq!(indexed(232, &theme), Color32::from_rgb(8, 8, 8));
        assert_eq!(indexed(255, &theme), Color32::from_rgb(238, 238, 238));
        assert_eq!(resolve(Color::Named(NamedColor::Background), &theme, false), None);
        assert_eq!(resolve(Color::Named(NamedColor::Red), &theme, true), Some(theme.ansi[1]));
        assert_eq!(resolve(Color::Spec(Rgb { r: 1, g: 2, b: 3 }), &theme, true), Some(Color32::from_rgb(1, 2, 3)));
    }

    #[test]
    fn terminal_cells_take_sgr_colors() {
        let theme = Theme::default();
        let mut term = Terminal::new(boo_term::TermSize::new(10, 2), 0);
        term.feed(b"\x1b[31mA\x1b[7mB\x1b[0m");
        let cells: Vec<CellView> = term.cells().take(2).collect();
        assert_eq!(cell_colors(&cells[0], &theme), (theme.ansi[1], None));
        assert_eq!(cell_colors(&cells[1], &theme), (theme.background, Some(theme.ansi[1])));
        assert_eq!(fit_font(Vec2::new(800.0, 1000.0), 80, 24, Vec2::new(0.6, 1.2), 20.0), 800.0 / 48.0);
    }
}
