//! What a pane shows over its terminal while it is scrolled into history: a
//! track at the right edge with the view's place and a mark for each command
//! that failed, and a header with the command whose output fills the top of
//! the view (setting `commandHeader`).
//!
//! The thumb drags, a press on the track goes there, one on a mark or on the
//! header goes to that command's prompt.

use boo_core::Id;
use boo_plugin::style::{Radius, Space, Type};
use boo_term::{CommandAbove, Terminal};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, Rect, Sense, Stroke};

use super::Tokens;
use crate::term_view::{color, TabView, TermStyle};

/// The track's width, all of it takes the pointer.
const TRACK: f32 = 10.0;
/// The thumb's width, and while the pointer is on the track.
const THUMB: f32 = 4.0;
const THUMB_HOVERED: f32 = 6.0;
/// The shortest thumb.
const THUMB_MIN: f32 = 24.0;
/// A failed command's mark.
const MARK_HEIGHT: f32 = 2.0;
/// How far from a mark a press still counts as on it.
const MARK_REACH: f32 = 3.0;

/// The part of a terminal this draws.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Scrollback {
    /// The screen row at the top of the view.
    top: usize,
    history: usize,
    /// History and screen together.
    rows: usize,
    /// The prompts of failed commands.
    failed: Vec<usize>,
    above: Option<CommandAbove>,
}

impl Scrollback {
    /// `None` at the live screen, where there is nothing to show.
    fn read(terminal: &Terminal, header: bool) -> Option<Self> {
        if terminal.display_offset() == 0 {
            return None;
        }
        let top = terminal.viewport_top();
        Some(Self {
            top,
            history: terminal.history_size(),
            rows: terminal.screen_rows(),
            failed: terminal.failed_rows(),
            above: header.then(|| terminal.command_above(top)).flatten(),
        })
    }

    fn thumb(&self, track: Rect) -> Rect {
        let seen = (self.rows - self.history) as f32 / self.rows.max(1) as f32;
        let height = (track.height() * seen).max(THUMB_MIN).min(track.height());
        let along = self.top as f32 / self.history.max(1) as f32;
        let top = track.top() + (track.height() - height) * along;
        Rect::from_min_size(pos2(track.left(), top), vec2(track.width(), height))
    }

    /// The row at the top of the view when the thumb's top is at `y`.
    fn top_at(&self, track: Rect, y: f32) -> usize {
        let room = (track.height() - self.thumb(track).height()).max(1.0);
        (((y - track.top()) / room).clamp(0.0, 1.0) * self.history as f32).round() as usize
    }

    fn mark_y(&self, track: Rect, row: usize) -> f32 {
        track.top() + track.height() * row as f32 / self.rows.max(1) as f32
    }

    /// The failed command whose mark is at `y`.
    fn mark_at(&self, track: Rect, y: f32) -> Option<usize> {
        let distance = |row: usize| (self.mark_y(track, row) - y).abs();
        let nearest = self.failed.iter().copied().min_by(|&a, &b| distance(a).total_cmp(&distance(b)))?;
        (distance(nearest) <= MARK_REACH).then_some(nearest)
    }
}

/// Marks an area as this overlay: the wheel over it still scrolls.
fn passes_wheel_id(area: egui::Id) -> egui::Id {
    area.with("passes-wheel")
}

/// Whether the wheel at `pos` belongs to the terminal under it although a
/// layer is on top.
pub fn passes_wheel(ctx: &egui::Context, layer: egui::LayerId) -> bool {
    ctx.data(|d| d.get_temp::<bool>(passes_wheel_id(layer.id))).unwrap_or(false)
}

/// Draws the overlay for terminal `tab`, whose cells fill `inner` of the
/// pane's `body`, and scrolls it. True while the header covers the top row.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ctx: &egui::Context,
    body: Rect,
    inner: Rect,
    tab: Id,
    view: &TabView,
    style: &TermStyle,
    header: bool,
    tokens: &Tokens,
) -> bool {
    let Some(Some(state)) = view.with_terminal(|t| Scrollback::read(t, header)) else { return false };
    let id = egui::Id::unique(("scrollback", tab.to_string()));
    let target = draw(ctx, id, body, inner, &state, style, tokens);
    if let Some(row) = target {
        view.with_terminal(|t| t.scroll_to_row(row));
        ctx.request_repaint();
    }
    state.above.is_some()
}

