//! The compose editor, docked at the bottom of the focused terminal pane:
//! write or paste a multiline script, then Cmd+Enter (Ctrl+Enter elsewhere)
//! sends it as one bracketed paste plus Enter, so the shell edits and runs it
//! as one command. The pane reserves the editor's rows before its layout
//! ([`Part::pane_footer`]), so the prompt stays in view from the first
//! frame. Esc closes it; the draft stays with its tab
//! (`TabState::compose_draft`) until it is sent or the tab closes.

use boo_core::Id;
use boo_plugin::style::{submit_hint, Button, ButtonSize, Icon, IconSize, Space, Type};
use eframe::egui::{self, Key, Modifiers};

use super::model::Model;
use super::tab_ops::TabOp;
use super::{ChromeAction, Cx, Keyboard, Part, Slot, Tokens};
use crate::keys::{encode_paste, Action};
use crate::plugin_host::PluginHost;

/// Text rows the editor grows to before it scrolls, and starts with.
const MAX_ROWS: usize = 10;
const MIN_ROWS: usize = 2;

/// Opens on [`Action::ComposeScript`].
#[derive(Debug, Default)]
pub struct Compose {
    /// The tab the editor is open over, and the script it holds.
    open: Option<Id>,
    text: String,
    /// Put the keyboard in the editor on the next frame.
    focus: bool,
    /// The editor had the keyboard last frame. egui drops focus on Esc before
    /// input is handled, so this keeps that Esc away from the terminal.
    typing: bool,
    /// A draft closed outside `show` (which alone returns actions), for
    /// `show` to hand back to its tab. Keys run before drawing, so that is
    /// the same frame.
    unsaved: Option<ChromeAction>,
}

/// What the terminal gets for `script`: the script as one paste (bracketed
/// when the shell asked for it), then Enter. `None` when there is nothing to
/// run. Trailing line breaks go, so Enter does not add an empty line.
pub fn script_bytes(script: &str, bracketed: bool) -> Option<Vec<u8>> {
    let script = script.trim_end_matches(['\n', '\r']);
    if script.trim().is_empty() {
        return None;
    }
    let mut bytes = encode_paste(script, bracketed);
    bytes.push(b'\r');
    Some(bytes)
}

/// The rows the editor shows for `text`: its lines, within the limits.
fn rows(text: &str) -> usize {
    text.split('\n').count().clamp(MIN_ROWS, MAX_ROWS)
}

/// The height of a text row in the editor's font.
fn row_height(ctx: &egui::Context) -> f32 {
    ctx.fonts_mut(|f| f.row_height(&Type::MonoBody.font()))
}

/// The height [`editor`] takes for `text`: its margins, the text rows, the
/// gap (with the item spacing egui adds) and the button row. Known before it
/// draws, so the pane can make room.
fn height(ctx: &egui::Context, text: &str) -> f32 {
    let style = ctx.global_style();
    let spacing = &style.spacing;
    let buttons = ButtonSize::Sm.height().max(spacing.interact_size.y);
    2.0 * Space::MD + rows(text) as f32 * row_height(ctx) + Space::SM + spacing.item_spacing.y + buttons
}

/// The unsent draft `tab` keeps.
fn draft_of(model: &Model, tab: Id) -> String {
    let (pane, index) = model.ws.find_tab(tab).unwrap_or_default();
    let tab = model.ws.pane(pane).and_then(|pane| pane.tabs().get(index));
    tab.map(|tab| tab.state.compose_draft.clone()).unwrap_or_default()
}

impl Compose {
    /// Closes the editor; the action keeps its text with its tab.
    fn close(&mut self) -> Option<ChromeAction> {
        self.typing = false;
        let tab = self.open.take()?;
        let draft = std::mem::take(&mut self.text);
        Some(ChromeAction::Tab(TabOp::SetComposeDraft { tab, draft }))
    }
}

