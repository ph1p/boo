//! Theme names for the theme pickers, and applying one.
//!
//! The built-in list mirrors `boo-app`'s themes; the plugin API has no theme
//! list yet, so it is kept here. Custom themes come from `customThemesV2`.

use boo_plugin::serde_json::{json, Value};
use boo_plugin::Host;

/// A theme name and whether it is dark.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeName {
    pub name: String,
    pub dark: bool,
    pub custom: bool,
}

pub const BUILT_IN: &[(&str, bool)] = &[
    ("Boo Dark", true),
    ("Boo Light", false),
    ("Catppuccin Mocha", true),
    ("Catppuccin Latte", false),
    ("Tokyo Night", true),
    ("Tokyo Night Day", false),
    ("Ros\u{e9} Pine", true),
    ("Ros\u{e9} Pine Dawn", false),
    ("Gruvbox Dark", true),
    ("Gruvbox Light", false),
    ("GitHub Dark", true),
    ("GitHub Light", false),
];

/// The themes Welcome offers first (Swift's `WelcomeWindow.starterThemes`).
pub const STARTERS: &[&str] = &[
    "Boo Dark",
    "GitHub Dark",
    "Tokyo Night",
    "Catppuccin Mocha",
    "Boo Light",
    "Catppuccin Latte",
    "Ros\u{e9} Pine Dawn",
    "GitHub Light",
];

/// Built-in themes, then the user's custom ones from `customThemesV2`.
pub fn all(custom: Option<&Value>) -> Vec<ThemeName> {
    let mut themes: Vec<ThemeName> =
        BUILT_IN.iter().map(|(name, dark)| ThemeName { name: name.to_string(), dark: *dark, custom: false }).collect();
    for theme in custom.and_then(Value::as_array).into_iter().flatten() {
        let Some(name) = theme.get("name").and_then(Value::as_str) else { continue };
        if themes.iter().any(|t| t.name == name) {
            continue;
        }
        let dark = theme
            .get("isDark")
            .or_else(|| theme.get("dark"))
            .and_then(Value::as_bool)
            .or_else(|| background_is_dark(theme))
            .unwrap_or(true);
        themes.push(ThemeName { name: name.to_string(), dark, custom: true });
    }
    themes
}

/// Whether a stored theme's `background` (`{r, g, b}` in 0-255) is dark,
/// by the same weighting as the theme engine's `is_dark`.
fn background_is_dark(theme: &Value) -> Option<bool> {
    let background = theme.get("background")?;
    let channel = |key: &str| background.get(key).and_then(Value::as_f64);
    let luminance = (0.299 * channel("r")? + 0.587 * channel("g")? + 0.114 * channel("b")?) / 255.0;
    Some(luminance < 0.5)
}

/// The themes of `host`.
pub fn list(host: &dyn Host) -> Vec<ThemeName> {
    all(host.app_setting("customThemesV2").as_ref())
}

/// The theme in use (`themeName`, default Boo Dark).
pub fn current(host: &dyn Host) -> String {
    host.app_setting("themeName").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| "Boo Dark".into())
}

/// Applies `name`: through `set_theme`, else (a theme the host does not
/// know by name) by storing `themeName`.
pub fn apply(host: &mut dyn Host, name: &str) {
    let reply = host.control("set_theme", json!({ "name": name }));
    if reply.get("ok").and_then(Value::as_bool) != Some(true) {
        host.set_app_setting("themeName", Value::from(name));
    }
}

/// The settings key of the theme used in dark mode while the theme follows
/// the system (Swift's key).
pub const DARK_SLOT: &str = "darkThemeName";
/// The same for light mode.
pub const LIGHT_SLOT: &str = "lightThemeName";

/// Whether the theme follows the system appearance: `autoTheme`, or with
/// nothing stored, whether no theme was ever picked (as `AppSettings`).
pub fn follows_system(host: &dyn Host) -> bool {
    match host.app_setting("autoTheme") {
        Some(v) if !v.is_null() => crate::settings_model::as_bool(&v).unwrap_or(true),
        _ => host.app_setting("themeName").is_none_or(|v| v.is_null()),
    }
}

/// The theme the system appearance `dark` uses while following it.
pub fn slot(host: &dyn Host, dark: bool) -> String {
    let (key, default) = if dark { (DARK_SLOT, "Boo Dark") } else { (LIGHT_SLOT, "Boo Light") };
    host.app_setting(key).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| default.into())
}

/// One group of theme cards on the theme page.
#[derive(Clone, Debug, PartialEq)]
pub struct Picker {
    pub title: &'static str,
    /// Lists the dark themes, else the light ones.
    pub dark: bool,
    /// The setting a pick writes: a slot while following the system, else
    /// `None` (the pick applies the theme).
    pub key: Option<&'static str>,
    /// The theme shown as picked.
    pub selected: String,
}

