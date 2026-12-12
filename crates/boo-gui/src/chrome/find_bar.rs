//! The find bar at the top right of the focused pane, while it shows a
//! terminal. Enter finds older output, Shift+Enter newer; Esc closes.

use boo_plugin::style::{Icon, IconSize, Size, Space, UiExt};
use eframe::egui::{self, Key};

use super::{ChromeAction, Cx, Keyboard, Part, Slot};
use crate::keys::Action;
use crate::plugin_host::PluginHost;
use crate::term_view::TabView;

/// The search field.
const FIELD_WIDTH: f32 = 180.0;

#[derive(Debug, Default)]
struct State {
    text: String,
    /// Put the keyboard in the field on the next frame.
    focus: bool,
    /// The last search found nothing.
    missing: bool,
    /// The field had the keyboard last frame. egui drops focus on Esc before
    /// input is handled, so this keeps that Esc away from the terminal.
    typing: bool,
}

/// The browser viewer's find in page command, which Find runs instead of
/// this bar while a browser tab has focus.
pub const BROWSER_FIND: &str = "browser.find";

/// Whether the focused tab is a browser tab: Find then searches the page.
pub fn browser_focused(model: &crate::chrome::Model) -> bool {
    let ws = &model.ws;
    ws.pane(ws.active_pane_id())
        .and_then(|pane| pane.active_tab())
        .is_some_and(|tab| tab.content_type() == boo_core::content::ContentType::Browser)
}

/// Opens on [`Action::Find`].
#[derive(Debug, Default)]
pub struct FindBar {
    state: Option<State>,
}

impl Part for FindBar {
    fn id(&self) -> &'static str {
        "find-bar"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn on_action(&mut self, action: Action, cx: &Cx) -> bool {
        if action != Action::Find {
            return false;
        }
        // A short one-line selection is what to look for, like other terminals.
        let selected = cx
            .model
            .focused_view()
            .and_then(TabView::selection_text)
            .filter(|text| !text.is_empty() && !text.contains('\n') && text.chars().count() <= 200);
        let bar = self.state.get_or_insert_with(State::default);
        if let Some(text) = selected {
            bar.text = text;
            bar.missing = false;
        }
        bar.focus = true;
        true
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        if self.state.as_ref().is_some_and(|bar| bar.typing) {
            Keyboard::Field
        } else {
            Keyboard::None
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let Some(bar) = self.state.as_mut() else { return Vec::new() };
        let Some(view) = cx.model.focused_view() else { return Vec::new() };
        let Some(area) = cx.model.focused_area() else { return Vec::new() };
        let ctx = ui.ctx().clone();
        let miss = cx.tokens.error;
        // Some(true): search older output; Some(false): newer.
        let mut search = None;
        let mut close = false;
        let anchor = egui::pos2(area.body.right() - Space::MD, area.body.top() + Space::MD);
        egui::Area::new(egui::Id::unique("find-bar"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(anchor)
            .show(&ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut bar.text)
                                .hint_text("Find")
                                .desired_width(FIELD_WIDTH)
                                .text_color_opt(bar.missing.then_some(miss)),
                        );
                        boo_plugin::style::focus_ring(ui, &field);
                        if bar.focus {
                            field.request_focus();
                            bar.focus = false;
                        }
                        bar.typing = field.has_focus();
                        if field.changed() {
                            // New text: look again from the bottom.
                            view.with_terminal(|t| t.clear_selection());
                            search = Some(true);
                        }
                        let (enter, shift, escape) =
                            ui.input(|i| (i.key_pressed(Key::Enter), i.modifiers.shift, i.key_pressed(Key::Escape)));
                        if field.lost_focus() && enter {
                            search = Some(!shift);
                            bar.focus = true;
                        }
                        let button = |ui: &mut egui::Ui, icon, tip| {
                            ui.icon_button_sized(icon, Size::CONTROL_SM, IconSize::INLINE, tip)
                        };
                        if button(ui, Icon::ChevronUp, "Older").clicked() {
                            search = Some(true);
                        }
                        if button(ui, Icon::ChevronDown, "Newer").clicked() {
                            search = Some(false);
                        }
                        close = button(ui, Icon::X, "Close").clicked()
                            || (escape && (field.has_focus() || field.lost_focus()));
                    });
                });
            });
        if close {
            self.state = None;
            view.with_terminal(|t| t.clear_selection());
            return Vec::new();
        }
        if let Some(up) = search {
            bar.missing = !bar.text.is_empty() && !view.with_terminal(|t| t.find(&bar.text, up)).unwrap_or(false);
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(feature = "viewer-browser")]
    fn browser_find_is_the_viewers_command() {
        assert_eq!(super::BROWSER_FIND, boo_plugin_viewer_browser::FIND);
    }

    #[test]
    fn a_terminal_tab_keeps_its_own_find() {
        assert!(!super::browser_focused(&crate::chrome::snapshot::model()));
    }
}
