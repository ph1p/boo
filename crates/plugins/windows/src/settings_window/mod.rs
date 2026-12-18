//! The settings window: its own OS window with a sidebar of sections and a
//! page of grouped form rows each, like a macOS preferences window.
//! App settings go through `Host::app_setting`, plugin settings through
//! `Host::plugin_setting`, with the defaults `AppSettings` uses.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use boo_plugin::egui::{self, vec2, Rect};
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::serde_json::Value;
use boo_plugin::style::{
    chevron_box, paint_chevron_box, Button, ButtonSize, Radius, Select, Size, Slider, Space, Type,
};
use boo_plugin::{
    Command, FieldKind, FilePick, Host, Manifest, NativeFrame, NativeWindow, PluginContext, SettingField, Theme,
    ThemePreview, Window,
};

use crate::form;
use crate::settings_model::{self as model, Field, Kind, Section};
use crate::settings_pages;
use crate::shortcuts::{self, Capture, Rule};
use crate::theme_cards;
use crate::themes::{self, ThemeName};

mod fields;
mod lists;

use fields::*;

pub const ID: &str = "settings";

/// The section the next opening shows, set by [`open_at`].
static PENDING: Mutex<Option<Section>> = Mutex::new(None);

/// Opens the settings window at `section`.
pub fn open_at(host: &mut dyn Host, section: Section) {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(section);
    host.open_window(ID);
}

