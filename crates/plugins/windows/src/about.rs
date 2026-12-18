//! The About window: name, version, links.

use boo_plugin::egui;
use boo_plugin::style::{Button, Icon, Space, Type};
use boo_plugin::{NativeFrame, NativeWindow, PluginContext, Window};

use crate::style;
use crate::welcome::DOCS_URL;

/// The window size: fixed, the content centered in it.
const SIZE: [f32; 2] = [340.0, 300.0];
/// About the content height, to center it under the title band.
const CONTENT_HEIGHT: f32 = 190.0;

pub const ID: &str = "about";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO_URL: &str = "https://github.com/ph1p/boo";
pub const COPYRIGHT: &str = "\u{a9} 2025 Philip Stapelfeldt. All rights reserved.";

/// The links the window shows: label and URL.
pub const LINKS: &[(&str, &str)] =
    &[("Documentation", DOCS_URL), ("GitHub", REPO_URL), ("Release Notes", "https://github.com/ph1p/boo/releases")];

pub struct About;

impl Window for About {
    fn id(&self) -> &'static str {
        ID
    }

    fn title(&self) -> &'static str {
        "About Boo"
    }

    fn menu(&self) -> Option<&'static str> {
        Some("Boo")
    }

    fn native(&self) -> Option<NativeWindow> {
        Some(NativeWindow { size: SIZE, min_size: SIZE, resizable: false })
    }

    fn show_native(&mut self, ui: &mut egui::Ui, frame: NativeFrame, open: &mut bool, cx: &mut PluginContext) {
        let theme = cx.theme;
        let mut link: Option<&str> = None;
        style::apply_visuals(ui, theme);
        let close = style::escape(ui);
        let body = boo_plugin::ui::native_backdrop(ui, frame, theme, "");
        boo_plugin::ui::in_rect(ui, body, |ui| {
            ui.add_space(((ui.available_height() - CONTENT_HEIGHT) / 2.0).max(0.0));
            ui.vertical_centered(|ui| {
                ui.label(Type::Display.rich("Boo").color(theme.text));
                ui.add_space(Space::XXS);
                ui.label(Type::Body.rich(format!("Version {VERSION}")).color(theme.text_secondary));
                ui.add_space(Space::XL);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = Space::XS;
                    // Centers the row of links: egui lays it out from the left.
                    let width: f32 = LINKS
                        .iter()
                        .map(|(label, _)| {
                            let button = Button::plain(*label).icon(Icon::ExternalLink);
                            let galley = ui.painter().layout_no_wrap(
                                label.to_string(),
                                button.font(),
                                egui::Color32::PLACEHOLDER,
                            );
                            button.desired_size(galley.size().x, 0.0).x
                        })
                        .sum::<f32>()
                        + Space::XS * (LINKS.len() - 1) as f32;
                    ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
                    for (label, url) in LINKS {
                        if ui.add(Button::plain(*label).icon(Icon::ExternalLink).tooltip(*url)).clicked() {
                            link = Some(url);
                        }
                    }
                });
                ui.add_space(Space::XL);
                ui.label(Type::Caption.rich(COPYRIGHT).color(theme.text_secondary));
            });
        });
        if let Some(url) = link {
            cx.host.open_external(url);
        }
        if close {
            *open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::{RecordingHost, TerminalContext, Theme};

    #[test]
    fn shows_and_closes_on_escape() {
        let mut host = RecordingHost::new();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let ctx = boo_plugin::style::context();
        let mut open = true;
        let mut cx = PluginContext::new("windows", &terminal, &theme, &mut host);
        let frame = NativeFrame::default();
        ctx.run_ui(egui::RawInput::default(), |ui| About.show_native(ui, frame, &mut open, &mut cx))
            .textures_delta
            .clear();
        assert!(open);
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let input = egui::RawInput { events: vec![escape], ..Default::default() };
        ctx.run_ui(input, |ui| About.show_native(ui, frame, &mut open, &mut cx)).textures_delta.clear();
        assert!(!open);
        assert!(!VERSION.is_empty());
    }
}
