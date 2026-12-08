//! Theme, terminal, font and explorer settings.

use super::{
    coerce_bool, keys, unique_name, AppSettings, ChromeContrast, CursorStyle, ExplorerNavigationMode, Font,
    InterfaceSize, SettingsStore, WindowMaterial, EXPLORER,
};
use serde_json::Value;
use std::collections::HashSet;

impl<S: SettingsStore> AppSettings<S> {
    string_settings! {
        theme_name / set_theme_name = "themeName", "Boo Dark";
        dark_theme_name / set_dark_theme_name = "darkThemeName", "Boo Dark";
        light_theme_name / set_light_theme_name = "lightThemeName", "Boo Light";
    }

    bool_settings! {
        translucent_terminals / set_translucent_terminals = "translucentTerminals", false;
    }

    int_choice_settings! {
        chrome_contrast / set_chrome_contrast: ChromeContrast = "chromeContrast", Balanced;
    }

    str_choice_settings! {
        interface_size / set_interface_size: InterfaceSize = "interfaceSize", Medium;
    }

    pub fn window_material(&self) -> WindowMaterial {
        WindowMaterial::from_stored(self.integer("windowMaterial"))
    }

    pub fn set_window_material(&mut self, value: WindowMaterial) {
        self.put("windowMaterial", Value::from(value.raw()));
    }

    /// The theme the app shows when it follows the system appearance.
    pub fn theme_for_appearance(&self, dark: bool) -> String {
        if dark {
            self.dark_theme_name()
        } else {
            self.light_theme_name()
        }
    }

    /// Whether the theme follows the system appearance (`autoTheme`).
    ///
    /// Unset, it is on until a theme is picked: with neither `autoTheme` nor
    /// `themeName` stored (a fresh install), Boo shows Boo Light or Boo Dark
    /// by the system appearance. A stored `themeName` without `autoTheme`
    /// (an explicit pick) keeps that theme, as the Swift app always did.
    pub fn auto_theme(&self) -> bool {
        self.object(keys::AUTO_THEME).map_or_else(|| !self.has(keys::THEME_NAME), |value| coerce_bool(&value))
    }

    pub fn set_auto_theme(&mut self, value: bool) {
        self.put(keys::AUTO_THEME, Value::Bool(value));
    }

    /// The stored value of `key`, or for a setting whose default depends on
    /// other settings (`autoTheme`), the value its getter reads. What a
    /// settings UI shows.
    pub fn effective_object(&self, key: &str) -> Option<Value> {
        match key {
            keys::AUTO_THEME => Some(Value::Bool(self.auto_theme())),
            keys::STATUS_BAR_LAYOUT => Some(self.status_bar_layout().to_value()),
            keys::SIDEBAR_LAYOUT => Some(self.sidebar_layout().to_value()),
            _ => self.object(key),
        }
    }

    /// With auto theme on, switches `themeName` to the dark or light theme;
    /// returns whether it changed. An unset `autoTheme` is stored as on
    /// first, so the `themeName` written here does not read as a pick.
    pub fn apply_system_appearance(&mut self, dark: bool) -> bool {
        if !self.auto_theme() {
            return false;
        }
        let target = self.theme_for_appearance(dark);
        if target == self.theme_name() {
            return false;
        }
        if !self.has(keys::AUTO_THEME) {
            self.put_quietly(keys::AUTO_THEME, Value::Bool(true));
        }
        self.set_theme_name(&target);
        true
    }

    /// The saved custom themes (`customThemesV2`), each a JSON object with
    /// at least a `name`. Unreadable data reads as none, as in Swift.
    pub fn custom_themes(&self) -> Vec<Value> {
        let Some(Value::Array(items)) = self.object(keys::CUSTOM_THEMES) else {
            return Vec::new();
        };
        if items.iter().all(|item| item.get("name").and_then(Value::as_str).is_some()) {
            items
        } else {
            Vec::new()
        }
    }

    pub fn set_custom_themes(&mut self, themes: Vec<Value>) {
        self.put(keys::CUSTOM_THEMES, Value::Array(themes));
    }

