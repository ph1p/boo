//! The selected theme, applied: egui's `Visuals` and `Style`, the terminal
//! [`Palette`] and the plugin [`Theme`], all from one
//! [`TerminalTheme`]'s generated [`ChromeColors`].
//!
//! [`sync`] runs once a frame. It follows every way the theme can change,
//! with no restart: the settings window and pickers (they write the
//! settings), an edit of settings.json outside the app, and the system
//! appearance while auto theme is on.
//!
//! The metric constants give egui widgets a macOS feel: 13 pt body text,
//! 22 pt tall controls, 7/8/10 pt corner radii and overlay scroll bars.

use crate::core::GuiCore;
use crate::native::vibrancy::Material;
use crate::palette::Palette;
use boo_app::themes::chrome::metrics;
use boo_app::themes::{self, ChromeColors, ChromeContrast, Color, PillState, TerminalTheme};
use boo_core::settings::{AppSettings, SettingsStore};
use boo_plugin::style::{Motion, Radius, Scale, Space};
use boo_plugin::Theme;
use egui::epaint::FontColorTransferFunction;
use egui::style::{KineticScrollStyle, ScrollStyle};
use egui::{Color32, Shadow, Stroke, Style, TextStyle, Visuals};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// macOS-like sizes, in points, named on the style scale
/// ([`boo_plugin::style`]).
pub mod native {
    use boo_plugin::style::{Motion, Radius, Size, Space, Type};

    /// Body, button and form text: [`Type::Control`] (NSFont.systemFontSize).
    pub const BODY: Type = Type::Control;
    /// Captions and secondary lines: [`Type::Caption`].
    pub const SMALL: Type = Type::Caption;
    /// Section headings: [`Type::Title`].
    pub const HEADING: Type = Type::Title;
    /// Code and paths in the chrome: [`Type::MonoBody`].
    pub const MONOSPACE: Type = Type::MonoBody;
    /// A small push button or text field ([`Size::CONTROL_SM`]).
    pub const CONTROL_HEIGHT: f32 = Size::CONTROL_SM;
    /// Padding inside a button.
    pub const BUTTON_PADDING_X: f32 = Space::LG;
    pub const BUTTON_PADDING_Y: f32 = Space::XXS;
    /// Space between items in a row, and between stacked items.
    pub const ITEM_SPACING_X: f32 = Space::MD;
    pub const ITEM_SPACING_Y: f32 = Space::SM;
    /// Padding inside floating windows and sheets.
    pub const WINDOW_MARGIN: f32 = Space::LG;
    /// Padding inside menus and popovers.
    pub const MENU_MARGIN: f32 = Space::SM;
    pub const INDENT: f32 = Space::XL;
    /// Corner radii: windows and islands, menus and cards, controls.
    pub const WINDOW_RADIUS: f32 = Radius::ISLAND;
    pub const MENU_RADIUS: f32 = Radius::INNER;
    pub const CONTROL_RADIUS: f32 = Radius::CONTROL;
    /// AppKit's short fades: egui's own animation time, so its widgets
    /// (collapsing headers, `animate_bool` without a time) turn at the
    /// chrome's pace. Reduce Motion sets it to 0 ([`Motion::sync`]).
    pub const ANIMATION_SECONDS: f32 = Motion::CHEVRON;
    /// Text cursor width.
    pub const CURSOR_WIDTH: f32 = 2.0;
    /// A slider's track (NSSlider draws a 4 pt rail).
    pub const SLIDER_RAIL: f32 = Space::XS;
    /// Gap between a checkbox or radio button and its title.
    pub const ICON_SPACING: f32 = Space::ICON_GAP;
    /// Corner radius of inline code blocks.
    pub const CODE_RADIUS: f32 = Radius::SM;
}

