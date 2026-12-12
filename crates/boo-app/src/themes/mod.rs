//! The theme engine (Swift's `TerminalTheme` and friends). A theme is a
//! terminal palette plus an optional accent; every UI color is generated
//! from it by one fixed OKLab scale ([`ChromeColors`]), so any terminal
//! theme, built-in, custom or one of Ghostty's, gets a matching interface.
//!
//! Pure: no UI toolkit. Frontends map [`ChromeColors`] to their own types.

pub mod builtin;
pub mod catalog;
pub mod chrome;
pub mod color;
pub mod import;
pub mod oklab;

pub use chrome::{ChromeColors, ChromeContrast, PillState};
pub use color::{hex, luminance, parse_hex, Color, Rgb};
pub use import::{CustomThemeData, ImportError};

use boo_core::settings::{AppSettings, SettingsStore};
use serde_json::Value;

/// A terminal palette, an optional accent and the contrast level its chrome
/// is generated at.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalTheme {
    pub name: String,
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    /// The selection fill, with its alpha.
    pub selection: Color,
    /// 8 normal then 8 bright colors.
    pub ansi: [Rgb; 16],
    /// The accent the theme author picked; None lets the engine choose one
    /// from the cursor and ANSI palette.
    pub accent_override: Option<Color>,
    /// Created by the user (not a built-in or catalog theme).
    pub is_custom: bool,
    /// The contrast level the chrome is generated with.
    pub contrast: ChromeContrast,
}

/// The old name, kept for callers of the built-in table.
pub type Theme = TerminalTheme;

/// The settings keys that select or shape the theme, and the interface
/// size: an edit of them in settings.json applies live.
pub const SETTINGS_KEYS: &[&str] = &[
    "themeName",
    "autoTheme",
    "darkThemeName",
    "lightThemeName",
    "chromeContrast",
    "interfaceSize",
    "windowMaterial",
    "translucentTerminals",
    "customThemesV2",
];

impl TerminalTheme {
    /// Background luminance below one half.
    pub fn is_dark(&self) -> bool {
        luminance(self.background) < 0.5
    }

    /// The same palette with its chrome generated at another level.
    pub fn with_contrast(&self, level: ChromeContrast) -> Self {
        Self { contrast: level, ..self.clone() }
    }

    /// Every UI color, generated from the palette. Costs a few hundred
    /// float operations: cache the result per frame or per theme change.
    pub fn chrome(&self) -> ChromeColors {
        ChromeColors::generate(
            self.foreground,
            self.background,
            self.cursor,
            self.selection,
            &self.ansi,
            self.accent_override,
            self.contrast,
        )
    }

    /// The accent: the override, else the generated one.
    pub fn accent(&self) -> Color {
        self.accent_override.unwrap_or_else(|| self.chrome().accent)
    }

    pub fn ansi_red(&self) -> Rgb {
        self.ansi[1]
    }
    pub fn ansi_green(&self) -> Rgb {
        self.ansi[2]
    }
    pub fn ansi_yellow(&self) -> Rgb {
        self.ansi[3]
    }
    pub fn ansi_blue(&self) -> Rgb {
        self.ansi[4]
    }
    pub fn ansi_magenta(&self) -> Rgb {
        self.ansi[5]
    }
    pub fn ansi_cyan(&self) -> Rgb {
        self.ansi[6]
    }
}

/// The built-in theme called `name`; unknown names fall back to Boo Dark.
pub fn find(name: &str) -> &'static TerminalTheme {
    let all = builtin::all();
    all.iter().find(|theme| theme.name == name).unwrap_or(&all[0])
}

/// Whether `name` is a built-in theme.
pub fn exists(name: &str) -> bool {
    builtin::all().iter().any(|theme| theme.name == name)
}

/// Built-in theme names, in Swift's order.
pub fn names() -> Vec<&'static str> {
    builtin::all().iter().map(|theme| theme.name.as_str()).collect()
}

/// The saved custom themes; entries that do not decode are skipped.
pub fn custom_themes(stored: &[Value]) -> Vec<TerminalTheme> {
    stored.iter().filter_map(CustomThemeData::from_json).map(|data| data.to_theme(true)).collect()
}

/// The theme called `name`: a built-in, else a custom theme, else a Ghostty
/// catalog theme, else Boo Dark; at `level`.
pub fn resolve_named(
    name: &str,
    customs: &[Value],
    catalog: Option<&catalog::Catalog>,
    level: ChromeContrast,
) -> TerminalTheme {
    let theme = builtin::all()
        .iter()
        .find(|t| t.name == name)
        .cloned()
        .or_else(|| {
            customs
                .iter()
                .filter(|v| v.get("name").and_then(Value::as_str) == Some(name))
                .find_map(CustomThemeData::from_json)
                .map(|data| data.to_theme(true))
        })
        .or_else(|| catalog.and_then(|c| c.theme(name)))
        .unwrap_or_else(|| builtin::all()[0].clone());
    theme.with_contrast(level)
}

/// The theme the settings select (`themeName`), at their chrome contrast.
pub fn resolve<S: SettingsStore>(settings: &AppSettings<S>) -> TerminalTheme {
    resolve_named(
        &settings.theme_name(),
        &settings.custom_themes(),
        Some(catalog::Catalog::shared()),
        settings.chrome_contrast(),
    )
}

/// Every name the pickers offer: built-ins, custom themes, then the Ghostty
/// catalog, without duplicates.
pub fn all_names<S: SettingsStore>(settings: &AppSettings<S>) -> Vec<String> {
    let mut out: Vec<String> = names().into_iter().map(str::to_string).collect();
    for theme in custom_themes(&settings.custom_themes()) {
        if !out.contains(&theme.name) {
            out.push(theme.name);
        }
    }
    for name in catalog::Catalog::shared().names() {
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

#[cfg(test)]
mod tests;
