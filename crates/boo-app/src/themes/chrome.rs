//! The UI colors of a theme, generated from its terminal palette (Swift's
//! `GeneratedChrome` and the `TerminalTheme` token accessors).
//!
//! Surfaces form a lightness ladder in OKLab that keeps the background's hue:
//! pane (the terminal background), chrome (one step deeper), backdrop (one
//! more step). A near-black background has no room below it, so its chrome
//! steps up instead and the backdrop stays at the bottom. Text and accent are
//! pushed until they reach their contrast targets on the chrome surface.

use super::color::{luminance, Color, Rgb};
use super::oklab::{contrast, ensure_contrast, OkLab};
pub use boo_core::settings::ChromeContrast;

/// OKLab lightness steps at balanced contrast.
pub const CHROME_STEP: f64 = 0.022;
pub const BACKDROP_STEP: f64 = 0.034;
pub const RAISED_STEP: f64 = 0.035;

/// Multiplier on the OKLab lightness steps between surfaces.
pub fn surface_scale(level: ChromeContrast) -> f64 {
    match level {
        ChromeContrast::Subtle => 0.55,
        ChromeContrast::Balanced => 1.0,
        ChromeContrast::Strong => 1.7,
    }
}

/// Multiplier on border and separator alpha.
pub fn border_scale(level: ChromeContrast) -> f64 {
    match level {
        ChromeContrast::Subtle => 0.7,
        ChromeContrast::Balanced => 1.0,
        ChromeContrast::Strong => 1.5,
    }
}

/// WCAG contrast muted text keeps against the chrome surface.
pub fn muted_contrast(level: ChromeContrast) -> f64 {
    match level {
        ChromeContrast::Subtle => 4.5,
        ChromeContrast::Balanced => 4.8,
        ChromeContrast::Strong => 5.8,
    }
}

/// Swift's `ChromeContrast.label`.
pub fn contrast_label(level: ChromeContrast) -> &'static str {
    match level {
        ChromeContrast::Subtle => "Subtle",
        ChromeContrast::Balanced => "Balanced",
        ChromeContrast::Strong => "Strong",
    }
}

/// Every UI color of a theme, by role. Reach for the token that names the
/// role; the full table is in `documentation/docs/pages/theming.mdx`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChromeColors {
    // Terminal colors the chrome meets.
    /// The terminal background (the pane surface).
    pub background: Color,
    /// The terminal foreground.
    pub foreground: Color,
    pub cursor: Color,
    /// The terminal selection, with its alpha.
    pub selection: Color,

    // Surfaces.
    /// The gaps between the chrome islands: the deepest surface.
    pub surface_backdrop: Color,
    /// Sidebar, toolbar, status bar, settings and floating panels.
    pub surface_chrome: Color,
    /// Cards and raised rows inside the chrome surface.
    pub surface_raised: Color,
    /// Backdrop of drag ghosts (`surface_chrome` at 0.88).
    pub surface_ghost: Color,

    // Text.
    /// Primary text and icons on the chrome surface (at least 7:1).
    pub text_primary: Color,
    /// The muted text hue, at least `muted_contrast` on the chrome surface.
    pub text_muted: Color,
    /// Secondary text and glyphs (muted at 0.7).
    pub text_secondary: Color,
    /// Placeholders, idle glyphs, inactive icons (muted at 0.5).
    pub text_tertiary: Color,

    // Borders and fills.
    /// Opaque border for chrome islands whose strokes may overlap-draw.
    pub border_chrome: Color,
    /// Opaque border for pane islands, blended over the terminal background.
    pub border_pane: Color,
    /// Translucent hairline for separators drawn once.
    pub separator: Color,
    /// Hover fill behind rows, segments and tabs (muted at 0.10).
    pub hover_fill: Color,
    /// Opaque row hover on the chrome surface.
    pub row_hover: Color,
    /// Barely-there fill: drag slots, idle button backgrounds (muted at 0.06).
    pub subtle_fill: Color,
    /// Fill for small controls: hover circles, text fields (muted at 0.15).
    pub control_fill: Color,

    // Accent.
    /// Selection, focus, activity: at least 3:1 on the chrome and the
    /// terminal background when generated.
    pub accent: Color,
    /// Active or pressed fills and activity indicators (accent at 0.85).
    pub accent_emphasis: Color,
    /// Focus ring around focused text fields (accent at 0.7).
    pub focus_ring: Color,
    /// Border of the focused pane island (accent at 0.45).
    pub focus_border: Color,
    /// Fill behind the selected item (accent at 0.15).
    pub accent_selection_fill: Color,

    // Status, from the ANSI palette.
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub info: Color,

    /// Background luminance below one half.
    pub is_dark: bool,
    /// The level the chrome was generated with.
    pub contrast: ChromeContrast,
}

/// The least contrast of muted text on the raised card (WCAG AA for body text).
const RAISED_CONTRAST: f64 = 4.5;

