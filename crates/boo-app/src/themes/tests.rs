//! Swift's `ThemeTests`, ported. Catalog and importer tests live next to
//! their modules.

use super::oklab::contrast;
use super::*;
use boo_core::settings::MemoryStore;
use serde_json::json;

fn all() -> &'static [TerminalTheme] {
    builtin::all()
}

#[test]
fn all_themes_exist() {
    assert_eq!(all().len(), 12);
    assert_eq!(names().len(), 12);
    assert_eq!(names()[0], "Boo Dark");
}

#[test]
fn all_themes_have_unique_names() {
    let names = names();
    let unique: std::collections::HashSet<_> = names.iter().collect();
    assert_eq!(unique.len(), names.len());
}

#[test]
fn themes_come_in_dark_light_pairs() {
    let dark = all().iter().filter(|t| t.is_dark()).count();
    assert_eq!(dark, all().len() - dark);
    for pair in all().chunks(2) {
        assert!(pair[0].is_dark() && !pair[1].is_dark(), "{} / {}", pair[0].name, pair[1].name);
    }
}

#[test]
fn generated_chrome_is_readable() {
    for base in all() {
        for &level in ChromeContrast::ALL {
            let theme = base.with_contrast(level);
            let id = format!("{} [{}]", theme.name, chrome::contrast_label(level));
            let c = theme.chrome();
            let bg = Color::from_rgb8(theme.background);
            assert_ne!(c.surface_chrome.hex(), hex(theme.background), "{id}: chrome equals background");
            assert_ne!(c.surface_backdrop.hex(), c.surface_chrome.hex(), "{id}: backdrop equals chrome");
            assert_ne!(c.surface_raised.hex(), c.surface_chrome.hex(), "{id}: raised equals chrome");
            assert!(contrast(c.text_primary, c.surface_chrome) >= 6.95, "{id}: text contrast");
            assert!(
                contrast(c.text_muted, c.surface_chrome) >= chrome::muted_contrast(level) - 0.05,
                "{id}: muted contrast"
            );
            // Dialog text sits on the raised card; the slack is 8-bit rounding.
            let on_card = contrast(c.text_muted, c.surface_raised);
            assert!(on_card >= 4.45, "{id}: muted on raised {on_card}");
            assert!(contrast(c.accent, c.surface_chrome) >= 2.95, "{id}: accent on chrome");
            assert!(contrast(c.accent, bg) >= 2.95, "{id}: accent on background");
        }
    }
}

#[test]
fn contrast_levels_are_ordered() {
    for base in all() {
        let bg = Color::from_rgb8(base.background);
        let gaps: Vec<f64> =
            ChromeContrast::ALL.iter().map(|&l| contrast(base.with_contrast(l).chrome().surface_chrome, bg)).collect();
        assert!(gaps[0] < gaps[1], "{}: subtle should be closer than balanced", base.name);
        assert!(gaps[1] < gaps[2], "{}: balanced should be closer than strong", base.name);
    }
}

#[test]
fn auto_accent_comes_from_palette() {
    let base = find("Boo Dark");
    let auto = TerminalTheme { name: "Auto".into(), accent_override: None, ..base.clone() };
    let c = auto.chrome();
    assert!(contrast(c.accent, c.surface_chrome) >= 2.95);
    assert_ne!(c.accent.hex(), c.text_primary.hex());
}

#[test]
fn custom_theme_data_keeps_accent_override() {
    let boo = find("Boo Dark");
    let with_accent = CustomThemeData::from_theme(boo);
    assert_eq!(with_accent.accent_hex, boo.accent_override.map(Color::hex));
    assert_eq!(with_accent.to_theme(true).chrome().accent.hex(), boo.chrome().accent.hex());

    let auto = CustomThemeData { accent_hex: None, ..with_accent };
    assert!(auto.to_theme(true).accent_override.is_none());
    assert!(auto.to_theme(true).is_custom);
}

#[test]
fn chrome_contrast_setting_applies_to_theme() {
    let mut settings = AppSettings::new(MemoryStore::new(), None, "/tmp");
    for &level in ChromeContrast::ALL {
        settings.set_chrome_contrast(level);
        assert_eq!(resolve(&settings).contrast, level);
        settings.set_theme_name("Boo Light");
        assert_eq!(resolve(&settings).contrast, level);
        assert_eq!(resolve(&settings).name, "Boo Light");
        settings.set_theme_name("Boo Dark");
    }
}

#[test]
fn resolves_custom_then_falls_back() {
    let mut data = CustomThemeData::from_theme(find("Gruvbox Light"));
    data.name = "Mine".into();
    data.accent_hex = None;
    let customs = vec![data.to_json(), json!({ "name": "Broken" })];
    let mine = resolve_named("Mine", &customs, None, ChromeContrast::Strong);
    assert!(mine.is_custom);
    assert_eq!(mine.contrast, ChromeContrast::Strong);
    assert_eq!(mine.background, find("Gruvbox Light").background);
    assert_eq!(resolve_named("Broken", &customs, None, ChromeContrast::Balanced).name, "Boo Dark");
    assert_eq!(resolve_named("Nope", &[], None, ChromeContrast::Balanced).name, "Boo Dark");
    // A built-in wins over a custom theme of the same name.
    let mut shadow = data.clone();
    shadow.name = "Boo Light".into();
    let found = resolve_named("Boo Light", &[shadow.to_json()], None, ChromeContrast::Balanced);
    assert!(!found.is_custom);
}

#[test]
fn light_themes_have_light_backgrounds() {
    let latte = find("Catppuccin Latte");
    assert!(latte.background.0 > 200 && latte.background.1 > 200 && latte.background.2 > 200);
    assert!(find("Ros\u{e9} Pine Dawn").background.0 > 200);
    assert!(!latte.is_dark());
}

#[test]
fn dark_themes_have_dark_backgrounds() {
    for theme in all().iter().filter(|t| t.is_dark()) {
        let (r, g, b) = theme.background;
        assert!(r < 80 && g < 80 && b < 80, "{}", theme.name);
    }
}

#[test]
fn foreground_differs_from_background() {
    for theme in all() {
        assert_ne!(theme.foreground, theme.background, "{}", theme.name);
    }
}

#[test]
fn selection_is_translucent() {
    for theme in all() {
        assert!(theme.selection.a > 0.0 && theme.selection.a < 1.0, "{}", theme.name);
    }
}

#[test]
fn lookup_by_name() {
    assert_eq!(find("Tokyo Night").name, "Tokyo Night");
    assert_eq!(find("invalid").name, "Boo Dark");
    assert!(find("Boo Dark").is_dark());
    assert!(!find("Boo Light").is_dark());
    assert!(exists("GitHub Light"));
    assert!(!exists("Mine"));
}

#[test]
fn tokens_follow_the_chrome() {
    let c = find("Boo Dark").chrome();
    assert_eq!(c.text_secondary, c.text_muted.with_alpha(0.7));
    assert_eq!(c.text_tertiary, c.text_muted.with_alpha(0.5));
    assert_eq!(c.separator, c.text_muted.with_alpha(0.2));
    assert_eq!(c.focus_border, c.accent.with_alpha(0.45));
    assert_eq!(c.success, Color::from_rgb8(find("Boo Dark").ansi[2]));
    assert_eq!(c.border_chrome.a, 1.0);
    assert_eq!(c.sidebar_fill(true), Color::CLEAR);
    assert_eq!(c.floating_fill(false), c.surface_chrome);
    assert_eq!(c.pill_fill(None, PillState::Rest, true).a, 0.12);
    assert_eq!(c.tab_text(PillState::Rest), c.text_muted);
}
