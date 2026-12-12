//! The compose editor, docked at the bottom of the focused terminal pane:
//! write or paste a multiline script, then Cmd+Enter (Ctrl+Enter elsewhere)
//! sends it as one bracketed paste plus Enter, so the shell edits and runs it
//! as one command. The terminal above gives up the rows the editor takes, so
//! the prompt stays in view. Esc closes it and keeps the draft, one per tab,
//! until it is sent or the app quits.

use std::collections::HashMap;

use boo_core::Id;
use boo_plugin::style::{Button, ButtonSize, Icon, IconSize, Space, Type};
use eframe::egui::{self, Key, Modifiers};

use super::{ChromeAction, Cx, Keyboard, Part, Slot, Tokens};
use crate::keys::{encode_paste, Action};
use crate::plugin_host::PluginHost;

/// Text rows the editor grows to before it scrolls, and starts with.
const MAX_ROWS: usize = 10;
const MIN_ROWS: usize = 2;

/// Where the editor docked over `tab` leaves its height from its last
/// frame: the pane layout reads it to keep the terminal clear of the editor.
/// Keyed by tab, so windows sharing the context never clear each other's.
fn dock_id(tab: Id) -> egui::Id {
    egui::Id::unique(("compose-dock", tab))
}

/// The height the editor takes at the bottom of `tab`'s pane; 0 when it is
/// not open there.
pub fn docked(ctx: &egui::Context, tab: Option<Id>) -> f32 {
    tab.and_then(|tab| ctx.data(|d| d.get_temp(dock_id(tab)))).unwrap_or(0.0)
}

/// Opens on [`Action::ComposeScript`].
#[derive(Debug, Default)]
pub struct Compose {
    /// The tab the editor is open over.
    open: Option<Id>,
    /// Unsent text per tab.
    drafts: HashMap<Id, String>,
    /// Put the keyboard in the editor on the next frame.
    focus: bool,
    /// The tab whose pane holds the editor's rows: its dock to clear.
    docked: Option<Id>,
    /// The editor had the keyboard last frame. egui drops focus on Esc before
    /// input is handled, so this keeps that Esc away from the terminal.
    typing: bool,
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

impl Compose {
    fn close(&mut self, ctx: &egui::Context) {
        self.open = None;
        self.typing = false;
        if let Some(tab) = self.docked.take() {
            ctx.data_mut(|d| d.remove::<f32>(dock_id(tab)));
            ctx.request_repaint();
        }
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
            // Again while typing: close, like a toggle. The next frame
            // gives the terminal its rows back.
            self.open = None;
            self.typing = false;
            return true;
        }
        // Drafts of closed tabs go.
        self.drafts.retain(|id, _| cx.model.views.contains_key(id));
        self.open = Some(tab);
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

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let ctx = ui.ctx().clone();
        // Closed, or focus moved to another tab: the editor stays with its
        // own, and the pane gets its rows back.
        let open = self.open.filter(|tab| cx.model.focused_tab() == Some(*tab));
        let (Some(tab), Some(view), Some(area)) = (open, cx.model.focused_view(), cx.model.focused_area()) else {
            self.close(&ctx);
            return Vec::new();
        };
        let draft = self.drafts.entry(tab).or_default();
        let (typing, focus) = (self.typing, std::mem::take(&mut self.focus));
        let shown = egui::Area::new(egui::Id::unique(("compose", tab)))
            .order(egui::Order::Middle)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(area.body.left_bottom())
            .show(&ctx, |ui| {
                ui.set_width(area.body.width());
                editor(ui, draft, cx.tokens, cx.model.mac, typing, focus)
            });
        let outcome = shown.inner;
        self.typing = outcome.focused;
        let height = shown.response.rect.height().min(area.body.height());
        if (docked(&ctx, Some(tab)) - height).abs() > 0.5 {
            ctx.data_mut(|d| d.insert_temp(dock_id(tab), height));
            self.docked = Some(tab);
            ctx.request_repaint();
        }
        if outcome.send {
            if let Some(bytes) = script_bytes(draft, view.bracketed_paste()) {
                cx.model.write_typed(&bytes);
                self.drafts.remove(&tab);
                self.close(&ctx);
            }
        } else if outcome.close {
            self.close(&ctx);
        }
        Vec::new()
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
    let row_height = ui.fonts_mut(|f| f.row_height(&font));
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
            .max_height(row_height * MAX_ROWS as f32)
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
            ui.label(Icon::SquareTerminal.rich(IconSize::INLINE).color(tokens.text_faint));
            ui.label(Type::Caption.rich("Runs as one command").color(tokens.text_faint));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (run_key, close_key) = if mac { ("⌘↵", "esc") } else { ("Ctrl+↵", "Esc") };
                let ready = !draft.trim().is_empty();
                let run_button = Button::primary("Run").size(ButtonSize::Sm).shortcut(run_key).enabled(ready);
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
