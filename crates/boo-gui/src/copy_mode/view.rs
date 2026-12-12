//! Copy mode on a tab: reads the terminal, turns egui keys into
//! [`Input`]s, scrolls to the cursor and draws the cursor, selection and badge.

use boo_core::Id;
use boo_plugin::style::{Radius, Space, Type};
use eframe::egui::{self, pos2, vec2, Color32, Key, Modifiers, Painter, Stroke, StrokeKind};

use super::{CopyMode, Input, Outcome, Point};
use crate::layout::CellMetrics;
use crate::term_view::TabView;

/// What the app does after a key.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Stay,
    /// Leave copy mode; copy the text first when there is some.
    Leave(Option<String>),
}

/// Copy mode running on one tab.
pub struct CopyModeView {
    pub tab: Id,
    state: CopyMode,
    /// The view's top row when copy mode started; leaving scrolls back there.
    return_top: usize,
}

impl CopyModeView {
    /// Starts on the program's cursor when the view is at the bottom, else
    /// mid-view (like Swift).
    pub fn start(tab: Id, view: &TabView) -> Option<Self> {
        view.with_terminal(|t| {
            let top = t.viewport_top();
            let size = t.size();
            let cursor = if t.display_offset() == 0 {
                let (row, column) = t.cursor_screen_point();
                Point::new(row, column)
            } else {
                Point::new(top + size.rows as usize / 2, 0)
            };
            let state = CopyMode::new(cursor, t.screen_rows(), size.cols as usize, size.rows as usize);
            CopyModeView { tab, state, return_top: top }
        })
    }

    /// Leaves, scrolling back to where copy mode started.
    pub fn end(self, view: &TabView) {
        view.with_terminal(|t| t.scroll_to_row(self.return_top));
    }

    /// The selected text, for the Copy shortcut while in copy mode.
    pub fn selection_text(&self, view: &TabView) -> Option<String> {
        let (start, end) = self.state.range()?;
        text(view, start, end)
    }

    /// A key press. Letters arrive as text (see [`CopyModeView::text`]);
    /// everything else not listed is swallowed.
    pub fn key(&mut self, key: Key, mods: Modifiers, view: &TabView) -> Step {
        match input_for(key, mods) {
            Some(input) => self.apply(input, view),
            None => Step::Stay,
        }
    }

    /// Typed text: each character is a vi key, as the layout typed it.
    pub fn text(&mut self, typed: &str, view: &TabView) -> Step {
        for c in typed.chars() {
            if let Step::Leave(copied) = self.apply(Input::Char(c), view) {
                return Step::Leave(copied);
            }
        }
        Step::Stay
    }

    fn apply(&mut self, input: Input, view: &TabView) -> Step {
        let outcome = view
            .with_terminal(|t| {
                let size = t.size();
                self.state.resize(t.screen_rows(), size.cols as usize, size.rows as usize);
                let rows = |row: usize| t.screen_row(row);
                let outcome = self.state.handle(input, &rows);
                if let Some(top) = self.state.scroll_target(t.viewport_top(), size.rows as usize) {
                    t.scroll_to_row(top);
                }
                outcome
            })
            .unwrap_or(Outcome::Exit);
        match outcome {
            Outcome::Stay => Step::Stay,
            Outcome::Exit => Step::Leave(None),
            Outcome::Copy(start, end) => Step::Leave(text(view, start, end)),
        }
    }

    /// Draws over the terminal drawn at `inner`: `accent` fills, `ink` writes on it.
    pub fn paint(
        &self,
        painter: &Painter,
        inner: egui::Rect,
        cell: CellMetrics,
        view: &TabView,
        accent: Color32,
        ink: Color32,
    ) {
        let Some((top, view_rows)) = view.with_terminal(|t| (t.viewport_top(), t.size().rows.max(1) as usize)) else {
            return;
        };
        let painter = painter.with_clip_rect(inner.intersect(painter.clip_rect()));
        let rect = |row: usize, from: usize, to: usize| {
            egui::Rect::from_min_size(
                pos2(inner.left() + from as f32 * cell.width, inner.top() + (row - top) as f32 * cell.height),
                vec2((to + 1 - from) as f32 * cell.width, cell.height),
            )
        };
        let shown = |row: usize| row >= top && row < top + view_rows;
        let state = &self.state;

        if let Some((start, end)) = state.range() {
            let fill = accent.gamma_multiply(0.3);
            for row in start.row.max(top)..=end.row.min(top + view_rows - 1) {
                let from = if row == start.row { start.column } else { 0 };
                let to = if row == end.row { end.column } else { state.columns - 1 };
                painter.rect_filled(rect(row, from, to), 0.0, fill);
            }
        }

        if shown(state.cursor.row) {
            let cursor = rect(state.cursor.row, state.cursor.column, state.cursor.column);
            painter.rect_filled(cursor, 0.0, accent.gamma_multiply(0.45));
            painter.rect_stroke(cursor, 0.0, Stroke::new(1.0, accent), StrokeKind::Inside);
        }

        let galley = painter.layout_no_wrap(state.status(), Type::MonoCaption.font(), ink);
        let pad = vec2(Space::SM, Space::XXS);
        let size = galley.size() + pad * 2.0;
        let badge = egui::Rect::from_min_size(pos2(inner.right() - size.x - Space::MD, inner.top() + Space::SM), size);
        painter.rect_filled(badge, Radius::SM, accent);
        painter.galley(badge.min + pad, galley, ink);
    }
}

fn text(view: &TabView, start: Point, end: Point) -> Option<String> {
    view.with_terminal(|t| t.screen_text((start.row, start.column), (end.row, end.column)))
        .filter(|text| !text.is_empty())
}

/// The named keys and Ctrl+letters copy mode reads from key events.
fn input_for(key: Key, mods: Modifiers) -> Option<Input> {
    if mods.ctrl && !mods.alt && !mods.mac_cmd {
        let letter = match key {
            Key::U => 'u',
            Key::D => 'd',
            Key::B => 'b',
            Key::F => 'f',
            _ => return None,
        };
        return Some(Input::Ctrl(letter));
    }
    Some(match key {
        Key::Escape => Input::Escape,
        Key::Enter => Input::Enter,
        Key::ArrowLeft => Input::Left,
        Key::ArrowRight => Input::Right,
        Key::ArrowUp => Input::Up,
        Key::ArrowDown => Input::Down,
        Key::Home => Input::Home,
        Key::End => Input::End,
        Key::PageUp => Input::PageUp,
        Key::PageDown => Input::PageDown,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_map_to_inputs() {
        let ctrl = Modifiers { ctrl: true, ..Modifiers::NONE };
        assert_eq!(input_for(Key::U, ctrl), Some(Input::Ctrl('u')));
        assert_eq!(input_for(Key::F, ctrl), Some(Input::Ctrl('f')));
        assert_eq!(input_for(Key::X, ctrl), None);
        assert_eq!(input_for(Key::Escape, Modifiers::NONE), Some(Input::Escape));
        assert_eq!(input_for(Key::End, Modifiers::NONE), Some(Input::End));
        // Plain letters come as text, so the layout decides what they are.
        assert_eq!(input_for(Key::J, Modifiers::NONE), None);
    }
}