/// A theme color as egui draws it.
pub fn color32(color: Color) -> Color32 {
    let [r, g, b, a] = color.to_rgba8();
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn widget(fill: Color, stroke: Stroke, text: Color) -> egui::style::WidgetVisuals {
    egui::style::WidgetVisuals {
        bg_fill: color32(fill),
        weak_bg_fill: color32(fill),
        bg_stroke: stroke,
        corner_radius: Radius::corners(native::CONTROL_RADIUS),
        fg_stroke: Stroke::new(1.0, color32(text)),
        expansion: 0.0,
    }
}

/// The coverage gamma of grayscale text: `alpha = coverage^gamma`. Lower
/// is heavier. egui's rasterizer has no stem darkening, so this is what
/// brings text near the weight of macOS (CoreText) rendering.
pub fn text_gamma(is_dark: bool) -> f32 {
    if is_dark {
        0.42
    } else {
        0.8
    }
}

/// egui's colors from the chrome colors.
pub fn visuals(c: &ChromeColors) -> Visuals {
    let base = if c.is_dark { Visuals::dark() } else { Visuals::light() };
    let surface = c.surface_chrome;
    // Opaque control fills: egui draws some widgets twice (a frame, then
    // its hover), and translucent fills would stack.
    let over = |fill: Color| fill.blend_over(surface, fill.a);
    let hairline = Stroke::new(metrics::BORDER_WIDTH, color32(c.separator));
    let shadow_alpha = if c.is_dark { 0.45 } else { 0.16 };
    let shadow = |y: i8, blur: u8| Shadow {
        offset: [0, y],
        blur,
        spread: 0,
        color: color32(Color::new(0.0, 0.0, 0.0, shadow_alpha)),
    };
    let mut widgets = base.widgets.clone();
    widgets.noninteractive = widget(surface, hairline, c.text_primary);
    widgets.inactive = widget(over(c.control_fill), Stroke::NONE, c.text_primary);
    widgets.hovered =
        widget(over(c.control_fill.with_alpha((c.control_fill.a * 1.6).min(1.0))), Stroke::NONE, c.text_primary);
    widgets.active = widget(over(c.accent_emphasis.with_alpha(0.35)), Stroke::NONE, c.text_primary);
    widgets.open = widget(over(c.hover_fill), Stroke::NONE, c.text_primary);
    let mut visuals = Visuals {
        dark_mode: c.is_dark,
        override_text_color: None,
        weak_text_color: Some(color32(c.text_muted)),
        widgets,
        hyperlink_color: color32(c.accent),
        faint_bg_color: color32(c.subtle_fill),
        extreme_bg_color: color32(c.background),
        text_edit_bg_color: Some(color32(over(c.control_fill))),
        warn_fg_color: color32(c.warning),
        error_fg_color: color32(c.error),
        window_corner_radius: Radius::corners(native::WINDOW_RADIUS),
        window_shadow: shadow(8, 28),
        window_fill: color32(c.surface_raised),
        window_stroke: Stroke::new(metrics::BORDER_WIDTH, color32(c.border_chrome)),
        window_highlight_topmost: false,
        menu_corner_radius: Radius::corners(native::MENU_RADIUS),
        panel_fill: color32(surface),
        // Menus and popovers float clearly above the window, as NSMenu does.
        popup_shadow: shadow(6, 20),
        slider_trailing_fill: true,
        collapsing_header_frame: false,
        indent_has_left_vline: false,
        // Binning renders each glyph at four fractional offsets, which blurs
        // stems. Whole-pixel glyph origins keep the monospace grid crisp; the
        // UI font turns binning back on (`native::fonts::ui_tweak`). Hinting
        // stays on. The coverage gamma is below egui's defaults (about 0.5
        // dark, 1.0 light) to come close to the weight of CoreText text.
        text_options: egui::epaint::TextOptions {
            subpixel_binning: false,
            color_transfer_function: FontColorTransferFunction::Gamma(text_gamma(c.is_dark)),
            ..base.text_options
        },
        ..base
    };
    visuals.selection.bg_fill = color32(c.accent.with_alpha(if c.is_dark { 0.38 } else { 0.28 }));
    // egui borders a focused text field with this stroke; [`focus_ring`]
    // adds the soft halo around it. It also colours selected
    // `selectable_label` text, which the few such labels pin themselves.
    //
    // [`focus_ring`]: boo_plugin::style::focus_ring
    visuals.selection.stroke = Stroke::new(1.0, color32(c.focus_ring));
    visuals.text_cursor.stroke = Stroke::new(native::CURSOR_WIDTH, color32(c.accent));
    // Code (markdown blocks, inline code) on an opaque subtle fill.
    visuals.code.bg_color = color32(over(c.subtle_fill));
    visuals.code.text_color = Some(color32(c.text_primary));
    visuals.code.corner_radius = Radius::corners(native::CODE_RADIUS);
    visuals
}

/// The whole egui style: [`visuals`] plus the native sizes in [`native`].
pub fn style(c: &ChromeColors) -> Style {
    let mut style = Style { visuals: visuals(c), ..Style::default() };
    style.text_styles = [
        (TextStyle::Small, native::SMALL.font()),
        (TextStyle::Body, native::BODY.font()),
        (TextStyle::Button, native::BODY.font()),
        (TextStyle::Heading, native::HEADING.font()),
        (TextStyle::Monospace, native::MONOSPACE.font()),
    ]
    .into();
    let spacing = &mut style.spacing;
    spacing.item_spacing = egui::vec2(native::ITEM_SPACING_X, native::ITEM_SPACING_Y);
    spacing.button_padding = egui::vec2(native::BUTTON_PADDING_X, native::BUTTON_PADDING_Y);
    spacing.interact_size.y = native::CONTROL_HEIGHT;
    spacing.window_margin = Space::margin(native::WINDOW_MARGIN);
    spacing.menu_margin = Space::margin(native::MENU_MARGIN);
    spacing.indent = native::INDENT;
    spacing.scroll = ScrollStyle::floating();
    // No coasting or rubber band of egui's own: the trackpad's momentum
    // already carries a scroll, and egui's on top made every list bounce.
    spacing.scroll.kinetic = KineticScrollStyle { decay_time: 0.0, rubber_band: false, ..Default::default() };
    spacing.slider_rail_height = native::SLIDER_RAIL;
    spacing.icon_spacing = native::ICON_SPACING;
    // Labels are not selectable text in AppKit: no I-beam over every label.
    style.interaction.selectable_labels = false;
    style.animation_time = native::ANIMATION_SECONDS;
    style
}

/// The terminal colors of `theme`, for the theme picker's preview cards.
pub fn theme_preview(theme: &TerminalTheme) -> boo_plugin::ThemePreview {
    let rgb = |c: themes::Rgb| color32(Color::from_rgb8(c));
    boo_plugin::ThemePreview {
        background: rgb(theme.background),
        foreground: rgb(theme.foreground),
        cursor: rgb(theme.cursor),
        ansi: std::array::from_fn(|i| rgb(theme.ansi[i])),
        dark: theme.is_dark(),
    }
}

/// The plugin theme from a theme and its chrome. `translucent` is the window
/// material; fills stay opaque because egui draws no vibrancy behind them.
pub fn plugin_theme(theme: &TerminalTheme, c: &ChromeColors, translucent: bool) -> Theme {
    let ansi: [Color32; 16] = std::array::from_fn(|i| color32(Color::from_rgb8(theme.ansi[i])));
    let surface = c.surface_chrome;
    let opaque_pill = |state| {
        let fill = c.pill_fill(None, state, false);
        color32(fill.blend_over(surface, fill.a))
    };
    Theme {
        name: theme.name.clone(),
        background: color32(c.background),
        foreground: color32(c.foreground),
        surface: color32(surface),
        highlight: color32(c.row_hover),
        border: color32(c.border_chrome),
        muted: color32(c.text_muted),
        accent: color32(c.accent),
        red: ansi[1],
        green: ansi[2],
        yellow: ansi[3],
        blue: ansi[4],
        ansi,
        dark: c.is_dark,
        cursor: color32(c.cursor),
        selection: color32(c.selection),
        backdrop: color32(c.surface_backdrop),
        raised: color32(c.surface_raised),
        text: color32(c.text_primary),
        text_secondary: color32(c.text_secondary),
        text_tertiary: color32(c.text_tertiary),
        border_pane: color32(c.border_pane),
        separator: color32(c.separator),
        hover_fill: color32(c.hover_fill),
        row_hover: color32(c.row_hover),
        subtle_fill: color32(c.subtle_fill),
        control_fill: color32(c.control_fill),
        accent_emphasis: color32(c.accent_emphasis),
        focus_ring: color32(c.focus_ring),
        focus_border: color32(c.focus_border),
        accent_selection_fill: color32(c.accent_selection_fill),
        success: color32(c.success),
        warning: color32(c.warning),
        error: color32(c.error),
        info: color32(c.info),
        sidebar: color32(c.sidebar_fill(false)),
        floating: color32(c.floating_fill(translucent)),
        tab_active: opaque_pill(PillState::Active),
        tab_hover: opaque_pill(PillState::Hovered),
        tab_inactive: color32(c.pill_fill(None, PillState::Rest, false)),
        tab_active_text: color32(c.tab_text(PillState::Active)),
        tab_inactive_text: color32(c.tab_text(PillState::Rest)),
        translucent,
        contrast: ChromeContrast::ALL.iter().position(|&level| level == c.contrast).unwrap_or(1) as u8,
    }
}

/// Everything one theme gives the frontend, built once per change.
#[derive(Clone, Debug)]
pub struct Applied {
    pub theme: TerminalTheme,
    pub chrome: ChromeColors,
    pub plugin: Theme,
    pub palette: Palette,
    pub style: Arc<Style>,
}

impl Applied {
    pub fn new(theme: TerminalTheme, translucent: bool) -> Self {
        let chrome = theme.chrome();
        Applied {
            plugin: plugin_theme(&theme, &chrome, translucent),
            palette: Palette::from_theme(&theme),
            style: Arc::new(style(&chrome)),
            chrome,
            theme,
        }
    }
}

/// What the theme depends on: when it changes, the theme is built again.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeKey {
    name: String,
    contrast: ChromeContrast,
    customs: Vec<Value>,
    translucent: bool,
}