impl ChromeColors {
    /// Generates the chrome of a terminal palette, as Swift's `GeneratedChrome`.
    pub fn generate(
        foreground: Rgb,
        background: Rgb,
        cursor: Rgb,
        selection: Color,
        ansi: &[Rgb; 16],
        accent_override: Option<Color>,
        level: ChromeContrast,
    ) -> Self {
        let bg_color = Color::from_rgb8(background);
        let bg = OkLab::from_color(bg_color);
        let dark = luminance(background) < 0.5;
        let k = surface_scale(level);
        let chrome_step = CHROME_STEP * k;
        let backdrop_step = BACKDROP_STEP * k;

        // Depth means darker. A background too dark to step below lifts its
        // chrome instead, and the backdrop sinks to near black.
        let room_below = bg.l - chrome_step - backdrop_step >= 0.04;
        let chrome_l = if room_below { bg.l - chrome_step } else { bg.l + chrome_step };
        let backdrop_l = (chrome_l - backdrop_step).max(0.0);
        let surface_lab = bg.with_lightness(chrome_l);
        let surface = surface_lab.to_color();
        let backdrop = bg.with_lightness(backdrop_l).to_color();
        let direction = if dark { 1.0 } else { -1.0 };
        let raised = bg.with_lightness(chrome_l + direction * RAISED_STEP * k).to_color();

        let text = ensure_contrast(Color::from_rgb8(foreground), &[surface], 7.0, dark);

        // Muted text: walk from the text toward the surface while the contrast
        // targets still hold, so it carries the theme's own tint. Dialogs put
        // it on the raised card, where it gets less contrast than on the chrome.
        let text_lab = OkLab::from_color(text);
        let target = muted_contrast(level);
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..14 {
            let mid = (lo + hi) / 2.0;
            let candidate = text_lab.mixed(&surface_lab, mid).to_color();
            if contrast(candidate, surface) >= target && contrast(candidate, raised) >= RAISED_CONTRAST {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let muted = text_lab.mixed(&surface_lab, lo).to_color();

        let accent = match accent_override {
            Some(accent) => accent,
            None => {
                let candidates = std::iter::once(cursor).chain([12, 4, 13, 5, 14, 6].into_iter().map(|i| ansi[i]));
                let pick = candidates
                    .clone()
                    .find(|c| OkLab::from_color(Color::from_rgb8(*c)).chroma() >= 0.06)
                    .unwrap_or(ansi[4]);
                ensure_contrast(Color::from_rgb8(pick), &[surface, bg_color], 3.0, dark)
            }
        };

        let border_alpha = 0.2 * border_scale(level);
        let ansi_color = |i: usize| Color::from_rgb8(ansi[i]);
        ChromeColors {
            background: bg_color,
            foreground: Color::from_rgb8(foreground),
            cursor: Color::from_rgb8(cursor),
            selection,
            surface_backdrop: backdrop,
            surface_chrome: surface,
            surface_raised: raised,
            surface_ghost: surface.with_alpha(0.88),
            text_primary: text,
            text_muted: muted,
            text_secondary: muted.with_alpha(0.7),
            text_tertiary: muted.with_alpha(0.5),
            border_chrome: muted.blend_over(surface, border_alpha),
            border_pane: muted.blend_over(bg_color, border_alpha),
            separator: muted.with_alpha(border_alpha),
            hover_fill: muted.with_alpha(0.10),
            row_hover: muted.blend_over(surface, 0.08),
            subtle_fill: muted.with_alpha(0.06),
            control_fill: muted.with_alpha(0.15),
            accent,
            accent_emphasis: accent.with_alpha(0.85),
            focus_ring: accent.with_alpha(0.7),
            focus_border: accent.with_alpha(0.45),
            accent_selection_fill: accent.with_alpha(0.15),
            success: ansi_color(2),
            warning: ansi_color(3),
            error: ansi_color(1),
            info: ansi_color(4),
            is_dark: dark,
            contrast: level,
        }
    }

    /// Fill for views that paint the gaps between islands: clear when a
    /// window material shows through (Swift's `chromeBackdropFill`).
    pub fn backdrop_fill(&self, translucent: bool) -> Color {
        if translucent {
            Color::CLEAR
        } else {
            self.surface_backdrop
        }
    }

    /// Fill for views inside the sidebar island (Swift's `chromeSidebarFill`).
    pub fn sidebar_fill(&self, translucent: bool) -> Color {
        if translucent {
            Color::CLEAR
        } else {
            self.surface_chrome
        }
    }

    /// Opaque fill under a control floating over terminals (Swift's
    /// `chromeFloatingFill`).
    pub fn floating_fill(&self, translucent: bool) -> Color {
        if translucent {
            self.surface_chrome.blend_over(self.surface_backdrop, material::SIDEBAR_TINT)
        } else {
            self.surface_chrome
        }
    }

    /// The tinted backdrop laid over the window blur, or the opaque backdrop.
    pub fn window_fill(&self, translucent: bool) -> Color {
        if translucent {
            self.surface_backdrop.with_alpha(material::BACKDROP_TINT)
        } else {
            self.surface_backdrop
        }
    }

    /// An island's fill: opaque, or at `SIDEBAR_TINT` over the blur.
    pub fn island_fill(&self, fill: Color, translucent: bool) -> Color {
        if translucent {
            fill.with_alpha(material::SIDEBAR_TINT)
        } else {
            fill
        }
    }

    /// The pane fill: the terminal background, at `TERMINAL_OPACITY` while
    /// terminals are translucent (Swift's `paneFill`).
    pub fn pane_fill(&self, terminals_translucent: bool) -> Color {
        if terminals_translucent {
            self.background.with_alpha(material::TERMINAL_OPACITY)
        } else {
            self.background
        }
    }

    /// A workspace pill's or tab's fill (Swift's `WorkspacePillStyle`):
    /// `tint` is the workspace color, None for a neutral pill.
    pub fn pill_fill(&self, tint: Option<Color>, state: PillState, translucent: bool) -> Color {
        let alpha = pill::fill_alpha(tint.is_some(), state);
        let boost = if translucent { material::PILL_FILL_BOOST } else { 1.0 };
        tint.unwrap_or(self.text_muted).with_alpha((alpha * boost).min(1.0))
    }

    /// A tab title's color for its state.
    pub fn tab_text(&self, state: PillState) -> Color {
        match state {
            PillState::Active => self.text_primary,
            PillState::Hovered => self.text_primary.with_alpha(0.8),
            PillState::Rest => self.text_muted,
        }
    }
}

/// A pill's or tab's interaction state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PillState {
    Active,
    Hovered,
    Rest,
}

/// Workspace pill and tab constants (Swift's `WorkspacePillStyle`).
pub mod pill {
    use super::PillState;

