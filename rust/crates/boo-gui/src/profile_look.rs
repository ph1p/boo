//! A terminal tab's profile look: the theme colors, cursor shape, font and
//! padding of the profile the rules or the user picked for it (Swift's
//! `applyProfile`). The profile list comes from the core once a pass;
//! palettes are built once per theme name and font metrics once per font.

use std::collections::HashMap;

use boo_app::themes;
use boo_core::profile::Profile;
use boo_core::settings::CursorStyle;
use eframe::egui::{self, FontFamily, FontId};

use crate::core::GuiCore;
use crate::layout::CellMetrics;
use crate::palette::Palette;
use crate::term_view::{BoldFace, TermStyle};

/// What a profile changes about how its terminal looks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub theme: Option<String>,
    pub cursor: Option<CursorStyle>,
    pub font_family: Option<String>,
    pub font_size: Option<f32>,
}

impl Look {
    /// The look of `profile`; empty theme and family names and unknown cursor
    /// names change nothing. A font size is clamped when it is used.
    pub fn of(profile: &Profile) -> Self {
        Look {
            theme: profile.theme.clone().filter(|name| !name.trim().is_empty()),
            cursor: profile.cursor_style.as_deref().and_then(CursorStyle::from_profile_value),
            font_family: profile.font_family.clone().filter(|name| !name.trim().is_empty()),
            font_size: profile.font_size.map(|size| size as f32),
        }
    }

    pub fn is_plain(&self) -> bool {
        self.theme.is_none() && self.cursor.is_none() && self.font_family.is_none() && self.font_size.is_none()
    }
}

/// The padding a profile asks for, in whole points: its `padding` kept in
/// the range profiles allow. `None` keeps the layout's.
pub fn padding_of(profile: &Profile) -> Option<f32> {
    let range = Profile::PADDING_RANGE;
    profile.padding.filter(|pad| range.contains(pad)).map(|pad| pad.round() as f32)
}

/// The family a profile's font name stands for: a built-in generic name, a
/// family registered with egui, or a system font looked up by name (see
/// [`crate::fonts::ensure_family`]). While that lookup runs, or when the
/// system has no such font, it is `base`: an unregistered family would make
/// egui panic.
pub fn resolve_family(ctx: &egui::Context, name: &str, base: &FontFamily) -> FontFamily {
    let name = name.trim();
    match name.to_ascii_lowercase().as_str() {
        "monospace" | "mono" => return FontFamily::Monospace,
        "proportional" | "sans-serif" | "sans" => return FontFamily::Proportional,
        _ => {}
    }
    crate::fonts::ensure_family(ctx, name).unwrap_or_else(|| base.clone())
}

/// The bold family that goes with `family`, if it has one.
fn bold_family_of(family: &FontFamily) -> Option<FontFamily> {
    match family {
        FontFamily::Monospace => Some(FontFamily::Name(crate::fonts::MONO_BOLD_FAMILY.into())),
        FontFamily::Name(name) if &**name != crate::fonts::MONO_BOLD_FAMILY => {
            Some(FontFamily::Name(crate::fonts::bold_family_name(name).into()))
        }
        _ => None,
    }
}

/// A font as the terminal draws it: its cell and how glyphs sit in it.
#[derive(Clone)]
pub struct FontParts {
    pub font: FontId,
    pub bold: Option<BoldFace>,
    pub cell: CellMetrics,
    pub text_dy: f32,
    pub letter_spacing: f32,
}

impl FontParts {
    /// Measures `font` (already at its on-screen size). A real bold face is
    /// used when `with_bold` and the system has one, measured on its own so
    /// its glyphs still land one per cell.
    pub fn measure(ctx: &egui::Context, font: FontId, with_bold: bool) -> Self {
        let ppp = ctx.pixels_per_point();
        let measure = |font: &FontId| ctx.fonts_mut(|f| (f.glyph_width(font, 'M'), f.row_height(font)));
        let (advance, row) = measure(&font);
        let cell = CellMetrics::snapped(advance, row, ppp);
        let centred = |row: f32| ((cell.height - row) / 2.0 * ppp).round() / ppp;
        let bold_family = bold_family_of(&font.family)
            .filter(|family| with_bold && ctx.fonts(|f| f.definitions().families.contains_key(family)));
        let bold = bold_family.map(|family| {
            let font = FontId::new(font.size, family);
            let (advance, row) = measure(&font);
            BoldFace { letter_spacing: cell.width - advance, text_dy: centred(row), font }
        });
        FontParts { text_dy: centred(row), letter_spacing: cell.width - advance, font, bold, cell }
    }
}

