//! The welcome window: pick a theme, learn a few shortcuts. First launch
//! starts the app's welcome tour instead (see [`open_if_first_launch`]);
//! Help ▸ Show Welcome Tour replays that.

use boo_plugin::egui::{self, Color32, Sense, Stroke};
use boo_plugin::serde_json::Value;
use boo_plugin::style::{Button, ButtonSize, Radius, Space, Type};
use boo_plugin::{Command, Host, PluginContext, Window};

use crate::settings_model::Section;
use crate::settings_window;
use crate::style;
use crate::themes::{self, ThemeName};

pub const ID: &str = "welcome";
pub const SHOWN_KEY: &str = "welcomeShown";
pub const DOCS_URL: &str = "https://ph1p.github.io/boo/";

/// The tips: a command as `Menu/Title` and what it does.
pub const TIPS: &[(&str, &str)] = &[
    ("View/Command Palette\u{2026}", "Run any command by name"),
    ("File/Open Folder...", "Open a project folder as a workspace"),
    ("Terminal/Split Right", "Split the pane; drag tabs between panes"),
    ("Terminal/Quick Select", "Label URLs, paths and hashes on screen, then copy one with a key"),
    ("Terminal/Copy Mode", "Move through the scrollback and select with vi keys"),
    ("Boo/Settings...", "Fonts, profiles, rules and shortcuts"),
];

/// The command that starts the app's welcome (icon splash, card, tour).
pub const FIRST_LAUNCH: &str = "app.first_launch";

/// Starts the welcome unless it was shown before. The welcome marks itself
/// shown once finished or skipped, so quitting midway shows it again. A
/// returning user (see [`is_returning_user`]) gets it marked but not shown,
/// as in Swift.
pub fn open_if_first_launch(host: &mut dyn Host, returning_user: bool) -> bool {
    let shown = host.app_setting(SHOWN_KEY).and_then(|v| v.as_bool()).unwrap_or(false);
    if shown {
        return false;
    }
    if returning_user {
        host.set_app_setting(SHOWN_KEY, Value::Bool(true));
        return false;
    }
    host.run_command(FIRST_LAUNCH);
    true
}

/// Whether Boo ran here before: its MCP launcher (Swift's test) or a saved
/// session exists under `~/.boo`.
pub fn is_returning_user() -> bool {
    let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) else {
        return false;
    };
    let boo = std::path::Path::new(&home).join(".boo");
    boo.join("shell-integration").join("boo-mcp").exists() || boo.join("session.json").exists()
}

fn normalize(title: &str) -> String {
    title.trim_end_matches('\u{2026}').trim_end_matches("...").trim().to_lowercase()
}

/// The title a tip shows: `Title` of `Menu/Title`, without the ellipsis.
pub fn tip_title(tip: &str) -> &str {
    let title = tip.split_once('/').map_or(tip, |(_, t)| t);
    title.trim_end_matches('\u{2026}').trim_end_matches("...")
}

/// The shortcut of the command a tip names, matched on title (and menu
/// when the command has one).
pub fn tip_shortcut<'a>(commands: &'a [Command], tip: &str) -> Option<&'a str> {
    let (menu, title) = tip.split_once('/').unwrap_or(("", tip));
    let title = normalize(title);
    let found = |check_menu: bool| {
        commands.iter().find(|c| {
            normalize(&c.title) == title
                && (!check_menu || c.menu.as_deref().is_some_and(|m| m.eq_ignore_ascii_case(menu)))
                && c.shortcut.is_some()
        })
    };
    found(true).or_else(|| found(false)).and_then(|c| c.shortcut.as_deref())
}

#[derive(Default)]
pub struct Welcome {
    themes: Vec<ThemeName>,
    current: String,
    commands: Vec<Command>,
}

impl Window for Welcome {
    fn id(&self) -> &'static str {
        ID
    }

    fn title(&self) -> &'static str {
        "Welcome to Boo"
    }

    fn opened(&mut self, cx: &mut PluginContext) {
        cx.host.set_app_setting(SHOWN_KEY, Value::Bool(true));
        let all = themes::list(cx.host);
        self.themes = themes::STARTERS.iter().filter_map(|s| all.iter().find(|t| t.name == *s).cloned()).collect();
        self.current = themes::current(cx.host);
        self.commands = cx.host.commands();
    }

    fn show(&mut self, ctx: &egui::Context, open: &mut bool, cx: &mut PluginContext) {
        let theme = cx.theme;
        let mut apply: Option<String> = None;
        let mut more_themes = false;
        let mut docs = false;
        let mut close = false;
        egui::Window::new("Welcome to Boo")
            .id(egui::Id::unique("boo.windows.welcome"))
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .fixed_size([536.0, 0.0])
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(style::frame(theme))
            .show(ctx, |ui| {
                style::apply_visuals(ui, theme);
                close |= style::escape(ui);
                // Scrolls on screens shorter than the window.
                let max_height = (ctx.content_rect().height() - 80.0).max(200.0);
                egui::ScrollArea::vertical().max_height(max_height).auto_shrink([false, true]).show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(Space::SM);
                        style::title(ui, theme, "Welcome to Boo");
                        style::muted(
                            ui,
                            theme,
                            "Pick a theme and learn a few shortcuts. You can change everything later in Settings.",
                        );
                    });
                    ui.add_space(Space::LG);
                    boo_plugin::ui::section(ui, theme, "Theme");
                    egui::Grid::new("boo.windows.welcome.themes").spacing([Space::MD, Space::MD]).show(ui, |ui| {
                        for (i, t) in self.themes.iter().enumerate() {
                            if theme_tile(ui, theme, t, t.name == self.current).clicked() {
                                apply = Some(t.name.clone());
                            }
                            if i % 4 == 3 {
                                ui.end_row();
                            }
                        }
                    });
                    if ui.link("More themes, or import one from iTerm2 or Ghostty\u{2026}").clicked() {
                        more_themes = true;
                    }
                    ui.add_space(Space::LG);
                    boo_plugin::ui::section(ui, theme, "Shortcuts");
                    for (tip, detail) in TIPS {
                        // A tip whose command this build lacks is left out.
                        let Some(label) = tip_shortcut(&self.commands, tip).and_then(style::shortcut_label) else {
                            continue;
                        };
                        ui.horizontal(|ui| {
                            let text_width = (ui.available_width() - 96.0).max(120.0);
                            ui.vertical(|ui| {
                                ui.set_width(text_width);
                                ui.label(Type::BodyStrong.rich(tip_title(tip)).color(theme.foreground));
                                ui.label(Type::Body.rich(*detail).color(theme.text_secondary));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                style::key_cap(ui, theme, &label);
                            });
                        });
                        ui.add_space(Space::XS);
                    }
                    ui.add_space(Space::LG);
                    ui.horizontal(|ui| {
                        docs = ui.add(Button::secondary("Documentation").size(ButtonSize::Lg)).clicked();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            close |= ui.add(Button::primary("Get Started").size(ButtonSize::Lg)).clicked();
                        });
                    });
                });
            });
        if let Some(name) = apply {
            themes::apply(cx.host, &name);
            self.current = name;
        }
        if more_themes {
            settings_window::open_at(cx.host, Section::Theme);
        }
        if docs {
            cx.host.open_external(DOCS_URL);
        }
        if close || more_themes {
            *open = false;
        }
    }
}