impl ThemeKey {
    pub fn of<S: SettingsStore>(settings: &AppSettings<S>) -> Self {
        ThemeKey {
            name: settings.theme_name(),
            contrast: settings.chrome_contrast(),
            customs: settings.custom_themes(),
            translucent: Material::of(settings).translucent,
        }
    }

    /// The theme these settings select, applied.
    pub fn applied<S: SettingsStore>(settings: &AppSettings<S>) -> Applied {
        Applied::new(themes::resolve(settings), Material::of(settings).translucent)
    }
}

/// Per-context state, kept in egui's memory.
#[derive(Clone, Default)]
struct SyncState {
    /// The pass this state was last checked in.
    pass: Option<u64>,
    key: Option<ThemeKey>,
    applied: Option<Arc<Applied>>,
    /// The system appearance, auto theme and the theme it selects, as last
    /// applied: a change in any of them applies the system appearance again.
    follow: Option<(bool, bool, String)>,
    /// Set by the watcher thread when settings.json changed on disk.
    file_dirty: Option<Arc<AtomicBool>>,
}

fn state_id() -> egui::Id {
    egui::Id::unique("boo.visuals.sync")
}

/// The theme in use, checked against the settings at most once a pass.
/// Applies egui's style when it changes. Every frontend part that needs
/// theme colors (the plugin host, the chrome) reads them here.
pub fn current(ctx: &egui::Context, core: &GuiCore) -> Arc<Applied> {
    let mut state: SyncState = ctx.data_mut(|d| d.get_temp(state_id())).unwrap_or_default();
    let pass = ctx.cumulative_pass_nr();
    if state.pass == Some(pass) {
        if let Some(applied) = &state.applied {
            return applied.clone();
        }
    }
    state.pass = Some(pass);

    // The system appearance, while auto theme is on: also when auto theme
    // is turned on or its dark or light theme is changed.
    if let Some(theme) = ctx.system_theme() {
        let follow = core.read_settings(|s| follow_key(s, theme == egui::Theme::Dark));
        if state.follow.as_ref() != Some(&follow) {
            let dark = follow.0;
            state.follow = Some(follow);
            core.handler().update(|app, _, events| app.apply_system_appearance(dark, events));
        }
    }

    // settings.json edited outside the app.
    if state.file_dirty.is_none() {
        state.file_dirty = core.read_settings(|s| s.settings_file().map(PathBuf::from)).map(|path| watch(ctx, path));
    }
    if state.file_dirty.as_ref().is_some_and(|dirty| dirty.swap(false, Ordering::AcqRel)) {
        core.handler().update(|app, _, events| app.reload_theme_settings(events));
    }

    let key = core.read_settings(ThemeKey::of);
    let applied = match &state.applied {
        Some(applied) if state.key.as_ref() == Some(&key) => applied.clone(),
        _ => {
            let applied = Arc::new(core.read_settings(ThemeKey::applied));
            apply_style(ctx, &applied.style);
            applied.plugin.install(ctx);
            state.key = Some(key);
            state.applied = Some(applied.clone());
            ctx.request_repaint();
            applied
        }
    };
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
    applied
}