impl Part for Compose {
    fn id(&self) -> &'static str {
        "compose"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn on_action(&mut self, action: Action, cx: &Cx) -> bool {
        if action != Action::ComposeScript {
            return false;
        }
        let Some(tab) = cx.model.focused_tab().filter(|tab| cx.model.views.contains_key(tab)) else {
            return true;
        };
        if self.typing {
            // Again while typing: close, like a toggle.
            self.unsaved = self.close();
            return true;
        }
        if self.open != Some(tab) {
            // Still open over a tab focus has left: `show` closes it only
            // after this.
            self.unsaved = self.close().or(self.unsaved.take());
            self.text = draft_of(cx.model, tab);
            self.open = Some(tab);
        }
        self.focus = true;
        true
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        if self.typing {
            Keyboard::Field
        } else {
            Keyboard::None
        }
    }

    fn pane_footer(&self, ctx: &egui::Context, tab: Id, cx: &Cx) -> f32 {
        if self.open == Some(tab) && cx.model.focused_tab() == Some(tab) {
            height(ctx, &self.text)
        } else {
            0.0
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let mut actions: Vec<ChromeAction> = self.unsaved.take().into_iter().collect();
        // Focus moved to another tab: the editor closes, its draft stays
        // with its own.
        let open = self.open.filter(|tab| cx.model.focused_tab() == Some(*tab));
        let (Some(tab), Some(view), Some(area)) = (open, cx.model.focused_view(), cx.model.focused_area()) else {
            actions.extend(self.close());
            return actions;
        };
        let footer = area.footer;
        if footer.height() <= 0.0 {
            // Its rows are reserved from the next layout on.
            ui.ctx().request_repaint();
            return actions;
        }
        let (typing, focus) = (self.typing, std::mem::take(&mut self.focus));
        let outcome = egui::Area::new(egui::Id::unique(("compose", tab)))
            .order(egui::Order::Middle)
            .fixed_pos(footer.min)
            .show(ui.ctx(), |ui| {
                ui.set_width(footer.width());
                ui.set_clip_rect(footer);
                editor(ui, &mut self.text, cx.tokens, cx.model.mac, typing, focus)
            })
            .inner;
        self.typing = outcome.focused;
        if outcome.send {
            if let Some(bytes) = script_bytes(&self.text, view.bracketed_paste()) {
                cx.model.write_typed(&bytes);
                self.text.clear();
                actions.extend(self.close());
            }
        } else if outcome.close {
            actions.extend(self.close());
        }
        actions
    }
}

/// What the editor saw this frame.
#[derive(Clone, Copy, Debug, Default)]
struct Outcome {
    send: bool,
    close: bool,
    /// The text field has the keyboard.
    focused: bool,
}

/// The docked editor in `ui`, as wide as `ui`: a hairline on top (the
/// focus border's color while it has the keyboard), the script in the mono
/// font on the pane's own fill, then a row with the Run and Close buttons.
/// `typing`: the field had the keyboard last frame; `focus`: give it the
/// keyboard now.
fn editor(ui: &mut egui::Ui, draft: &mut String, tokens: &Tokens, mac: bool, typing: bool, focus: bool) -> Outcome {
    let mut outcome = Outcome::default();
    let font = Type::MonoBody.font();
    let row_height = row_height(ui.ctx());
    let shown_rows = rows(draft);
    let top = ui.cursor().top();
    let margin = Space::margin_xy(Space::LG, Space::MD);
    egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // Taken before the field sees them: Cmd+Enter would add a line, and
        // Esc would only drop the focus.
        let (run, escape) = if typing {
            ui.input_mut(|i| {
                (i.consume_key(Modifiers::COMMAND, Key::Enter), i.consume_key(Modifiers::NONE, Key::Escape))
            })
        } else {
            (false, false)
        };
        let field = egui::ScrollArea::vertical()
            .max_height(row_height * shown_rows as f32)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(draft)
                        .font(font.clone())
                        .text_color(tokens.text)
                        .hint_text(Type::MonoBody.rich("Write or paste a script").color(tokens.text_faint))
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::ZERO)
                        .desired_rows(shown_rows)
                        .desired_width(f32::INFINITY)
                        .lock_focus(true),
                )
            })
            .inner;
        if focus {
            field.request_focus();
        }
        outcome.focused = field.has_focus();
        ui.add_space(Space::SM);
        ui.horizontal(|ui| {
            ui.label(Icon::SquareTerminal.rich(IconSize::INLINE).color(tokens.text_muted));
            ui.label(Type::Caption.rich("Runs as one command").color(tokens.text_muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let close_key = if mac { "esc" } else { "Esc" };
                let ready = !draft.trim().is_empty();
                let run_button = Button::primary("Run").size(ButtonSize::Sm).shortcut(submit_hint(mac)).enabled(ready);
                outcome.send |= ui.add(run_button).clicked();
                outcome.close |= ui.add(Button::plain("Close").size(ButtonSize::Sm).shortcut(close_key)).clicked();
            });
        });
        outcome.send |= run;
        outcome.close |= escape;
    });
    let line = if outcome.focused { tokens.focus_border } else { tokens.border };
    ui.painter().hline(ui.min_rect().x_range(), top, egui::Stroke::new(1.0, line));
    outcome
}

