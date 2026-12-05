//! The About window: name, version, links.

use boo_plugin::egui;
use boo_plugin::style::{Button, ButtonSize, Space, Type};
use boo_plugin::{PluginContext, Window};

use crate::style;
use crate::welcome::DOCS_URL;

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

    fn show(&mut self, ctx: &egui::Context, open: &mut bool, cx: &mut PluginContext) {
        let theme = cx.theme;
        let mut link: Option<&str> = None;
        let mut close = false;
        egui::Window::new("About Boo")
            .id(egui::Id::unique("boo.windows.about"))
            .collapsible(false)
            .resizable(false)
            .fixed_size([300.0, 0.0])
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(style::frame(theme))
            .title_bar(false)
            .show(ctx, |ui| {
                style::apply_visuals(ui, theme);
                close |= style::escape(ui);
                ui.vertical_centered(|ui| {
                    ui.add_space(Space::LG);
                    ui.label(Type::Display.rich("Boo").color(theme.foreground));
                    style::muted(ui, theme, &format!("Version {VERSION}"));
                    ui.add_space(Space::MD);
                    ui.horizontal(|ui| {
                        for (label, url) in LINKS {
                            if ui.link(*label).clicked() {
                                link = Some(url);
                            }
                        }
                    });
                    ui.add_space(Space::MD);
                    ui.label(Type::Caption.rich(COPYRIGHT).color(theme.text_secondary));
                    ui.add_space(Space::MD);
                    close |= ui.add(Button::secondary("Close").size(ButtonSize::Lg)).clicked();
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
        crate::style::test_pass(&ctx, egui::RawInput::default(), |ctx| About.show(ctx, &mut open, &mut cx));
        assert!(open);
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let input = egui::RawInput { events: vec![escape], ..Default::default() };
        crate::style::test_pass(&ctx, input, |ctx| About.show(ctx, &mut open, &mut cx));
        assert!(!open);
        assert!(!VERSION.is_empty());
    }
}
