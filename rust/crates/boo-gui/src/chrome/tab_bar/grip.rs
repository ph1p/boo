//! A pane with one tab shows no strip. While the pointer is near its top
//! edge a grip shows there instead; it drags that tab as its pill would,
//! and its context menu is the tab's.

use super::*;

/// The grip's size.
const GRIP: Vec2 = vec2(36.0, 14.0);
/// How far below the pane's top edge the pointer brings the grip up.
const REACH: f32 = 28.0;

/// Whether `pane` shows a grip in place of its strip: it holds one tab.
pub(crate) fn bare(pane: &Pane) -> bool {
    pane.tabs().len() == 1
}

/// No bar: the body takes the whole pane.
pub(crate) fn split(pane: egui::Rect) -> (egui::Rect, egui::Rect) {
    (egui::Rect::from_min_max(pane.min, pos2(pane.right(), pane.top())), pane)
}

/// Draws the grip of `pane`, whose (empty) bar is `bar`, on a layer of its
/// own: a press on it never reaches the terminal under it.
pub(crate) fn show(ui: &mut egui::Ui, bar: egui::Rect, pane: &Pane, cx: &Cx) -> Vec<ChromeAction> {
    let ctx = ui.ctx().clone();
    let mut actions = Vec::new();
    #[cfg(feature = "tab-drag")]
    crate::chrome::tab_drag::record(&ctx, pane, bar, Vec::new(), false);
    let tab = &pane.tabs()[0];
    let rect = egui::Rect::from_center_size(pos2(bar.center().x, bar.top() + Space::XS + GRIP.y / 2.0), GRIP);
    let zone = egui::Rect::from_min_size(bar.min, vec2(bar.width(), REACH));
    let id = egui::Id::unique("boo.pane-grip").with(tab.id);
    // Hidden while a tab drags: the ghost is the tab now, and no other
    // pane's grip should flash up under it.
    let near = !crate::chrome::drag::any_active(&ctx)
        && ctx.pointer_hover_pos().is_some_and(|pos| zone.contains(pos) || rect.contains(pos));
    let shown = ctx.animate_bool_with_time(id, near, Motion::HOVER);
    if shown <= 0.0 {
        return actions;
    }
    egui::Area::new(id).order(egui::Order::Middle).fixed_pos(rect.min).show(&ctx, |ui| {
        let (rect, response) = ui.allocate_exact_size(GRIP, Sense::click_and_drag());
        let tokens = cx.tokens;
        let painter = ui.painter();
        let fill = if response.hovered() { tokens.hover_strong } else { tokens.raised };
        painter.rect_filled(rect, Radius::corners(GRIP.y / 2.0), fill.gamma_multiply(shown));
        painter.rect_stroke(
            rect,
            Radius::corners(GRIP.y / 2.0),
            Stroke::new(Size::HAIRLINE, tokens.border.gamma_multiply(shown)),
            egui::StrokeKind::Inside,
        );
        let dot = if response.hovered() { tokens.text } else { tokens.text_muted }.gamma_multiply(shown);
        for column in -1..=1 {
            for row in [-1.0, 1.0] {
                painter.circle_filled(rect.center() + vec2(column as f32 * 5.0, row * 2.5), 1.1, dot);
            }
        }
        if response.clicked() {
            actions.push(ChromeAction::SelectTab { pane: pane.id, index: 0 });
        }
        #[cfg(feature = "tab-drag")]
        {
            crate::chrome::tab_drag::track(&response, pane.id, 0, tab.id, face(pane, 0, cx));
            crate::chrome::drag::grab_on_hover(&response);
        }
        if response.secondary_clicked() {
            crate::chrome::tab_menu::show_tab_menu(ui.ctx(), pane, 0, cx);
        }
        response.on_hover_text(format!("{}: drag to move the tab", tab.title()));
    });
    if let Some(action) = crate::chrome::tab_menu::take_tab_menu(&ctx) {
        actions.push(action);
    }
    if near {
        ctx.request_repaint();
    }
    actions
}