impl Picker {
    /// Picks `name`: fills the slot (the frontend applies it when its
    /// appearance is on screen), else applies the theme.
    pub fn pick(&self, host: &mut dyn Host, name: &str) {
        match self.key {
            Some(key) => host.set_app_setting(key, Value::from(name)),
            None => apply(host, name),
        }
    }
}

/// The groups of the theme page. While the theme follows the system, one
/// group per appearance, each picking its own slot, so both stay clickable
/// whatever the system shows. Otherwise the dark and the light themes, one
/// of them picked.
pub fn pickers(host: &dyn Host) -> Vec<Picker> {
    if follows_system(host) {
        vec![
            Picker { title: "Light Appearance", dark: false, key: Some(LIGHT_SLOT), selected: slot(host, false) },
            Picker { title: "Dark Appearance", dark: true, key: Some(DARK_SLOT), selected: slot(host, true) },
        ]
    } else {
        let current = current(host);
        vec![
            Picker { title: "Dark Themes", dark: true, key: None, selected: current.clone() },
            Picker { title: "Light Themes", dark: false, key: None, selected: current },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::serde_json::Map;
    use boo_plugin::RecordingHost;

    #[test]
    fn lists_built_in_then_custom() {
        let custom = json!([{ "name": "Mine", "isDark": false }, { "name": "Boo Dark" }, { "nope": 1 }]);
        let themes = all(Some(&custom));
        assert_eq!(themes.len(), BUILT_IN.len() + 1);
        let mine = themes.last().unwrap();
        assert_eq!((mine.name.as_str(), mine.dark, mine.custom), ("Mine", false, true));
        let stored = json!([{ "name": "Paper", "background": { "r": 250, "g": 250, "b": 245 } }]);
        assert!(!all(Some(&stored)).last().unwrap().dark, "dark follows the stored background");
        assert!(STARTERS.iter().all(|s| BUILT_IN.iter().any(|(b, _)| b == s)));
    }

    #[test]
    fn apply_uses_set_theme() {
        let mut host = RecordingHost::new();
        apply(&mut host, "Tokyo Night");
        assert_eq!(host.calls_to("control set_theme"), vec![r#"control set_theme {"name":"Tokyo Night"}"#]);
        assert!(!host.app_settings.contains_key("themeName"));
    }

    #[test]
    fn apply_falls_back_to_the_setting() {
        let mut host = RecordingHost::new();
        let mut fail = Map::new();
        fail.insert("ok".into(), Value::Bool(false));
        host.replies.insert("set_theme".into(), fail);
        apply(&mut host, "Mine");
        assert_eq!(host.app_settings.get("themeName"), Some(&json!("Mine")));
        assert_eq!(current(&host), "Mine");
    }

    #[test]
    fn following_the_system_offers_a_group_per_appearance() {
        let mut host = RecordingHost::new();
        let groups = pickers(&host);
        assert_eq!(
            groups.iter().map(|p| (p.title, p.dark, p.key)).collect::<Vec<_>>(),
            vec![("Light Appearance", false, Some(LIGHT_SLOT)), ("Dark Appearance", true, Some(DARK_SLOT)),]
        );
        assert_eq!((groups[0].selected.as_str(), groups[1].selected.as_str()), ("Boo Light", "Boo Dark"));

        // Both slots take a pick, whichever appearance is on screen, and
        // neither touches the theme in use or turns following off.
        groups[0].pick(&mut host, "Catppuccin Latte");
        groups[1].pick(&mut host, "Tokyo Night");
        assert!(host.calls_to("control").is_empty());
        assert!(!host.app_settings.contains_key("themeName"));
        let groups = pickers(&host);
        assert_eq!((groups[0].selected.as_str(), groups[1].selected.as_str()), ("Catppuccin Latte", "Tokyo Night"));
    }

    #[test]
    fn a_fixed_theme_offers_dark_and_light_and_applies_the_pick() {
        let mut host = RecordingHost::new();
        host.app_settings.insert("autoTheme".into(), json!(false));
        host.app_settings.insert("themeName".into(), json!("Gruvbox Light"));
        let groups = pickers(&host);
        assert_eq!(groups.iter().map(|p| (p.dark, p.key)).collect::<Vec<_>>(), vec![(true, None), (false, None)]);
        assert!(groups.iter().all(|p| p.selected == "Gruvbox Light"));
        groups[0].pick(&mut host, "GitHub Dark");
        assert_eq!(host.calls_to("control set_theme"), vec![r#"control set_theme {"name":"GitHub Dark"}"#]);
        assert!(!host.app_settings.contains_key(DARK_SLOT));
    }
}
