//! The find bar at the top right of the focused pane, while it shows a
//! terminal. Enter finds older output, Shift+Enter newer; Esc closes.

use boo_core::content::ContentType;
use boo_core::pane::Tab;
use boo_plugin::style::{field_box, Button, ButtonSize, Icon, Space, Type};
use boo_plugin::theme::Theme;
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
/// The editor viewer's find command; the tab id follows.
pub const EDITOR_FIND_PREFIX: &str = "editor.find:";
/// The Markdown viewer's find command (in Edit mode); the tab id follows.
pub const MARKDOWN_FIND_PREFIX: &str = "markdown.find:";

/// The focused tab, while it shows a viewer and not a terminal.
pub fn focused_viewer(model: &crate::chrome::Model) -> Option<&Tab> {
    let ws = &model.ws;
    ws.pane(ws.active_pane_id())
        .and_then(|pane| pane.active_tab())
        .filter(|tab| tab.content_type() != ContentType::Terminal)
}

/// The command Find runs instead of this bar while a viewer with its own find
/// has focus: find in page in a browser, the find bar of an editor or of
/// Markdown's Edit mode. The Edit menu owns Cmd+F, so the viewer never sees
/// the key itself.
pub fn viewer_find(model: &crate::chrome::Model) -> Option<String> {
    let tab = focused_viewer(model)?;
    match tab.content_type() {
        ContentType::Browser => Some(BROWSER_FIND.to_string()),
        ContentType::Editor => Some(format!("{EDITOR_FIND_PREFIX}{}", tab.id)),
        ContentType::MarkdownPreview => Some(format!("{MARKDOWN_FIND_PREFIX}{}", tab.id)),
        _ => None,
    }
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
                let theme = Theme::of(ui.ctx());
                egui::Frame::popup(ui.style()).inner_margin(Space::SM).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = Space::XS;
                        let field_id = egui::Id::unique("find-bar-field");
                        let edit = egui::TextEdit::singleline(&mut bar.text)
                            .id(field_id)
                            .hint_text(Type::Control.rich("Find").color(theme.text_tertiary))
                            .text_color_opt(bar.missing.then_some(miss));
                        let (field, _) = field_box(ui, FIELD_WIDTH, 0.0, edit);
                        if bar.focus {
                            field.request_focus();
                            // Select the text, so typing replaces it.
                            let mut state = egui::TextEdit::load_state(ui.ctx(), field_id).unwrap_or_default();
                            let all = egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                egui::text::CCursor::new(bar.text.chars().count()),
                            );
                            state.cursor.set_char_range(Some(all));
                            state.store(ui.ctx(), field_id);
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
                            field.request_focus();
                        }
                        if bar.missing {
                            ui.add_space(Space::XS);
                            ui.label(Type::Caption.rich("No results").color(miss));
                            ui.add_space(Space::XS);
                        }
                        let typed = !bar.text.is_empty();
                        let button = |ui: &mut egui::Ui, icon, tip: &str, enabled: bool| {
                            ui.add(Button::icon_only(icon).size(ButtonSize::Sm).enabled(enabled).tooltip(tip)).clicked()
                        };
                        if button(ui, Icon::ArrowUp, "Older match (Return)", typed) {
                            search = Some(true);
                        }
                        if button(ui, Icon::ArrowDown, "Newer match (Shift+Return)", typed) {
                            search = Some(false);
                        }
                        close = button(ui, Icon::X, "Close (Escape)", true)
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
    #[cfg(feature = "viewer-editor")]
    fn editor_find_is_the_viewers_command() {
        assert_eq!(super::EDITOR_FIND_PREFIX, boo_plugin_viewer_editor::FIND_PREFIX);
    }

    #[test]
    #[cfg(feature = "viewer-markdown")]
    fn markdown_find_is_the_viewers_command() {
        assert_eq!(super::MARKDOWN_FIND_PREFIX, boo_plugin_viewer_markdown::FIND_PREFIX);
    }

    #[test]
    fn a_terminal_tab_keeps_its_own_find() {
        let model = crate::chrome::snapshot::model();
        assert!(super::focused_viewer(&model).is_none());
        assert_eq!(super::viewer_find(&model), None);
    }
}