    fn custom_theme_names(&self) -> Vec<String> {
        let themes = self.custom_themes();
        themes.iter().filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string)).collect()
    }

    /// `base`, or `base 2`, … : a name no built-in or custom theme uses.
    pub fn unique_theme_name(&self, base: &str, built_in: &[&str]) -> String {
        let mut taken: HashSet<String> = built_in.iter().map(|s| s.to_string()).collect();
        taken.extend(self.custom_theme_names());
        unique_name(base, &taken)
    }

    /// Saves `theme` (a custom theme object) in place of `replacing`, or at
    /// the end, under a unique name; selects it and returns its name.
    pub fn save_custom_theme(&mut self, theme: Value, replacing: Option<&str>, built_in: &[&str]) -> String {
        let mut customs = self.custom_themes();
        let name_of = |theme: &Value| theme.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
        let insert_at = match replacing.and_then(|old| customs.iter().position(|t| name_of(t) == old)) {
            Some(index) => {
                customs.remove(index);
                index
            }
            None => customs.len(),
        };
        let mut taken: HashSet<String> = built_in.iter().map(|s| s.to_string()).collect();
        taken.extend(customs.iter().map(name_of));
        let name = unique_name(&name_of(&theme), &taken);
        let mut saved = theme;
        if let Value::Object(map) = &mut saved {
            map.insert("name".into(), Value::from(name.clone()));
        }
        customs.insert(insert_at.min(customs.len()), saved);
        self.set_custom_themes(customs);
        self.set_theme_name(&name);
        name
    }

    int_choice_settings! {
        cursor_style / set_cursor_style: CursorStyle = "cursorStyle", Block;
    }

    size_settings! {
        font_size / set_font_size = "fontSize", 13.0;
        sidebar_font_size / set_sidebar_font_size = "sidebarFontSize", 12.0;
        editor_font_size / set_editor_font_size = "editorFontSize", 13.0;
        // `boo_plugin::style::Size::SIDEBAR_DEFAULT` (the GUI checks they agree).
        sidebar_width / set_sidebar_width = "sidebarWidth", 260.0;
        orchestrator_drawer_width / set_orchestrator_drawer_width = "orchestratorDrawerWidth", 420.0;
    }

    string_settings! {
        font_name / set_font_name = "fontName", "SF Mono";
        sidebar_font_name / set_sidebar_font_name = "sidebarFontName", "";
        app_font_name / set_app_font_name = "appFontName", "";
        editor_font_name / set_editor_font_name = "editorFontName", "SF Mono";
        terminal_shader / set_terminal_shader = "terminalShader", "";
        file_editor_command / set_file_editor_command = "fileEditorCommand", "";
    }

    bool_settings! {
        use_one_font_everywhere / set_use_one_font_everywhere = "useOneFontEverywhere", false;
        // Swift always blinks (Ghostty's `cursor-style-blink`); the Rust port lets it be turned off.
        cursor_blink / set_cursor_blink = "cursorBlink", true;
    }

    pub fn terminal_font(&self) -> Font {
        Font { name: self.font_name(), size: self.font_size() }
    }

    /// The editor font; its name is the terminal's while one font is used everywhere.
    pub fn editor_font(&self) -> Font {
        Font { name: self.effective_editor_font_name(), size: self.editor_font_size() }
    }

    pub fn sidebar_font(&self) -> Font {
        Font { name: self.effective_sidebar_font_name(), size: self.sidebar_font_size() }
    }

    pub fn effective_editor_font_name(&self) -> String {
        if self.use_one_font_everywhere() {
            self.font_name()
        } else {
            self.editor_font_name()
        }
    }

    pub fn effective_sidebar_font_name(&self) -> String {
        if self.use_one_font_everywhere() {
            self.font_name()
        } else {
            self.sidebar_font_name()
        }
    }

    pub fn effective_app_font_name(&self) -> String {
        if self.use_one_font_everywhere() {
            self.font_name()
        } else {
            self.app_font_name()
        }
    }

    pub fn show_hidden_files(&self) -> bool {
        self.plugin_bool(EXPLORER, "showHiddenFiles", false)
    }

    pub fn set_show_hidden_files(&mut self, value: bool) {
        self.set_plugin_setting(EXPLORER, "showHiddenFiles", Value::Bool(value));
    }

    pub fn explorer_icons_enabled(&self) -> bool {
        self.plugin_bool(EXPLORER, "showIcons", true)
    }

    pub fn set_explorer_icons_enabled(&mut self, value: bool) {
        self.set_plugin_setting(EXPLORER, "showIcons", Value::Bool(value));
    }

    pub fn explorer_show_filter_bar(&self) -> bool {
        self.plugin_bool(EXPLORER, "showFilterBar", true)
    }

    pub fn explorer_git_decorations(&self) -> bool {
        self.plugin_bool(EXPLORER, "gitDecorations", true)
    }

    pub fn explorer_dim_ignored(&self) -> bool {
        self.plugin_bool(EXPLORER, "dimIgnored", true)
    }

    pub fn explorer_show_navigation_bar(&self) -> bool {
        self.plugin_bool(EXPLORER, "showNavigationBar", true)
    }

    pub fn explorer_sticky_folders(&self) -> bool {
        self.plugin_bool(EXPLORER, "stickyFolders", true)
    }

    pub fn explorer_follow_terminal(&self) -> bool {
        self.plugin_bool(EXPLORER, "followTerminal", true)
    }

    pub fn explorer_navigation_mode(&self) -> ExplorerNavigationMode {
        ExplorerNavigationMode::from_raw(&self.plugin_string(EXPLORER, "navigationMode", "browse"))
            .unwrap_or(ExplorerNavigationMode::Browse)
    }
}