/// Draws the track and the header; the row to scroll to, if any.
fn draw(
    ctx: &egui::Context,
    id: egui::Id,
    body: Rect,
    inner: Rect,
    state: &Scrollback,
    style: &TermStyle,
    tokens: &Tokens,
) -> Option<usize> {
    let track = Rect::from_min_max(
        pos2(body.right() - Space::XXS - TRACK, body.top() + Space::XS),
        pos2(body.right() - Space::XXS, body.bottom() - Space::XS),
    );
    if track.height() < 2.0 * THUMB_MIN {
        return None;
    }
    let area = |part: &str, rect: Rect| {
        let id = id.with(part);
        ctx.data_mut(|d| d.insert_temp(passes_wheel_id(id), true));
        egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(rect.min).constrain(false).fade_in(false)
    };
    let scrolled = area("track", track).show(ctx, |ui| draw_track(ui, track, state, tokens)).inner;
    let above = state.above.as_ref()?;
    let rect = Rect::from_min_max(
        pos2(body.left(), body.top()),
        pos2(track.left(), inner.top() + style.cell.height + Space::XXS),
    );
    let clicked = area("header", rect).show(ctx, |ui| draw_header(ui, rect, inner.left(), above, style, tokens)).inner;
    scrolled.or(clicked.then_some(above.prompt_row))
}

fn draw_track(ui: &mut egui::Ui, track: Rect, state: &Scrollback, tokens: &Tokens) -> Option<usize> {
    let response = ui.allocate_rect(track, Sense::click_and_drag());
    let thumb = state.thumb(track);
    // Where on the thumb the drag holds it.
    let grab_id = response.id.with("grab");
    let mut target = None;
    let pointer = response.interact_pointer_pos().map(|pos| pos.y);
    if response.drag_started() {
        let origin = ui.input(|i| i.pointer.press_origin()).map(|pos| pos.y).or(pointer);
        let grab = origin.filter(|y| thumb.y_range().contains(*y)).map_or(thumb.height() / 2.0, |y| y - thumb.top());
        ui.data_mut(|d| d.insert_temp(grab_id, grab));
    }
    if let Some(y) = pointer {
        if response.dragged() {
            let grab = ui.data(|d| d.get_temp::<f32>(grab_id)).unwrap_or(thumb.height() / 2.0);
            target = Some(state.top_at(track, y - grab));
        } else if response.clicked() {
            target = state
                .mark_at(track, y)
                .or_else(|| (!thumb.y_range().contains(y)).then(|| state.top_at(track, y - thumb.height() / 2.0)));
        }
    }
    let active = response.hovered() || response.dragged();
    let bar = |rect: Rect, width: f32| Rect::from_center_size(rect.center(), vec2(width, rect.height()));
    let width = if active { THUMB_HOVERED } else { THUMB };
    let ink = if active { tokens.text_muted } else { tokens.text_faint };
    ui.painter().rect_filled(bar(thumb, width), width / 2.0, ink.gamma_multiply(if active { 0.9 } else { 0.6 }));
    for &row in &state.failed {
        let at = pos2(track.center().x, state.mark_y(track, row));
        let mark = Rect::from_center_size(at, vec2(THUMB_HOVERED, MARK_HEIGHT));
        ui.painter().rect_filled(mark, MARK_HEIGHT / 2.0, tokens.error);
    }
    if response.hovered() && !response.dragged() {
        let on_mark = ui.input(|i| i.pointer.hover_pos()).and_then(|pos| state.mark_at(track, pos.y));
        if on_mark.is_some() {
            ui.set_cursor_icon(CursorIcon::PointingHand);
        }
    }
    target
}

/// What the header says about how the command ended.
fn status(above: &CommandAbove, tokens: &Tokens) -> Option<(String, Color32)> {
    match above.exit_code {
        None if above.running => Some(("Running".into(), tokens.text_muted)),
        Some(code) if code != 0 => Some((format!("Exit code {code}"), tokens.error)),
        _ => None,
    }
}