/// What the system appearance step depends on: the appearance, whether
/// auto theme is on and the theme it selects.
fn follow_key<S: SettingsStore>(settings: &AppSettings<S>, dark: bool) -> (bool, bool, String) {
    (dark, settings.auto_theme(), settings.theme_for_appearance(dark))
}

/// Puts `style` in both of egui's theme slots, so egui's own dark/light
/// switch cannot swap in its default colors.
pub fn apply_style(ctx: &egui::Context, style: &Arc<Style>) {
    ctx.options_mut(|options| {
        options.dark_style = style.clone();
        options.light_style = style.clone();
    });
}

/// Keeps the theme current: egui style, plugin theme, the terminal palette
/// and the interface size ([`Scale`], from the next pass on). Call once a
/// frame, before the palette is read.
pub fn sync(ctx: &egui::Context, core: &GuiCore, palette: &mut Palette) {
    Scale::apply(ctx, core.read_settings(|s| s.interface_size()));
    let applied = current(ctx, core);
    // After `current`: a new theme's style brings the normal duration back.
    Motion::sync(ctx, crate::native::motion::reduced(), native::ANIMATION_SECONDS);
    if *palette != applied.palette {
        *palette = applied.palette.clone();
    }
}

/// Polls `path`'s modification time once a second on a background thread;
/// on a change, sets the returned flag and wakes the UI. Cheaper than a
/// repaint every second while idle.
fn watch(ctx: &egui::Context, path: PathBuf) -> Arc<AtomicBool> {
    let dirty = Arc::new(AtomicBool::new(false));
    let flag = dirty.clone();
    let ctx = ctx.clone();
    let spawned = std::thread::Builder::new().name("boo-settings-watch".into()).spawn(move || {
        let stamp = |path: &PathBuf| std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let mut last: Option<SystemTime> = stamp(&path);
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let now = stamp(&path);
            if now != last {
                last = now;
                flag.store(true, Ordering::Release);
                ctx.request_repaint();
            }
        }
    });
    if spawned.is_err() {
        eprintln!("boo-gui: could not watch the settings file");
    }
    dirty
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_core::settings::MemoryStore;

    fn chrome(name: &str) -> (TerminalTheme, ChromeColors) {
        let theme = themes::find(name).clone();
        let chrome = theme.chrome();
        (theme, chrome)
    }

    #[test]
    fn visuals_follow_the_chrome() {
        for name in themes::names() {
            let (_, c) = chrome(name);
            let v = visuals(&c);
            assert_eq!(v.dark_mode, c.is_dark, "{name}");
            assert_eq!(v.panel_fill, color32(c.surface_chrome));
            assert_eq!(v.text_color(), color32(c.text_primary));
            assert_eq!(v.weak_text_color(), color32(c.text_muted));
            assert_eq!(v.hyperlink_color, color32(c.accent));
            assert_eq!(v.window_fill, color32(c.surface_raised));
            assert_eq!(v.widgets.inactive.bg_fill.a(), 255, "{name}: control fills are opaque");
            assert_eq!(v.widgets.hovered.bg_fill.a(), 255);
            assert_ne!(v.widgets.inactive.bg_fill, v.widgets.hovered.bg_fill, "{name}: hover shows");
        }
    }

    #[test]
    fn style_has_native_metrics() {
        let (_, c) = chrome("Boo Light");
        let s = style(&c);
        assert_eq!(s.text_styles[&TextStyle::Body].size, 13.0);
        assert_eq!(s.text_styles[&TextStyle::Small].size, 11.0);
        assert_eq!(s.spacing.interact_size.y, 24.0);
        assert_eq!(s.visuals.window_corner_radius, egui::CornerRadius::same(10));
        assert_eq!(s.visuals.menu_corner_radius, egui::CornerRadius::same(8));
        assert_eq!(s.visuals.widgets.inactive.corner_radius, egui::CornerRadius::same(7));
        assert!(!s.visuals.dark_mode);
        assert_eq!(s.spacing.slider_rail_height, 4.0);
        assert!(!s.interaction.selectable_labels);
        assert_eq!(s.visuals.code.bg_color.a(), 255, "code fill is opaque");
    }

    #[test]
    fn plugin_theme_carries_the_chrome() {
        let (theme, c) = chrome("Tokyo Night");
        let t = plugin_theme(&theme, &c, false);
        assert_eq!(t.name, "Tokyo Night");
        assert_eq!(t.background, color32(Color::from_rgb8(theme.background)));
        assert_eq!(t.foreground, color32(Color::from_rgb8(theme.foreground)));
        assert_eq!(t.surface, color32(c.surface_chrome));
        assert_eq!(t.text, color32(c.text_primary));
        assert_eq!(t.accent, color32(c.accent));
        assert_eq!(t.red, color32(Color::from_rgb8(theme.ansi[1])));
        assert_eq!(t.yellow, color32(Color::from_rgb8(theme.ansi[3])));
        assert_eq!(t.tab_active.a(), 255);
        assert_eq!(t.contrast, 1);
        assert!(t.dark && !t.translucent);
        let light = plugin_theme(&themes::find("Boo Light").clone(), &themes::find("Boo Light").chrome(), true);
        assert!(!light.dark && light.translucent);
    }

    #[test]
    fn key_tracks_the_theme_settings() {
        let mut settings = AppSettings::new(MemoryStore::new(), None, "/tmp");
        let first = ThemeKey::of(&settings);
        assert_eq!(ThemeKey::applied(&settings).theme.name, "Boo Dark");
        settings.set_theme_name("Gruvbox Light");
        assert_ne!(ThemeKey::of(&settings), first);
        let applied = ThemeKey::applied(&settings);
        assert_eq!(applied.palette, Palette::from_theme(themes::find("Gruvbox Light")));
        assert!(!applied.style.visuals.dark_mode);
        let before = ThemeKey::of(&settings);
        settings.set_chrome_contrast(ChromeContrast::Strong);
        assert_ne!(ThemeKey::of(&settings), before);
        assert_eq!(ThemeKey::applied(&settings).plugin.contrast, 2);
    }

    #[test]
    fn follow_key_tracks_auto_theme_and_its_slots() {
        let mut settings = AppSettings::new(MemoryStore::new(), None, "/tmp");
        assert_eq!(follow_key(&settings, false), (false, true, "Boo Light".to_string()), "fresh: follows");
        assert_eq!(follow_key(&settings, true), (true, true, "Boo Dark".to_string()));
        settings.set_light_theme_name("Gruvbox Light");
        assert_eq!(follow_key(&settings, false).2, "Gruvbox Light");
        settings.set_auto_theme(false);
        assert!(!follow_key(&settings, false).1);
    }

    #[test]
    fn style_lands_in_both_slots() {
        let ctx = egui::Context::default();
        let applied = Applied::new(themes::find("Boo Light").clone(), false);
        apply_style(&ctx, &applied.style);
        assert_eq!(ctx.style_of(egui::Theme::Dark).visuals.panel_fill, applied.plugin.surface);
        assert_eq!(ctx.style_of(egui::Theme::Light).visuals.panel_fill, applied.plugin.surface);
    }
}
