//! The chrome's colors, all derived from one [`Theme`]. Parts draw with these
//! roles and never name a color; a new theme recolors every bar and panel.

use boo_plugin::Theme;
use eframe::egui::Color32;

use crate::native::vibrancy::{tint, Material};

/// Color roles for the chrome. Build with [`Tokens::from_theme`] once a frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Tokens {
    /// The theme the roles come from, for anything not covered here.
    pub theme: Theme,
    /// Behind everything, showing in the gaps between panes.
    pub window: Color32,
    /// The sidebar.
    pub surface: Color32,
    /// The workspace bar.
    pub bar: Color32,
    /// A pane's tab strip and its inactive tabs.
    pub tab_strip: Color32,
    /// The active tab of a pane without focus.
    pub tab_idle: Color32,
    /// The active tab of the focused pane.
    pub tab_active: Color32,
    /// A hovered inactive tab or pill.
    pub tab_hover: Color32,
    /// Label of the active tab or pill.
    pub tab_active_text: Color32,
    /// Label of an inactive tab or pill.
    pub tab_inactive_text: Color32,
    /// Popovers, menus and cards.
    pub raised: Color32,
    /// Floating panels: palettes, toasts.
    pub floating: Color32,
    /// Text fields and buttons at rest.
    pub control: Color32,
    /// The terminal (and content) background, opaque: detached windows and
    /// anything else drawn without the window material.
    pub terminal: Color32,
    /// A terminal pane's fill in the main window: `terminal`, at the
    /// material's terminal opacity.
    pub pane: Color32,
    /// The window material these tokens were tinted for.
    pub material: Material,
    /// A hovered row or pill.
    pub hover: Color32,
    /// A hovered button.
    pub hover_strong: Color32,
    /// The shown workspace's pill: the active tab's fill, lifted and faintly
    /// tinted toward the accent, so it outranks the active tab beneath it.
    pub selected: Color32,
    /// Separator lines.
    pub border: Color32,
    /// A pane island's hairline.
    pub border_pane: Color32,
    /// The focused pane island's hairline: the accent at 0.45.
    pub focus_border: Color32,
    /// The ring around the focused pane when there are several.
    pub focus_ring: Color32,
    /// Main text.
    pub text: Color32,
    /// Inactive labels.
    pub text_dim: Color32,
    /// Headings, handles and secondary lines.
    pub text_muted: Color32,
    /// Idle icons and empty-state text.
    pub text_faint: Color32,
    /// A workspace without a color.
    pub neutral: Color32,
    pub accent: Color32,
    /// The accent, one step stronger (pressed, emphasis).
    pub accent_emphasis: Color32,
    /// Text on an `accent` fill.
    pub on_accent: Color32,
    /// Needs attention (orange).
    pub warning: Color32,
    /// Text on a `warning` fill.
    pub on_warning: Color32,
    pub error: Color32,
    pub success: Color32,
    pub info: Color32,
    /// Dims the terminal under an overlay (quick select).
    pub scrim: Color32,
}

impl Tokens {
    /// Maps the theme's semantic chrome colors onto the roles. Only
    /// `tab_idle` and the `on_*` text colors are derived here.
    pub fn from_theme(theme: &Theme) -> Self {
        let bg = theme.background;
        Tokens {
            window: theme.backdrop,
            surface: theme.sidebar,
            bar: theme.surface,
            tab_strip: theme.tab_inactive,
            tab_idle: mix(theme.tab_inactive, theme.tab_active, 0.5),
            tab_active: theme.tab_active,
            tab_hover: theme.tab_hover,
            tab_active_text: theme.tab_active_text,
            tab_inactive_text: theme.tab_inactive_text,
            raised: theme.raised,
            floating: theme.floating,
            control: theme.control_fill,
            terminal: bg,
            pane: bg,
            material: Material::OPAQUE,
            hover: theme.row_hover,
            hover_strong: theme.hover_fill,
            selected: {
                let (lift, by, tint) = if theme.dark {
                    (theme.foreground, SELECTED_LIFT_DARK, SELECTED_TINT_DARK)
                } else {
                    (Color32::WHITE, SELECTED_LIFT_LIGHT, SELECTED_TINT_LIGHT)
                };
                mix(mix(theme.tab_active, lift, by), theme.accent, tint)
            },
            border: theme.separator,
            border_pane: theme.border_pane,
            focus_border: theme.focus_border,
            focus_ring: theme.focus_ring,
            text: theme.text,
            text_dim: theme.text_secondary,
            text_muted: theme.text_secondary,
            text_faint: theme.text_tertiary,
            neutral: theme.text_tertiary,
            accent: theme.accent,
            accent_emphasis: theme.accent_emphasis,
            on_accent: contrast(theme.accent, theme),
            warning: theme.warning,
            on_warning: contrast(theme.warning, theme),
            error: theme.error,
            success: theme.success,
            info: theme.info,
            scrim: Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), 64),
            theme: theme.clone(),
        }
    }

    /// The color for an agent state dot and its attention text.
    pub fn agent_state(&self, state: boo_core::agents::State) -> Color32 {
        use boo_core::agents::State;
        match state {
            State::Working => self.text,
            State::NeedsInput => self.warning,
            State::Error => self.error,
            State::Done => self.success,
        }
    }

    /// A tab group's or workspace's tint; `None` falls back to the accent.
    pub fn group_color(&self, color: boo_core::pane::WorkspaceColor) -> Color32 {
        color.rgb().map_or(self.accent, |(r, g, b)| Color32::from_rgb(r, g, b))
    }

    /// A group's tint washed into the tab strip, behind its member tabs.
    pub fn group_fill(&self, color: boo_core::pane::WorkspaceColor) -> Color32 {
        mix(self.tab_strip, self.group_color(color), 0.18)
    }

    /// The translucent fill of a tab drop zone.
    pub fn drop_zone(&self) -> Color32 {
        self.accent.gamma_multiply(0.22)
    }
}