/// A clickable theme swatch: a light or dark card with the name.
fn theme_tile(ui: &mut egui::Ui, theme: &boo_plugin::Theme, t: &ThemeName, current: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(120.0, 54.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect.expand(2.0));
        let (bg, fg) = if t.dark {
            (Color32::from_rgb(0x1e, 0x1f, 0x24), Color32::from_rgb(0xe4, 0xe4, 0xe7))
        } else {
            (Color32::from_rgb(0xf7, 0xf7, 0xf5), Color32::from_rgb(0x2a, 0x2a, 0x2e))
        };
        let stroke = if current {
            Stroke::new(2.0, theme.accent)
        } else if response.hovered() {
            Stroke::new(1.0, theme.foreground)
        } else {
            Stroke::new(1.0, theme.border)
        };
        painter.rect(rect, Radius::corners(Radius::CONTROL), bg, stroke, egui::StrokeKind::Inside);
        painter.text(
            rect.left_top() + egui::vec2(Space::MD, Space::MD),
            egui::Align2::LEFT_TOP,
            "$ boo",
            Type::MonoBody.font(),
            fg.gamma_multiply(0.7),
        );
        painter.text(
            rect.left_bottom() + egui::vec2(Space::MD, -Space::MD),
            egui::Align2::LEFT_BOTTOM,
            &t.name,
            Type::Body.font(),
            fg,
        );
    }
    response.on_hover_text(&t.name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::{RecordingHost, TerminalContext, Theme};

    #[test]
    fn first_launch_starts_the_welcome_until_it_is_seen() {
        let mut host = RecordingHost::new();
        assert!(open_if_first_launch(&mut host, false));
        assert_eq!(host.calls_to("run_command"), vec!["run_command app.first_launch"]);
        assert!(host.calls_to("open_window").is_empty());
        // The welcome marks itself shown when finished or skipped.
        assert_eq!(host.app_settings.get(SHOWN_KEY), None);
        host.set_app_setting(SHOWN_KEY, Value::Bool(true));
        assert!(!open_if_first_launch(&mut host, false));
        assert_eq!(host.calls_to("run_command").len(), 1);
    }

    #[test]
    fn returning_users_are_marked_but_not_welcomed() {
        let mut host = RecordingHost::new();
        assert!(!open_if_first_launch(&mut host, true));
        assert!(host.calls_to("open_window").is_empty());
        assert_eq!(host.app_settings.get(SHOWN_KEY), Some(&Value::Bool(true)));
    }

    #[test]
    fn tips_find_shortcuts_by_title() {
        let commands = vec![
            Command::new("window.palette", "Command Palette").menu("View").shortcut("Primary+Shift+P"),
            Command::new("pane.split", "Split Right").menu("Pane").shortcut("Primary+D"),
            Command::new("x", "Copy Mode").menu("Terminal"),
        ];
        assert_eq!(tip_shortcut(&commands, TIPS[0].0), Some("Primary+Shift+P"));
        assert_eq!(tip_shortcut(&commands, "Terminal/Split Right"), Some("Primary+D"), "any menu");
        assert_eq!(tip_shortcut(&commands, "Terminal/Copy Mode"), None, "no shortcut");
        assert_eq!(tip_title(TIPS[1].0), "Open Folder");
    }

    #[test]
    fn opening_marks_shown_and_lists_starters() {
        let mut host = RecordingHost::new();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut welcome = Welcome::default();
        welcome.opened(&mut PluginContext::new("windows", &terminal, &theme, &mut host));
        assert_eq!(welcome.themes.len(), themes::STARTERS.len());
        assert_eq!(welcome.current, "Boo Dark");
        assert_eq!(host.app_settings.get(SHOWN_KEY), Some(&Value::Bool(true)));

        let ctx = boo_plugin::style::context();
        let mut open = true;
        let mut cx = PluginContext::new("windows", &terminal, &theme, &mut host);
        crate::style::test_pass(&ctx, egui::RawInput::default(), |ctx| welcome.show(ctx, &mut open, &mut cx));
        assert!(open);
    }
}
