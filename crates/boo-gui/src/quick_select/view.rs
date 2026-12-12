//! Quick select on a tab: reads the visible rows, turns egui keys and text
//! into [`Input`]s and draws the labels over the terminal.

use boo_core::Id;
use boo_plugin::style::Radius;
use eframe::egui::{self, pos2, vec2, Color32, FontId, Key, Painter};

use super::{matches_marked, Input, Outcome, Picker};
use crate::layout::CellMetrics;
use crate::term_view::TabView;

/// Quick select running on one tab.
pub struct QuickSelectView {
    pub tab: Id,
    picker: Picker,
}

impl QuickSelectView {
    /// Labels what is in view; `None` when there is nothing to pick.
    pub fn start(tab: Id, view: &TabView) -> Option<Self> {
        let rows = view.with_terminal(|t| {
            let top = t.viewport_top();
            let rows = 0..t.size().rows as usize;
            let cells: Vec<_> = rows.clone().map(|r| t.screen_row(top + r)).collect();
            let marks: Vec<_> = rows.map(|r| t.screen_row_marks(top + r)).collect();
            (cells, marks)
        })?;
        let found = matches_marked(&rows.0, &rows.1);
        (!found.is_empty()).then(|| QuickSelectView { tab, picker: Picker::new(found) })
    }

    /// Escape and Backspace; other keys are swallowed (letters come as text).
    pub fn key(&mut self, key: Key) -> Outcome {
        match key {
            Key::Escape => self.picker.handle(Input::Escape),
            Key::Backspace => self.picker.handle(Input::Backspace),
            _ => Outcome::Stay,
        }
    }

    /// Typed text; `shift` held types the pick into the prompt.
    pub fn text(&mut self, typed: &str, shift: bool) -> Outcome {
        for c in typed.chars() {
            let outcome = self.picker.handle(Input::Letter { c, shift });
            if outcome != Outcome::Stay {
                return outcome;
            }
        }
        Outcome::Stay
    }

    /// Dims the terminal drawn at `inner` with `scrim` and labels each match.
    pub fn paint(
        &self,
        painter: &Painter,
        inner: egui::Rect,
        cell: CellMetrics,
        accent: Color32,
        ink: Color32,
        scrim: Color32,
    ) {
        let painter = painter.with_clip_rect(inner.intersect(painter.clip_rect()));
        painter.rect_filled(inner, 0.0, scrim);
        let font = FontId::monospace((cell.height * 0.62).max(9.0));
        for m in &self.picker.matches {
            let candidate = self.picker.is_candidate(m);
            let top_left = pos2(inner.left() + m.column as f32 * cell.width, inner.top() + m.row as f32 * cell.height);
            let span = egui::Rect::from_min_size(top_left, vec2(m.width as f32 * cell.width, cell.height));
            painter.rect_filled(span, Radius::SM, accent.gamma_multiply(if candidate { 0.22 } else { 0.08 }));
            if !candidate {
                continue;
            }
            let galley = painter.layout_no_wrap(m.label.to_uppercase(), font.clone(), ink);
            let pill = egui::Rect::from_min_size(top_left, galley.size() + vec2(6.0, 0.0));
            let pill = pill.translate(vec2(0.0, (cell.height - pill.height()) / 2.0));
            painter.rect_filled(pill, Radius::SM, accent);
            painter.galley(pill.min + vec2(3.0, 0.0), galley, ink);
        }
    }
}