/// Per-window cache of profile looks.
#[derive(Default)]
pub struct ProfileLooks {
    pass: Option<u64>,
    profiles: Vec<Profile>,
    palettes: HashMap<String, Palette>,
    /// Measured fonts by family name, on-screen size and pixels per point.
    fonts: HashMap<(String, u32, u32), FontParts>,
}

impl ProfileLooks {
    /// `base` changed by profile `name`'s look; `None` when the tab has no
    /// profile or its profile changes nothing. `zoom` is how far the user
    /// zoomed the font from its default size: it is added to a profile's
    /// font size, so Bigger and Smaller still work in a profiled tab.
    pub fn style(
        &mut self,
        ctx: &egui::Context,
        core: &GuiCore,
        name: Option<&str>,
        base: &TermStyle,
        zoom: f32,
    ) -> Option<TermStyle> {
        let look = self.look(ctx, core, name?)?;
        let mut style = base.clone();
        if let Some(theme) = &look.theme {
            if !self.palettes.contains_key(theme) {
                let resolved = core.read_settings(|s| {
                    themes::resolve_named(
                        theme,
                        &s.custom_themes(),
                        Some(themes::catalog::Catalog::shared()),
                        s.chrome_contrast(),
                    )
                });
                self.palettes.insert(theme.clone(), Palette::from_theme(&resolved));
            }
            style.palette = self.palettes[theme].clone();
        }
        if let Some(cursor) = look.cursor {
            style.cursor_shape = cursor;
        }
        if let Some(parts) = self.font_parts(ctx, &look, base, zoom) {
            style.font = parts.font;
            style.bold = parts.bold;
            style.cell = parts.cell;
            style.text_dy = parts.text_dy;
            style.letter_spacing = parts.letter_spacing;
        }
        Some(style)
    }

    /// The cell and padding profile `name` gives a tab: its font's cell (else
    /// `base`'s) and its padding (else `padding`, the layout's).
    pub fn fit(
        &mut self,
        ctx: &egui::Context,
        core: &GuiCore,
        name: Option<&str>,
        base: &TermStyle,
        zoom: f32,
        padding: f32,
    ) -> (CellMetrics, f32) {
        let Some(name) = name else { return (base.cell, padding) };
        self.refresh(ctx, core);
        let Some(profile) = self.profiles.iter().find(|p| p.name == name) else { return (base.cell, padding) };
        let pad = padding_of(profile).unwrap_or(padding);
        let look = Look::of(profile);
        let cell = self.font_parts(ctx, &look, base, zoom).map_or(base.cell, |parts| parts.cell);
        (cell, pad)
    }

    /// The non-plain look of profile `name`.
    fn look(&mut self, ctx: &egui::Context, core: &GuiCore, name: &str) -> Option<Look> {
        self.refresh(ctx, core);
        let look = Look::of(self.profiles.iter().find(|p| p.name == name)?);
        (!look.is_plain()).then_some(look)
    }

    /// The font `look` asks for, measured once; `None` when it keeps the
    /// base font. The family is the base's unless the look's is registered;
    /// the size is the look's plus `zoom`, else the base's.
    fn font_parts(&mut self, ctx: &egui::Context, look: &Look, base: &TermStyle, zoom: f32) -> Option<FontParts> {
        if look.font_family.is_none() && look.font_size.is_none() {
            return None;
        }
        let family = match &look.font_family {
            Some(name) => resolve_family(ctx, name, &base.font.family),
            None => base.font.family.clone(),
        };
        let size = match look.font_size {
            Some(size) => {
                let zoomed = (size + zoom).clamp(crate::app::FONT_MIN, crate::app::FONT_MAX);
                boo_plugin::style::Scale::unscaled(ctx, zoomed)
            }
            None => base.font.size,
        };
        let key = (format!("{family:?}"), size.to_bits(), ctx.pixels_per_point().to_bits());
        let parts = self.fonts.entry(key).or_insert_with(|| {
            // A bold face exists for monospace and for loaded system fonts.
            FontParts::measure(ctx, FontId::new(size, family.clone()), bold_family_of(&family).is_some())
        });
        Some(parts.clone())
    }