    /// Fill alpha of a neutral pill by state.
    pub const NEUTRAL_ACTIVE: f64 = 0.18;
    pub const NEUTRAL_HOVERED: f64 = 0.11;
    pub const NEUTRAL_REST: f64 = 0.06;
    /// Fill alpha of a colored pill by state.
    pub const COLORED_ACTIVE: f64 = 0.22;
    pub const COLORED_HOVERED: f64 = 0.12;
    pub const COLORED_REST: f64 = 0.06;
    /// The active tab of a filled tab bar: muted text at this alpha.
    pub const FILL_TAB_ACTIVE: f64 = 0.20;
    /// The hairline around the active filled tab.
    pub const FILL_TAB_HAIRLINE: f64 = 0.18;

    pub fn fill_alpha(colored: bool, state: PillState) -> f64 {
        match (colored, state) {
            (false, PillState::Active) => NEUTRAL_ACTIVE,
            (false, PillState::Hovered) => NEUTRAL_HOVERED,
            (false, PillState::Rest) => NEUTRAL_REST,
            (true, PillState::Active) => COLORED_ACTIVE,
            (true, PillState::Hovered) => COLORED_HOVERED,
            (true, PillState::Rest) => COLORED_REST,
        }
    }
}

/// Window material constants (Swift's `WindowMaterial`).
pub mod material {
    /// Opacity of the theme backdrop laid over the blur.
    pub const BACKDROP_TINT: f64 = 0.65;
    /// Opacity of the sidebar island's fill over the backdrop tint.
    pub const SIDEBAR_TINT: f64 = 0.6;
    /// Opacity of the settings window's detail island and its cards.
    pub const CONTENT_TINT: f64 = 0.72;
    /// Multiplier on pill fills over the blur.
    pub const PILL_FILL_BOOST: f64 = 2.0;
    /// Hairline alpha of a resting pill over the blur.
    pub const PILL_HAIRLINE_ALPHA: f64 = 0.22;
    /// Opacity of a terminal's default background while translucent.
    pub const TERMINAL_OPACITY: f64 = 0.75;
}

/// Island geometry, in points (Swift's `IslandMetrics`).
pub mod metrics {
    pub const GAP: f32 = 8.0;
    pub const BAR_GAP: f32 = 4.0;
    /// Under the header, where it meets the panes (tighter than `BAR_GAP`).
    pub const HEADER_BOTTOM_GAP: f32 = 3.0;
    /// Above the status bar, where the panes meet it.
    pub const FOOTER_TOP_GAP: f32 = 1.0;
    /// Below the status bar, to the window's bottom edge.
    pub const FOOTER_BOTTOM_GAP: f32 = 3.0;
    /// Between the sidebar tab strip and the sidebar island's edge.
    pub const TAB_BAR_EDGE_PADDING: f32 = 2.0;
    /// The status bar's height (Swift's comfortable `DensityMetrics`).
    pub const STATUS_BAR_HEIGHT: f32 = 28.0;
    pub const RADIUS: f32 = 10.0;
    pub const INNER_RADIUS: f32 = 8.0;
    pub const CONTROL_RADIUS: f32 = 7.0;
    pub const BORDER_WIDTH: f32 = 1.0;
    pub const CONTENT_INSET: f32 = 8.0;
    pub const TOOLBAR_HEIGHT: f32 = 44.0;
    pub const COMPACT_TOOLBAR_HEIGHT: f32 = 40.0;
    pub const CLOSE_BUTTON_SIZE: f32 = 18.0;
}