fn take_pending() -> Option<Section> {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// A plugin setting as its field reads it: the stored value coerced to the
/// field's kind, else the field's default.
pub fn plugin_value(host: &dyn Host, plugin: &str, field: &SettingField) -> Value {
    let stored = host.plugin_setting(plugin, field.key).filter(|v| !v.is_null());
    let Some(stored) = stored else { return field.default_value() };
    match &field.kind {
        FieldKind::Bool { default } => Value::Bool(model::as_bool(&stored).unwrap_or(*default)),
        FieldKind::Text { default, .. } => match stored {
            Value::String(s) => Value::String(s),
            Value::Number(n) => Value::from(n.to_string()),
            _ => Value::from(*default),
        },
        FieldKind::Number { default, min, max, .. } => {
            let v = stored.as_f64().or_else(|| stored.as_str().and_then(|s| s.trim().parse().ok()));
            Value::from(v.map_or(*default, |v| v.clamp(*min, *max)))
        }
        FieldKind::Choice { default, options } => {
            let v = stored.as_str().filter(|s| options.contains(s)).unwrap_or(default);
            Value::from(v)
        }
    }
}

/// The sidebar: Swift's section groups, in its order.
const SIDEBAR: &[(&str, &[Section])] = &[
    ("General", &[Section::General, Section::Notifications, Section::Permissions]),
    ("Keyboard", &[Section::Shortcuts]),
    ("Terminal", &[Section::Terminal, Section::Profiles, Section::Rules, Section::Recordings]),
    ("Appearance", &[Section::Theme, Section::Fonts, Section::Layout, Section::StatusBar]),
    ("Apps", &[Section::Editor, Section::Browser]),
    ("Plugins", &[Section::Agents, Section::Plugins]),
    ("Advanced", &[Section::Developer]),
];
/// The sidebar island's width.
const SIDEBAR_WIDTH: f32 = 200.0;
/// The size Settings opens at, and the smallest it gets.
pub const SIZE: [f32; 2] = [720.0, 520.0];
pub const MIN_SIZE: [f32; 2] = [620.0, 400.0];

#[derive(Default)]
pub struct SettingsWindow {
    section: Option<Section>,
    query: String,
    focus: bool,
    themes: Vec<ThemeName>,
    /// The terminal colors of each theme, by name, for its card.
    previews: HashMap<String, ThemePreview>,
    commands: Vec<Command>,
    plugins: Vec<Manifest>,
    /// Text fields being edited, by key; written when they lose focus.
    editing: HashMap<String, String>,
    /// Installed font families, asked of the host once (empty when it cannot list them).
    fonts: Vec<String>,
    fonts_loaded: bool,
    /// The font field whose suggestions stay up while the pointer is down on one.
    font_hold: Option<String>,
    /// Plugin groups folded on the Plugins page, by plugin id.
    folded: HashSet<String>,
    /// The pages that keep their own state (profiles, rules, recordings...).
    pages: settings_pages::Pages,
}

impl SettingsWindow {
    /// The pages with their own state, for tests and snapshots.
    pub fn pages_mut(&mut self) -> &mut settings_pages::Pages {
        &mut self.pages
    }

    fn section(&self) -> Section {
        self.section.unwrap_or(Section::General)
    }

    fn refresh(&mut self, host: &dyn Host) {
        self.refresh_themes(host);
        self.commands = host.commands();
        let mut plugins = host.plugins();
        plugins.sort_by(|a, b| a.order.cmp(&b.order).then(a.name.cmp(b.name)));
        self.plugins = plugins;
        self.pages.refresh(host);
    }

    /// The theme list and each theme's card colors.
    fn refresh_themes(&mut self, host: &dyn Host) {
        self.themes = themes::list(host);
        self.previews = self
            .themes
            .iter()
            .map(|t| (t.name.clone(), host.theme_preview(&t.name).unwrap_or_else(|| ThemePreview::fallback(t.dark))))
            .collect();
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        let search = form::search(ui, theme, &mut self.query, "Search");
        if self.focus {
            search.request_focus();
            self.focus = false;
        }
        ui.add_space(Space::XS);
        egui::ScrollArea::vertical().id_salt("boo.windows.settings.sidebar").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for (heading, sections) in SIDEBAR {
                form::sidebar_heading(ui, theme, heading);
                for &section in *sections {
                    let selected = self.query.trim().is_empty() && self.section() == section;
                    if form::sidebar_row(ui, theme, section.icon(), section.title(), selected).clicked() {
                        self.section = Some(section);
                        self.query.clear();
                    }
                }
            }
        });
    }

    fn page(&mut self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host) {
        if !self.query.trim().is_empty() {
            form::page_title(ui, theme, "Search Results");
            self.search_results(ui, theme, host);
            return;
        }
        let section = self.section();
        form::page_title(ui, theme, section.title());
        if section == Section::Plugins {
            self.plugin_list(ui, theme, host);
        }
        // The theme cards come right after Appearance Mode, the first group,
        // which decides what a card picks.
        for (i, group) in section.groups().iter().enumerate() {
            if section == Section::Theme && i == 1 {
                self.theme_cards(ui, theme, host);
                self.custom_themes(ui, theme, host);
            }
            form::group(ui, theme, group.title, |g| {
                for field in group.fields {
                    self.field(g, host, field);
                }
            });
        }
        let home = self.pages.home();
        match section {
            Section::Shortcuts => self.shortcut_list(ui, theme, host, ""),
            Section::General => self.settings_file(ui, theme, host, &home),
            Section::Permissions => self.pages.permissions.show(ui, theme, host, &home),
            Section::Profiles => self.pages.profiles.show(ui, theme, host),
            Section::Rules => self.pages.rules.show(ui, theme, host),
            Section::Recordings => self.pages.recordings.show(ui, theme, host, &home),
            Section::StatusBar => settings_pages::status_bar::show(ui, theme, host),
            _ => {}
        }
    }

    /// General › Settings File: open `settings.json` in the editor or show
    /// it in the file manager.
    fn settings_file(&mut self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host, home: &std::path::Path) {
        let path = settings_pages::boo_dir(home).join("settings.json");
        let shown = path.to_string_lossy().into_owned();
        form::group(ui, theme, "Settings File", |g| {
            g.row("Open settings.json", &shown, |ui| {
                if ui.add(Button::secondary("Open").size(ButtonSize::Sm)).clicked() {
                    host.open_in_editor(&shown);
                }
            });
            let label = if cfg!(target_os = "macos") { "Reveal in Finder" } else { "Show in File Manager" };
            g.row(label, "", |ui| {
                if ui.add(Button::secondary("Reveal").size(ButtonSize::Sm)).clicked() {
                    host.reveal(&shown);
                }
            });
        });
        form::group(ui, theme, "Welcome", |g| {
            g.row("Welcome tour", "Walks through the window: workspaces, tabs, the sidebar and agents.", |ui| {
                if ui.add(Button::secondary("Show Now").size(ButtonSize::Sm)).clicked() {
                    host.run_command("app.welcome_tour");
                }
            });
            // Reset stores `false`; finishing the welcome stores `true`.
            let shown = host.app_setting(crate::welcome::SHOWN_KEY).and_then(|v| v.as_bool());
            let reset = shown == Some(false);
            let help = if reset {
                "The welcome screen and tour show on the next launch."
            } else {
                "Shows the welcome screen and tour again on the next launch."
            };
            g.row("Reset welcome", help, |ui| {
                if ui.add_enabled(!reset, Button::secondary("Reset").size(ButtonSize::Sm)).clicked() {
                    crate::welcome::reset(host);
                }
            });
        });
    }

    fn search_results(&mut self, ui: &mut egui::Ui, theme: &Theme, host: &mut dyn Host) {
        let query = self.query.trim().to_lowercase();
        let mut any = false;
        let mut jump: Option<Section> = None;
        for hit in model::search(&query) {
            any = true;
            let head = form::Head { title: &hit.title(), link: Some("Go to page"), ..form::Head::default() };
            let shown = form::group_with(ui, theme, head, |g| {
                for field in &hit.fields {
                    self.field(g, host, field);
                }
            });
            if shown.link_clicked {
                jump = Some(hit.section);
            }
        }
        for manifest in self.plugins.clone() {
            let fields: Vec<&SettingField> = manifest
                .settings
                .iter()
                .filter(|f| {
                    manifest.name.to_lowercase().contains(&query)
                        || [f.label, f.help, f.key].iter().any(|s| s.to_lowercase().contains(&query))
                })
                .collect();
            if fields.is_empty() {
                continue;
            }
            any = true;
            let title = format!("{} \u{203A} {}", Section::Plugins.title(), manifest.name);
            let head = form::Head { title: &title, link: Some("Go to page"), ..form::Head::default() };
            let shown = form::group_with(ui, theme, head, |g| {
                for field in fields {
                    self.plugin_field(g, host, manifest.id, field);
                }
            });
            if shown.link_clicked {
                jump = Some(Section::Plugins);
            }
        }
        let mac = cfg!(target_os = "macos");
        let overrides = shortcuts::read_overrides(host);
        let rows = shortcuts::entries(&self.commands, &overrides);
        if rows.iter().any(|e| shortcuts::matches(e, &query, mac)) {
            any = true;
            self.shortcut_list(ui, theme, host, &query);
        }
        if !any {
            form::group(ui, theme, "", |g| g.note("No matching settings"));
        }
        if let Some(section) = jump {
            self.section = Some(section);
            self.query.clear();
        }
    }

    /// The whole window: a backdrop with the title band, a sidebar island
    /// and the page island.
    fn draw(&mut self, ui: &mut egui::Ui, frame: NativeFrame, theme: &Theme, host: &mut dyn Host) {
        form::apply_visuals(ui, theme);
        // Under the window material the desktop's blur shows through the
        // backdrop and the sidebar; the page stays opaque to read.
        let body = boo_plugin::ui::native_backdrop(ui, frame, theme, "Settings");
        let side = Rect::from_min_size(body.min, vec2(SIDEBAR_WIDTH, body.height()));
        let page = Rect::from_min_max(egui::pos2(side.right() + form::GAP, body.top()), body.max);

        form::island(ui, side, theme.surface.gamma_multiply(frame.island_alpha), theme);
        form::in_rect(ui, side.shrink(form::INSET), |ui| self.sidebar(ui, theme));

        form::island(ui, page, theme.surface, theme);
        form::in_rect(ui, page.shrink(1.0), |ui| {
            egui::ScrollArea::vertical().id_salt("boo.windows.settings.page").auto_shrink(false).show(ui, |ui| {
                egui::Frame::new().inner_margin(Space::margin_xy(Space::XXL, Space::XL)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    self.page(ui, theme, host);
                });
            });
        });
    }
}

