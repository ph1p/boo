//! Custom themes on the Theme page: the list, and a form for one theme's
//! colors with a live preview. Themes are `customThemesV2` entries.

use boo_plugin::egui::{vec2, Color32, Sense, Ui};
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::serde_json::{json, Map, Value};
use boo_plugin::style::{Button, ButtonSize, Icon, Space, Type};
use boo_plugin::{FilePick, Host, Theme, ThemePreview};

use super::{button_bar, text_field, unique_name, FIELD_WIDTH};
use crate::{form, theme_cards, themes};

pub type Rgb = [u8; 3];

/// `#RRGGBB` (the `#` optional) into channels.
pub fn parse_hex(text: &str) -> Option<Rgb> {
    let hex = text.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

pub fn format_hex(c: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

fn rgb_json(c: Rgb) -> Value {
    json!({ "r": c[0], "g": c[1], "b": c[2] })
}

fn rgb_from(value: Option<&Value>) -> Option<Rgb> {
    let value = value?;
    let channel = |key: &str| value.get(key).and_then(Value::as_f64).map(|v| v.clamp(0.0, 255.0).round() as u8);
    Some([channel("r")?, channel("g")?, channel("b")?])
}

fn color(c: Rgb) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn rgb(c: Color32) -> Rgb {
    [c.r(), c.g(), c.b()]
}

/// The ANSI color names, in palette order.
pub const ANSI_NAMES: [&str; 16] = [
    "Black",
    "Red",
    "Green",
    "Yellow",
    "Blue",
    "Magenta",
    "Cyan",
    "White",
    "Bright Black",
    "Bright Red",
    "Bright Green",
    "Bright Yellow",
    "Bright Blue",
    "Bright Magenta",
    "Bright Cyan",
    "Bright White",
];

/// One custom theme as the form edits it.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    /// The name it was saved under; None for a new theme.
    pub original: Option<String>,
    pub name: String,
    pub background: Rgb,
    pub foreground: Rgb,
    pub cursor: Rgb,
    pub selection: Rgb,
    pub ansi: [Rgb; 16],
    /// None for the accent generated from the palette.
    pub accent: Option<Rgb>,
    /// Keys the form does not know, written back as they were.
    pub rest: Map<String, Value>,
}

impl Draft {
    /// A theme seeded from `preview` (the theme in use).
    pub fn from_preview(name: String, p: &ThemePreview) -> Self {
        let mut ansi = [[0; 3]; 16];
        for (slot, c) in ansi.iter_mut().zip(p.ansi) {
            *slot = rgb(c);
        }
        let selection = rgb(p.ansi[4]);
        Self {
            original: None,
            name,
            background: rgb(p.background),
            foreground: rgb(p.foreground),
            cursor: rgb(p.cursor),
            selection,
            ansi,
            accent: None,
            rest: Map::new(),
        }
    }

    /// A stored `customThemesV2` entry; None when a color is missing.
    pub fn from_json(value: &Value) -> Option<Self> {
        let list = value.get("ansiColors")?.as_array()?;
        let mut ansi = [[0; 3]; 16];
        for (i, slot) in ansi.iter_mut().enumerate() {
            *slot = rgb_from(list.get(i)).unwrap_or(ansi_fallback(i));
        }
        let name = value.get("name")?.as_str()?.to_string();
        let mut rest = value.as_object()?.clone();
        for key in ["name", "foreground", "background", "cursor", "selectionHex", "ansiColors", "accentHex"] {
            rest.remove(key);
        }
        Some(Self {
            original: Some(name.clone()),
            name,
            background: rgb_from(value.get("background"))?,
            foreground: rgb_from(value.get("foreground"))?,
            cursor: rgb_from(value.get("cursor"))?,
            selection: value.get("selectionHex").and_then(Value::as_str).and_then(parse_hex).unwrap_or([77, 128, 230]),
            ansi,
            accent: value.get("accentHex").and_then(Value::as_str).and_then(parse_hex),
            rest,
        })
    }

    pub fn to_json(&self) -> Value {
        let mut map = self.rest.clone();
        map.insert("name".into(), json!(self.name.trim()));
        map.insert("foreground".into(), rgb_json(self.foreground));
        map.insert("background".into(), rgb_json(self.background));
        map.insert("cursor".into(), rgb_json(self.cursor));
        map.insert("selectionHex".into(), json!(format_hex(self.selection)));
        map.insert("ansiColors".into(), Value::Array(self.ansi.iter().map(|c| rgb_json(*c)).collect()));
        match self.accent {
            Some(accent) => map.insert("accentHex".into(), json!(format_hex(accent))),
            None => map.remove("accentHex"),
        };
        Value::Object(map)
    }

    pub fn dark(&self) -> bool {
        let [r, g, b] = self.background.map(f32::from);
        (0.299 * r + 0.587 * g + 0.114 * b) / 255.0 < 0.5
    }

    pub fn preview(&self) -> ThemePreview {
        let mut ansi = [Color32::BLACK; 16];
        for (slot, c) in ansi.iter_mut().zip(self.ansi) {
            *slot = color(c);
        }
        ThemePreview {
            background: color(self.background),
            foreground: color(self.foreground),
            cursor: color(self.cursor),
            ansi,
            dark: self.dark(),
        }
    }
}

/// A gray ramp for a stored theme with a short palette.
fn ansi_fallback(i: usize) -> Rgb {
    let v = if i < 8 { 128 } else { 200 };
    [v, v, v]
}

/// `customThemesV2` with `draft` saved: over its old entry, else appended.
/// The name must not clash with a built-in theme or another custom one.
pub fn saved(list: &[Value], draft: &Draft) -> Result<Vec<Value>, String> {
    let name = draft.name.trim();
    if name.is_empty() {
        return Err("A theme needs a name.".into());
    }
    let built_in = themes::BUILT_IN.iter().any(|(n, _)| *n == name);
    let custom = list.iter().any(|t| {
        let n = t.get("name").and_then(Value::as_str);
        n == Some(name) && n != draft.original.as_deref()
    });
    if built_in || custom {
        return Err(format!("A theme named \u{201c}{name}\u{201d} already exists."));
    }
    let mut list = list.to_vec();
    let index = draft
        .original
        .as_deref()
        .and_then(|old| list.iter().position(|t| t.get("name").and_then(Value::as_str) == Some(old)));
    match index {
        Some(i) => list[i] = draft.to_json(),
        None => list.push(draft.to_json()),
    }
    Ok(list)
}

/// `list` with the theme `entry` added: a `customThemesV2` entry as the
/// host's `import_theme` reads it from a file. A name already taken gets a
/// number. Returns the list and the name it was stored under.
pub fn imported(list: &[Value], entry: &Value) -> Result<(Vec<Value>, String), String> {
    let mut draft = Draft::from_json(entry).ok_or("The theme could not be read.")?;
    draft.original = None;
    draft.name = free_name(list, draft.name.trim());
    let name = draft.name.clone();
    Ok((saved(list, &draft)?, name))
}

/// A name no built-in or custom theme has.
pub fn free_name(list: &[Value], name: &str) -> String {
    unique_name(name, |n| {
        themes::BUILT_IN.iter().any(|(b, _)| *b == n)
            || list.iter().any(|t| t.get("name").and_then(Value::as_str) == Some(n))
    })
}

#[derive(Clone, Debug, PartialEq)]
enum Action {
    Use(String),
    Edit(String),
    Duplicate(String),
    Delete(String),
}

fn menu_owner() -> boo_plugin::egui::Id {
    boo_plugin::egui::Id::unique("boo.windows.settings.themes.menu")
}

#[derive(Default)]
pub struct Editor {
    draft: Option<Draft>,
    deleting: Option<String>,
    error: Option<String>,
    /// Search box of the Ghostty catalog, the query `catalog_hits` answers.
    catalog_query: String,
    catalog_asked: String,
    catalog_hits: Vec<String>,
}

fn custom(host: &dyn Host) -> Vec<Value> {
    host.app_setting("customThemesV2").and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

impl Editor {
    pub fn draft(&self) -> Option<&Draft> {
        self.draft.as_ref()
    }

    /// Opens a new theme seeded from the theme in use.
    pub fn create(&mut self, host: &dyn Host) {
        let current = themes::current(host);
        let preview = host.theme_preview(&current).unwrap_or_else(|| ThemePreview::fallback(true));
        let name = free_name(&custom(host), &format!("{current} Copy"));
        self.draft = Some(Draft::from_preview(name, &preview));
        self.error = None;
    }

    fn run(&mut self, host: &mut dyn Host, action: Action) {
        let list = custom(host);
        let find = |name: &str| list.iter().find(|t| t.get("name").and_then(Value::as_str) == Some(name));
        match action {
            Action::Use(name) => themes::apply(host, &name),
            Action::Edit(name) => {
                self.draft = find(&name).and_then(Draft::from_json);
                self.error = self.draft.is_none().then(|| format!("\u{201c}{name}\u{201d} can't be read."));
            }
            Action::Duplicate(name) => {
                if let Some(mut draft) = find(&name).and_then(Draft::from_json) {
                    draft.original = None;
                    draft.name = free_name(&list, &format!("{name} Copy"));
                    self.draft = Some(draft);
                    self.error = None;
                }
            }
            Action::Delete(name) => self.deleting = Some(name),
        }
    }

    /// Asks for a theme file (iTerm2 `.itermcolors` or a Ghostty theme, which
    /// has no extension) and adds it to `customThemesV2`.
    pub fn import(&mut self, host: &mut dyn Host) {
        self.error = None;
        let Some(path) = host.pick_path(FilePick::file("Import Theme")) else { return };
        self.import_arg(host, json!({ "path": path.to_string_lossy() }));
    }

    /// Adds the bundled Ghostty theme called `name`.
    pub fn import_named(&mut self, host: &mut dyn Host, name: &str) {
        self.error = None;
        self.import_arg(host, json!({ "name": name }));
    }

    fn import_arg(&mut self, host: &mut dyn Host, args: Value) {
        let reply = host.control("import_theme", args);
        let result = match (reply.get("ok").and_then(Value::as_bool), reply.get("theme")) {
            (Some(false), _) => Err(reply.get("error").and_then(Value::as_str).unwrap_or("Import failed.").to_string()),
            (_, Some(entry)) => imported(&custom(host), entry),
            _ => Err("Boo could not import this file.".to_string()),
        };
        match result {
            Ok((list, name)) => {
                host.set_app_setting("customThemesV2", Value::Array(list));
                host.toast_kind(&format!("Imported \u{201c}{name}\u{201d}."), boo_plugin::ToastKind::Success);
            }
            Err(error) => self.error = Some(error),
        }
    }

    /// Saves the draft into `customThemesV2` and applies it.
    pub fn save(&mut self, host: &mut dyn Host) -> Result<(), String> {
        let Some(draft) = &self.draft else { return Ok(()) };
        let list = saved(&custom(host), draft)?;
        let name = draft.name.trim().to_string();
        let renamed_current = draft.original.as_deref().is_some_and(|old| old != name && themes::current(host) == old);
        host.set_app_setting("customThemesV2", Value::Array(list));
        if draft.original.is_none() || renamed_current || themes::current(host) == name {
            themes::apply(host, &name);
        }
        self.draft = None;
        self.error = None;
        Ok(())
    }

    /// Removes `name`; the theme in use falls back to Boo Dark.
    pub fn delete(&mut self, host: &mut dyn Host, name: &str) {
        let list: Vec<Value> =
            custom(host).into_iter().filter(|t| t.get("name").and_then(Value::as_str) != Some(name)).collect();
        host.set_app_setting("customThemesV2", Value::Array(list));
        if themes::current(host) == name {
            themes::apply(host, "Boo Dark");
        }
        if self.draft.as_ref().is_some_and(|d| d.original.as_deref() == Some(name)) {
            self.draft = None;
        }
        self.deleting = None;
    }

    pub fn show(&mut self, ui: &mut Ui, theme: &Theme, host: &mut dyn Host) {
        if let Some(action) = ActionMenu::<Action>::take(ui.ctx(), menu_owner()) {
            self.run(host, action);
        }
        let list = custom(host);
        let current = themes::current(host);
        let editing = self.draft.as_ref().and_then(|d| d.original.clone());
        let mut chosen = None;
        let mut confirmed = None;
        let mut create = false;
        let mut import = false;
        let mut catalog_pick: Option<String> = None;
        form::group(ui, theme, "Custom Themes", |g| {
            if list.is_empty() {
                g.note("Themes you make or import show up here.");
            }
            for entry in &list {
                let Some(name) = entry.get("name").and_then(Value::as_str) else { continue };
                if self.deleting.as_deref() == Some(name) {
                    g.row(&format!("Delete \u{201c}{name}\u{201d}?"), "", |ui| {
                        if ui.add(Button::destructive("Delete").size(ButtonSize::Sm)).clicked() {
                            confirmed = Some(Some(name.to_string()));
                        }
                        if ui.add(Button::secondary("Cancel").size(ButtonSize::Sm)).clicked() {
                            confirmed = Some(None);
                        }
                    });
                    continue;
                }
                let detail = if name == current { "In use" } else { "" };
                let response = g.item(Some(Icon::Palette), name, detail, editing.as_deref() == Some(name));
                if response.double_clicked() {
                    chosen = None;
                    self.run(host, Action::Edit(name.to_string()));
                } else if response.clicked() || response.secondary_clicked() {
                    chosen = Some(name.to_string());
                }
            }
            g.block(|ui| {
                form::search(ui, theme, &mut self.catalog_query, "Search Ghostty themes by name");
            });
            let query = self.catalog_query.trim().to_string();
            if query != self.catalog_asked {
                self.catalog_hits = if query.is_empty() {
                    Vec::new()
                } else {
                    let reply = host.control("search_themes", json!({ "query": query }));
                    reply
                        .get("themes")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                        .unwrap_or_default()
                };
                self.catalog_asked = query.clone();
            }
            for hit in &self.catalog_hits {
                if g.item(Some(Icon::Palette), hit, "Add", false).clicked() {
                    catalog_pick = Some(hit.clone());
                }
            }
            button_bar(g, |ui| {
                if ui.add(Button::secondary("New Theme\u{2026}").size(ButtonSize::Sm).icon(Icon::Plus)).clicked() {
                    create = true;
                }
                if ui.add(Button::secondary("Import\u{2026}").size(ButtonSize::Sm)).clicked() {
                    import = true;
                }
            });
            if self.draft.is_none() {
                if let Some(error) = &self.error {
                    g.block(|ui| ui.label(form::SECONDARY.rich(error.as_str()).color(theme.error)));
                }
            }
        });
        if let Some(name) = catalog_pick {
            self.import_named(host, &name);
        }
        if import {
            self.import(host);
        }
        match confirmed {
            Some(Some(name)) => self.delete(host, &name),
            Some(None) => self.deleting = None,
            None => {}
        }
        if create {
            self.create(host);
        }
        if let Some(name) = chosen {
            theme_menu(&name, name == current).show(ui.ctx(), menu_owner());
        }
        if self.draft.is_some() {
            self.editor(ui, theme, host);
        }
    }

    fn editor(&mut self, ui: &mut Ui, theme: &Theme, host: &mut dyn Host) {
        let error = self.error.clone();
        let Some(draft) = self.draft.as_mut() else { return };
        let mut action = None;
        let title = if draft.original.is_none() { "New Theme" } else { "Edit Theme" };
        form::group(ui, theme, title, |g| {
            let preview = draft.preview();
            g.block(|ui| {
                let width = ui.available_width().min(320.0);
                let (rect, _) = ui.allocate_exact_size(vec2(width, 96.0), Sense::hover());
                theme_cards::paint_preview(ui, rect, &preview);
            });
            g.row("Name", "", |ui| text_field(ui, "Name", &mut draft.name, "My Theme", FIELD_WIDTH));
            g.row("Background", "", |ui| color_row(ui, theme, &mut draft.background));
            g.row("Text", "", |ui| color_row(ui, theme, &mut draft.foreground));
            g.row("Cursor", "", |ui| color_row(ui, theme, &mut draft.cursor));
            g.row("Selection", "", |ui| color_row(ui, theme, &mut draft.selection));
            g.row("Accent", "Automatic picks one from the palette.", |ui| {
                let mut automatic = draft.accent.is_none();
                if let Some(accent) = draft.accent.as_mut() {
                    color_row(ui, theme, accent);
                }
                if form::switch(ui, &mut automatic, "Automatic").changed() {
                    draft.accent = (!automatic).then_some(draft.ansi[4]);
                }
            });
            for (label, range) in [("Normal", 0..8), ("Bright", 8..16)] {
                g.row(label, "", |ui| {
                    for i in range.rev() {
                        ui.color_edit_button_srgb(&mut draft.ansi[i]).on_hover_text(ANSI_NAMES[i]);
                    }
                });
            }
            if let Some(error) = &error {
                g.block(|ui| ui.label(form::SECONDARY.rich(error.as_str()).color(theme.error)));
            }
            button_bar(g, |ui| {
                if ui.add(Button::primary("Save").size(ButtonSize::Sm)).clicked() {
                    action = Some(true);
                }
                if ui.add(Button::secondary("Cancel").size(ButtonSize::Sm)).clicked() {
                    action = Some(false);
                }
            });
        });
        match action {
            Some(true) => {
                if let Err(error) = self.save(host) {
                    self.error = Some(error);
                }
            }
            Some(false) => {
                self.draft = None;
                self.error = None;
            }
            None => {}
        }
    }
}

/// A color button and its hex value (laid out right to left).
fn color_row(ui: &mut Ui, theme: &Theme, c: &mut Rgb) {
    ui.color_edit_button_srgb(c);
    ui.add_space(Space::XS);
    ui.label(Type::MonoCaption.rich(format_hex(*c)).color(theme.text_secondary));
}

fn theme_menu(name: &str, in_use: bool) -> ActionMenu<Action> {
    let item = |label: &str, icon: Icon| MenuItem::new("", label).icon(icon);
    let mut menu = ActionMenu::new();
    if !in_use {
        menu.add(item("Use", Icon::Check), Action::Use(name.to_string()));
    }
    menu.add(item("Edit\u{2026}", Icon::Pencil), Action::Edit(name.to_string()));
    menu.add(item("Duplicate", Icon::Copy), Action::Duplicate(name.to_string()));
    menu.separator();
    menu.add(item("Delete\u{2026}", Icon::Trash).destructive(), Action::Delete(name.to_string()));
    menu
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::RecordingHost;

    fn stored(name: &str) -> Value {
        let mut draft = Draft::from_preview(name.into(), &ThemePreview::fallback(true));
        draft.accent = Some([1, 2, 3]);
        draft.to_json()
    }

    #[test]
    fn imports_add_a_theme_and_rename_clashes() {
        let (list, name) = imported(&[], &stored("Dracula")).unwrap();
        assert_eq!((list.len(), name.as_str()), (1, "Dracula"));
        let (list, name) = imported(&list, &stored("Dracula")).unwrap();
        assert_eq!(list.len(), 2);
        assert_ne!(name, "Dracula");
        assert!(imported(&list, &json!({"name": "x"})).is_err());
    }

    #[test]
    fn hex_round_trips() {
        assert_eq!(parse_hex("#ff8000"), Some([255, 128, 0]));
        assert_eq!(parse_hex("00FF00"), Some([0, 255, 0]));
        assert_eq!(parse_hex("#fff"), None);
        assert_eq!(parse_hex("#gg0000"), None);
        assert_eq!(format_hex([255, 128, 0]), "#FF8000");
    }

    #[test]
    fn drafts_round_trip_and_keep_unknown_keys() {
        let mut value = stored("Mine");
        value["isDark"] = json!(true);
        let draft = Draft::from_json(&value).unwrap();
        assert_eq!(draft.accent, Some([1, 2, 3]));
        assert_eq!(draft.original.as_deref(), Some("Mine"));
        assert_eq!(draft.to_json(), value);
        assert!(draft.dark());
        assert_eq!(draft.preview().ansi[1], color(draft.ansi[1]));
    }

    #[test]
    fn saving_replaces_by_old_name_and_rejects_clashes() {
        let list = vec![stored("A"), stored("B")];
        let mut draft = Draft::from_json(&list[0]).unwrap();
        draft.name = "C".into();
        let out = saved(&list, &draft).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["name"], "C");
        draft.name = "B".into();
        assert!(saved(&list, &draft).is_err());
        draft.name = "Boo Dark".into();
        assert!(saved(&list, &draft).is_err());
        draft.original = None;
        draft.name = "D".into();
        assert_eq!(saved(&list, &draft).unwrap().len(), 3);
        assert_eq!(free_name(&list, "A"), "A 2");
        assert_eq!(free_name(&list, "Boo Dark"), "Boo Dark 2");
    }

    #[test]
    fn editor_saves_applies_and_deletes() {
        let mut host = RecordingHost::new();
        let mut editor = Editor::default();
        editor.create(&host);
        assert_eq!(editor.draft().unwrap().name, "Boo Dark Copy");
        editor.save(&mut host).unwrap();
        assert_eq!(custom(&host).len(), 1);
        assert_eq!(host.calls_to("control").len(), 1);
        host.app_settings.insert("themeName".into(), json!("Boo Dark Copy"));
        editor.delete(&mut host, "Boo Dark Copy");
        assert!(custom(&host).is_empty());
        assert_eq!(host.calls_to("control").len(), 2);
    }
}