#[cfg(test)]
mod tests {
    use super::script_bytes;

    #[test]
    fn a_script_goes_as_one_paste_then_enter() {
        assert_eq!(script_bytes("a\nb\n\n", true).unwrap(), b"\x1b[200~a\rb\x1b[201~\r");
    }

    #[test]
    fn without_bracketed_paste_each_line_runs() {
        assert_eq!(script_bytes("a\nb", false).unwrap(), b"a\rb\r");
    }

    #[test]
    fn a_blank_script_sends_nothing() {
        assert_eq!(script_bytes(" \n\n", true), None);
    }

    #[test]
    fn the_editor_grows_with_its_lines_up_to_a_limit() {
        assert_eq!(super::rows(""), super::MIN_ROWS);
        assert_eq!(super::rows("a\nb\nc"), 3);
        assert_eq!(super::rows("a\n"), super::MIN_ROWS);
        assert_eq!(super::rows(&"x\n".repeat(40)), super::MAX_ROWS);
    }

    /// The pane reserves exactly what the editor then draws.
    #[test]
    fn the_reserved_height_is_the_drawn_height() {
        use egui_kittest::Harness;

        let (applied, tokens) = crate::chrome::snapshot::theme("Boo Dark");
        for text in ["", "a\nb\nc", &"x\n".repeat(40)] {
            let setup = applied.clone();
            let mut harness = Harness::builder()
                .allow_missing_glyphs()
                .with_context_setup(move |ctx| {
                    crate::fonts::install_fallbacks(ctx);
                    crate::visuals::apply_style(ctx, &setup.style);
                })
                .build_ui_state(
                    |ui, (text, measured): &mut (String, f32)| {
                        let top = ui.cursor().top();
                        super::editor(ui, text, &tokens, true, false, false);
                        *measured = ui.min_rect().bottom() - top;
                    },
                    (text.to_string(), 0.0),
                );
            harness.run();
            let reserved = super::height(&harness.ctx, text);
            assert_eq!(harness.state().1, reserved, "{text:?}");
        }
    }

    /// The editor docked under a terminal, empty and with a script.
    #[test]
    #[ignore = "needs a GPU adapter"]
    fn compose_snapshots() {
        use eframe::egui::{pos2, vec2, Rect};

        use crate::chrome::snapshot::{self, Shot};

        let model = snapshot::model();
        let size = vec2(720.0, 220.0);
        for (name, text) in [("empty", ""), ("script", "for f in *.log; do\n  gzip \"$f\"\ndone\necho done")] {
            for theme in ["Boo Dark", "Boo Light"] {
                let name = format!("compose-{name}-{}", theme.to_lowercase().replace(' ', "-"));
                let shot = Shot { name: &name, theme, size, pointer: None };
                let mut draft = text.to_string();
                let path = shot.render(&model, |ui, cx| {
                    let pane = Rect::from_min_size(pos2(8.0, 8.0), size - vec2(16.0, 16.0));
                    ui.painter().rect_filled(pane, 10.0, cx.tokens.pane);
                    let mut child = ui.new_child(
                        egui::UiBuilder::new().max_rect(pane).layout(egui::Layout::bottom_up(egui::Align::Min)),
                    );
                    child.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.add_space(pane.height() - 130.0);
                        super::editor(ui, &mut draft, cx.tokens, true, true, true);
                    });
                });
                eprintln!("{}", path.display());
            }
        }
    }
}