impl Tokens {
    /// These tokens over `material`: the window background, sidebar and bars
    /// let the desktop through,
    /// and terminal panes too when `translucentTerminals` is on.
    pub fn with_material(mut self, material: Material) -> Self {
        let island = material.island_alpha();
        self.window = tint(self.theme.backdrop, material.backdrop_alpha());
        self.surface = tint(self.theme.sidebar, island);
        self.bar = tint(self.theme.surface, island);
        self.pane = tint(self.theme.background, material.terminal_alpha());
        self.material = material;
        self
    }
}

impl Default for Tokens {
    fn default() -> Self {
        Self::from_theme(&Theme::default())
    }
}

/// How far the shown workspace's pill lifts the tab fill: toward the
/// foreground on dark themes, toward white on light ones, so it reads light
/// rather than heavy on the bar.
const SELECTED_LIFT_DARK: f32 = 0.13;
const SELECTED_LIFT_LIGHT: f32 = 1.0;
/// How far the lifted fill then leans to the accent: a hint, not a color.
const SELECTED_TINT_DARK: f32 = 0.06;
const SELECTED_TINT_LIGHT: f32 = 0.07;

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let channel = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(channel(a.r(), b.r()), channel(a.g(), b.g()), channel(a.b(), b.b()))
}

fn luminance(c: Color32) -> f32 {
    (0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32) / 255.0
}

/// Whichever of the theme's background and foreground reads better on `fill`.
fn contrast(fill: Color32, theme: &Theme) -> Color32 {
    let (bg, fg) = (theme.background, theme.foreground);
    let l = luminance(fill);
    if (l - luminance(bg)).abs() >= (l - luminance(fg)).abs() {
        bg
    } else {
        fg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_follow_the_theme() {
        let theme = Theme::default();
        let tokens = Tokens::from_theme(&theme);
        assert_eq!(tokens.accent, theme.accent);
        assert_eq!(tokens.terminal, theme.background);
        assert_eq!(tokens.text, theme.text);
        assert_eq!(tokens.error, theme.error);
    }

    #[test]
    fn chrome_follows_the_semantic_fields() {
        let theme = Theme::default();
        let tokens = Tokens::from_theme(&theme);
        assert_eq!(tokens.window, theme.backdrop);
        assert_eq!(tokens.surface, theme.sidebar);
        assert_eq!(tokens.tab_active, theme.tab_active);
        assert_eq!(tokens.tab_strip, theme.tab_inactive);
        assert_eq!(tokens.tab_inactive_text, theme.tab_inactive_text);
        assert_eq!(tokens.border, theme.separator);
        assert_eq!(tokens.focus_ring, theme.focus_ring);
    }

    #[test]
    fn text_on_fills_contrasts() {
        let theme = Theme {
            background: Color32::from_rgb(10, 10, 10),
            foreground: Color32::from_rgb(240, 240, 240),
            warning: Color32::from_rgb(250, 200, 0),
            ..Theme::default()
        };
        assert_eq!(Tokens::from_theme(&theme).on_warning, theme.background);
    }

    #[test]
    fn opaque_material_changes_nothing() {
        let tokens = Tokens::default();
        assert_eq!(tokens.clone().with_material(Material::OPAQUE), tokens);
        assert_eq!(tokens.pane, tokens.terminal);
    }

    #[test]
    fn material_tints_only_the_window_sidebar_and_bars() {
        use crate::native::vibrancy::Backend;
        use boo_core::settings::WindowMaterial;
        let theme = Theme::default();
        let opaque = Tokens::from_theme(&theme);
        let glass = Material::resolve(WindowMaterial::Vibrancy, false, Backend::Blur);
        let tokens = opaque.clone().with_material(glass);
        assert_eq!(tokens.window, theme.backdrop.gamma_multiply(0.65));
        assert_eq!(tokens.surface, theme.sidebar.gamma_multiply(0.6));
        assert_eq!(tokens.bar, theme.surface.gamma_multiply(0.6));
        assert_eq!(tokens.pane, theme.background, "terminals stay opaque");
        assert_eq!(tokens.terminal, opaque.terminal);
        assert_eq!(tokens.tab_strip, opaque.tab_strip);

        let terminals = Material::resolve(WindowMaterial::Vibrancy, true, Backend::Blur);
        let tokens = opaque.clone().with_material(terminals);
        assert_eq!(tokens.pane, theme.background.gamma_multiply(0.75));
        assert_eq!(tokens.terminal, theme.background);
    }
}