    /// Reads the profiles again at most once a pass; a changed list (or
    /// changed custom themes, which can come with it) drops the palettes.
    fn refresh(&mut self, ctx: &egui::Context, core: &GuiCore) {
        let pass = ctx.cumulative_pass_nr();
        if self.pass == Some(pass) {
            return;
        }
        self.pass = Some(pass);
        let profiles = core.handler().with_state(|state| state.profiles.clone());
        if profiles != self.profiles {
            self.profiles = profiles;
            self.palettes.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_look_takes_its_theme_and_cursor() {
        let profile = Profile {
            name: "p".into(),
            theme: Some("Boo Light".into()),
            cursor_style: Some("Beam".into()),
            ..Profile::default()
        };
        let look = Look::of(&profile);
        assert_eq!(look.theme.as_deref(), Some("Boo Light"));
        assert_eq!(look.cursor, Some(CursorStyle::Beam));
        assert!(!look.is_plain());
    }

    #[test]
    fn a_profile_look_takes_its_font() {
        let profile = Profile {
            name: "p".into(),
            font_family: Some("Menlo".into()),
            font_size: Some(18.0),
            ..Profile::default()
        };
        let look = Look::of(&profile);
        assert_eq!(look.font_family.as_deref(), Some("Menlo"));
        assert_eq!(look.font_size, Some(18.0));
        assert!(!look.is_plain());
        let size_only = Profile { font_size: Some(18.0), ..Profile::default() };
        assert!(!Look::of(&size_only).is_plain());
    }

    #[test]
    fn family_names_resolve_without_panicking() {
        let ctx = egui::Context::default();
        let base = FontFamily::Proportional;
        assert_eq!(resolve_family(&ctx, " Mono ", &base), FontFamily::Monospace);
        assert_eq!(resolve_family(&ctx, "sans", &FontFamily::Monospace), FontFamily::Proportional);
        // Unknown: the base family, now and while the lookup runs.
        assert_eq!(resolve_family(&ctx, "Definitely Not A Font 12345", &base), base);
        assert_eq!(resolve_family(&ctx, "Definitely Not A Font 12345", &base), base);
    }

    #[test]
    fn bold_families_follow_the_family() {
        assert_eq!(bold_family_of(&FontFamily::Proportional), None);
        assert_eq!(
            bold_family_of(&FontFamily::Monospace),
            Some(FontFamily::Name(crate::fonts::MONO_BOLD_FAMILY.into()))
        );
        assert_eq!(
            bold_family_of(&FontFamily::Name("Fira Code".into())),
            Some(FontFamily::Name(crate::fonts::bold_family_name("Fira Code").into()))
        );
        assert_eq!(bold_family_of(&FontFamily::Name(crate::fonts::MONO_BOLD_FAMILY.into())), None);
    }

    #[test]
    fn padding_is_whole_points_in_range() {
        let pad = |value: f64| padding_of(&Profile { padding: Some(value), ..Profile::default() });
        assert_eq!(pad(6.4), Some(6.0));
        assert_eq!(pad(0.0), Some(0.0));
        assert_eq!(pad(41.0), None);
        assert_eq!(pad(-1.0), None);
        assert_eq!(padding_of(&Profile::default()), None);
    }

    #[test]
    fn blank_or_unknown_values_change_nothing() {
        let profile = Profile {
            name: "p".into(),
            theme: Some(" ".into()),
            cursor_style: Some("triangle".into()),
            font_family: Some("  ".into()),
            env: Some([("A".to_string(), "1".to_string())].into()),
            ..Profile::default()
        };
        assert!(Look::of(&profile).is_plain());
    }
}