impl Window for SettingsWindow {
    fn id(&self) -> &'static str {
        ID
    }

    fn title(&self) -> &'static str {
        "Settings"
    }

    fn command_title(&self) -> Option<&'static str> {
        Some("Settings\u{2026}")
    }

    fn shortcut(&self) -> Option<&'static str> {
        Some("Primary+Comma")
    }

    fn menu(&self) -> Option<&'static str> {
        Some("Boo")
    }

    fn native(&self) -> Option<NativeWindow> {
        Some(NativeWindow::new(SIZE, MIN_SIZE))
    }

    fn open_page(&mut self, page: &str) {
        if let Some(section) = Section::from_page(page) {
            self.section = Some(section);
            self.query.clear();
        }
    }

    fn opened(&mut self, cx: &mut PluginContext) {
        if let Some(section) = take_pending() {
            self.section = Some(section);
            self.query.clear();
        }
        self.editing.clear();
        self.refresh(cx.host);
        self.focus = true;
    }

    fn show_native(&mut self, ui: &mut egui::Ui, frame: NativeFrame, _open: &mut bool, cx: &mut PluginContext) {
        // Settings opened again while already open: jump to the section.
        if let Some(section) = take_pending() {
            self.section = Some(section);
            self.query.clear();
        }
        let theme = cx.theme;
        self.draw(ui, frame, theme, cx.host);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::serde_json::json;
    use boo_plugin::{RecordingHost, TerminalContext};

    /// Serializes the tests that touch the shared pending section.
    static PENDING_TESTS: Mutex<()> = Mutex::new(());

    const FIELDS: &[SettingField] = &[
        SettingField::bool("compact", "Compact", false),
        SettingField::number("depth", "Depth", 3.0, 1.0, 10.0),
        SettingField::choice("sort", "Sort", "name", &["name", "size"]),
        SettingField::text("filter", "Filter", "*.rs"),
    ];

    #[test]
    fn plugin_values_fall_back_to_defaults() {
        let mut host = RecordingHost::new();
        assert_eq!(plugin_value(&host, "p", &FIELDS[0]), json!(false));
        assert_eq!(plugin_value(&host, "p", &FIELDS[3]), json!("*.rs"));
        host.set_plugin_setting("p", "depth", json!(50));
        assert_eq!(plugin_value(&host, "p", &FIELDS[1]), json!(10.0), "clamped");
        host.set_plugin_setting("p", "sort", json!("color"));
        assert_eq!(plugin_value(&host, "p", &FIELDS[2]), json!("name"), "unknown option");
        host.set_plugin_setting("p", "sort", json!("size"));
        assert_eq!(plugin_value(&host, "p", &FIELDS[2]), json!("size"));
        host.set_plugin_setting("p", "compact", json!("yes"));
        assert_eq!(plugin_value(&host, "p", &FIELDS[0]), json!(true));
    }

    #[test]
    fn open_at_picks_the_section() {
        let _lock = PENDING_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let mut host = RecordingHost::new();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut window = SettingsWindow::default();
        open_at(&mut host, Section::Theme);
        assert_eq!(host.calls_to("open_window"), vec!["open_window settings"]);
        window.opened(&mut PluginContext::new("windows", &terminal, &theme, &mut host));
        assert_eq!(window.section(), Section::Theme);
    }

    #[test]
    fn open_page_picks_the_section() {
        let mut host = RecordingHost::new();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut window = SettingsWindow::default();
        window.open_page("status-bar");
        window.opened(&mut PluginContext::new("windows", &terminal, &theme, &mut host));
        assert_eq!(window.section(), Section::StatusBar);
        assert!(Section::ALL.into_iter().all(|section| Section::from_page(&section.page()) == Some(section)));
    }

    /// One frame of the window as the native viewport draws it.
    fn draw_pass(ctx: &egui::Context, window: &mut SettingsWindow, open: &mut bool, cx: &mut PluginContext) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(SIZE[0], SIZE[1]))),
            ..Default::default()
        };
        ctx.run_ui(input, |ui| window.show_native(ui, NativeFrame::default(), open, cx)).textures_delta.clear();
    }

    #[test]
    fn opens_natively() {
        let window = SettingsWindow::default();
        let spec = window.native().expect("settings is a native window");
        assert_eq!(spec.size, SIZE);
        assert_eq!(spec.min_size, MIN_SIZE);
    }

    #[test]
    fn every_section_draws() {
        let _lock = PENDING_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let mut host = RecordingHost::new();
        host.manifests = vec![Manifest::new("demo", "Demo", "D").description("A demo").settings(FIELDS)];
        host.commands = vec![Command::new("x", "Thing").menu("View").shortcut("Primary+T")];
        host.app_settings.insert("autoTheme".into(), json!(true));
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let home = std::env::temp_dir().join(format!("boo-settings-draw-{}", std::process::id()));
        let mut window = SettingsWindow { pages: settings_pages::Pages::with_home(&home), ..Default::default() };
        window.opened(&mut PluginContext::new("windows", &terminal, &theme, &mut host));
        let ctx = boo_plugin::style::context();
        for section in Section::ALL {
            window.section = Some(section);
            let mut open = true;
            let mut cx = PluginContext::new("windows", &terminal, &theme, &mut host);
            draw_pass(&ctx, &mut window, &mut open, &mut cx);
            assert!(open, "{section:?}");
        }
        window.query = "font".into();
        let mut open = true;
        let mut cx = PluginContext::new("windows", &terminal, &theme, &mut host);
        draw_pass(&ctx, &mut window, &mut open, &mut cx);
        // Listing the installed fonts only reads.
        let writes = host.calls.iter().filter(|c| c.starts_with("control") && !c.starts_with("control list_fonts"));
        assert_eq!(writes.count(), 0, "drawing changes nothing");
        assert!(host.app_settings.len() == 1);
    }
}
