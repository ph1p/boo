//! A pane with one tab shows no pill: its bar carries the tab's face as a
//! plain title, the new-tab button after it and the pane's buttons at the
//! end. The title drags the tab as its pill would, and its context menu is
//! the tab's. A tab with helpers counts as one: the title shows the crew
//! member in view and ends in the crew badge.

use super::*;

/// Whether `pane` shows its tab as a title: it holds one tab, helpers aside.
pub(crate) fn bare(pane: &Pane) -> bool {
    pane.root_count() == 1
}

/// Draws the bar of `pane`, which holds one tab.
pub(crate) fn show(ui: &mut egui::Ui, bar: egui::Rect, pane: &Pane, focused: bool, cx: &Cx) -> Vec<ChromeAction> {
    let ctx = ui.ctx().clone();
    crate::digits::mark(ui, bar, crate::digits::Level::Tabs);
    let mid = bar.center().y;
    let mut actions = Vec::new();
    let buttons = pane_button_rects(bar.right(), mid);
    let end = buttons.right.left() - BUTTON_GAP - BUTTON - PILL_GAP;
    pane_buttons(ui, buttons, pane, focused, cx, &mut actions);

    let tab = &pane.tabs()[0];
    let width = natural_width(ui, pane, 0, cx) - trailing(true) + trailing(false);
    let left = bar.left() + STRIP_PAD;
    let rect = egui::Rect::from_min_max(pos2(left, bar.top()), pos2((left + width).min(end).max(left), bar.bottom()));
    let response = ui.interact(rect, egui::Id::unique(("boo.pane_title", tab.id)), Sense::click_and_drag());
    let face = face(pane, pane.crew_shown(0), cx);
    let look = Look { active: false, focused };
    let text_right = crew_trailer(ui, &response, rect.right() - Space::XS, pane, 0, cx, &mut actions)
        .unwrap_or(rect.right() - Space::MD);
    paint_face(ui.painter(), rect, &face, look, text_right, cx);
    if response.clicked() && !crate::chrome::drag::any_active(&ctx) {
        actions.push(ChromeAction::FocusPane(pane.id));
    }
    #[cfg(feature = "tab-drag")]
    {
        crate::chrome::tab_drag::track(&response, pane.id, 0, tab.id, face);
        crate::chrome::drag::grab_on_hover(&response);
    }
    if response.secondary_clicked() {
        crate::chrome::tab_menu::show_tab_menu(&ctx, pane, 0, cx);
    }
    if let Some(action) = crate::chrome::tab_menu::take_tab_menu(&ctx) {
        actions.push(action);
    }

    let plus = egui::Rect::from_min_size(pos2(rect.right() + PILL_GAP, mid - BUTTON / 2.0), Vec2::splat(BUTTON));
    new_tab_button(ui, plus, pane, focused, cx, &mut actions);
    #[cfg(feature = "tab-drag")]
    crate::chrome::tab_drag::record(&ctx, pane, bar, vec![(0, rect)], false);
    actions
}