/// The command, in the terminal's font and on its columns. True on a click.
fn draw_header(
    ui: &mut egui::Ui,
    rect: Rect,
    text_left: f32,
    above: &CommandAbove,
    style: &TermStyle,
    tokens: &Tokens,
) -> bool {
    let response = ui.allocate_rect(rect, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let background = color(style.palette.background());
    // Blended onto the opaque background, as `text_muted` is translucent: the
    // row under the header must not show through.
    let fill = background.blend(tokens.text_muted.gamma_multiply(if response.hovered() { 0.20 } else { 0.10 }));
    let painter = ui.painter();
    painter.rect_filled(rect, Radius::corners(Radius::SM), fill);
    painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, tokens.border_pane));
    let center = rect.bottom() - Space::XXS - style.cell.height / 2.0;
    let mut right = rect.right() - Space::SM;
    if let Some((text, ink)) = status(above, tokens) {
        let placed = painter.text(pos2(right, center), Align2::RIGHT_CENTER, text, Type::CaptionStrong.font(), ink);
        right = placed.left() - Space::MD;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(above.command.clone(), style.font.clone(), tokens.text);
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - text_left).max(0.0));
    let galley = painter.layout_job(job);
    painter.galley(pos2(text_left, center - galley.size().y / 2.0), galley, tokens.text);
    response.on_hover_text(Type::Body.rich("Go to this command")).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_term::TermSize;

    /// 10 rows of screen under a failed and a running command.
    fn terminal() -> Terminal {
        let mut t = Terminal::new(TermSize::new(40, 10), 500);
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07cargo test\r\n\x1b]133;C\x07");
        (0..60).for_each(|n| t.feed(format!("line {n}\r\n").as_bytes()));
        t.feed(b"\x1b]133;D;101\x07\x1b]133;A\x07$ \x1b]133;B\x07pnpm dev\r\n\x1b]133;C\x07");
        (0..60).for_each(|n| t.feed(format!("out {n}\r\n").as_bytes()));
        t
    }

    #[test]
    fn nothing_shows_at_the_live_screen() {
        let mut t = terminal();
        assert_eq!(Scrollback::read(&t, true), None);
        t.scroll_to_row(5);
        let state = Scrollback::read(&t, true).unwrap();
        assert_eq!(state.failed, vec![0]);
        assert_eq!(state.above.as_ref().map(|a| a.command.as_str()), Some("cargo test"));
        assert_eq!(Scrollback::read(&t, false).unwrap().above, None);
    }

    #[test]
    fn the_thumb_and_the_rows_agree() {
        let mut t = terminal();
        let track = Rect::from_min_size(pos2(0.0, 10.0), vec2(TRACK, 200.0));
        for row in [0, 5, 60, t.history_size() - 1] {
            t.scroll_to_row(row);
            let state = Scrollback::read(&t, false).unwrap();
            let thumb = state.thumb(track);
            assert!(track.expand(0.01).contains_rect(thumb), "{thumb}");
            assert_eq!(state.top_at(track, thumb.top()), row);
        }
        let state = Scrollback::read(&t, false).unwrap();
        assert_eq!(state.top_at(track, -50.0), 0);
        assert_eq!(state.top_at(track, 900.0), state.history);
        assert_eq!(state.mark_at(track, 12.0), Some(0));
        assert_eq!(state.mark_at(track, 80.0), None);
    }

    /// The overlay over a failed and over a running command.
    #[test]
    #[ignore = "needs a GPU; writes PNGs"]
    fn scrollback_snapshots() {
        use super::super::snapshot::{self, Shot};
        use crate::layout::CellMetrics;
        for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
            for (part, row) in [("failed", 12), ("running", 80)] {
                let mut t = terminal();
                t.scroll_to_row(row);
                let state = Scrollback::read(&t, true).unwrap();
                let name = format!("scrollback-{part}-{suffix}");
                let shot = Shot { name: &name, theme, size: vec2(420.0, 180.0), pointer: None };
                let path = shot.render(&snapshot::model(), |ui, cx| {
                    let applied = snapshot::theme(theme).0;
                    let font = Type::MonoBody.font();
                    let (advance, row) = ui.fonts_mut(|fonts| (fonts.glyph_width(&font, 'M'), fonts.row_height(&font)));
                    let cell = CellMetrics::snapped(advance, row, 1.0);
                    let style = &TermStyle {
                        font,
                        bold: None,
                        cell,
                        palette: applied.palette.clone(),
                        text_dy: 0.0,
                        pixel: 1.0,
                        letter_spacing: cell.width - advance,
                        background_alpha: 1.0,
                        cursor_shape: boo_core::settings::CursorStyle::Block,
                        cursor_blink: false,
                    };
                    let body = ui.max_rect();
                    let inner = body.shrink(Space::MD);
                    ui.painter().rect_filled(body, 0.0, color(style.palette.background()));
                    for n in 0..10 {
                        let at = pos2(inner.left(), inner.top() + n as f32 * style.cell.height);
                        ui.painter().text(
                            at,
                            Align2::LEFT_TOP,
                            format!("line {n}"),
                            style.font.clone(),
                            cx.tokens.text,
                        );
                    }
                    draw(ui.ctx(), egui::Id::unique("shot"), body, inner, &state, style, cx.tokens);
                });
                eprintln!("{}", path.display());
            }
        }
    }
}
