//! The theme colors plugins draw with (Swift's `ThemeSnapshot` plus the
//! generated chrome tokens). The host fills every field from the selected
//! theme; [`Theme::default`] is a dark theme for tests and headless use.

use egui::Color32;

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub name: String,
    /// The terminal background.
    pub background: Color32,
    /// The terminal text.
    pub foreground: Color32,
    /// Panels and the sidebar, a step off the background.
    pub surface: Color32,
    /// Hovered or selected rows.
    pub highlight: Color32,
    pub border: Color32,
    /// Secondary text.
    pub muted: Color32,
    pub accent: Color32,
    pub red: Color32,
    pub green: Color32,
    pub yellow: Color32,
    pub blue: Color32,
    /// The 16 ANSI colors.
    pub ansi: [Color32; 16],
    pub dark: bool,

    /// The terminal cursor.
    pub cursor: Color32,
    /// The text selection fill (translucent).
    pub selection: Color32,
    /// Behind the panels: the window backdrop, a step further from the
    /// background than `surface`.
    pub backdrop: Color32,
    /// Raised surfaces: popovers, menus, cards.
    pub raised: Color32,
    /// Main UI text (readable on `surface`, at least 7:1).
    pub text: Color32,
    /// `muted` at 70%.
    pub text_secondary: Color32,
    /// `muted` at 50%: placeholders and idle icons.
    pub text_tertiary: Color32,
    /// Lines between split panes.
    pub border_pane: Color32,
    /// Thin separators inside panels.
    pub separator: Color32,
    /// A hovered button.
    pub hover_fill: Color32,
    /// A hovered list row.
    pub row_hover: Color32,
    /// Quiet fills: badges, inactive pills.
    pub subtle_fill: Color32,
    /// Text fields and buttons at rest.
    pub control_fill: Color32,
    /// The accent, one step stronger (pressed, emphasis).
    pub accent_emphasis: Color32,
    /// The ring around focused controls.
    pub focus_ring: Color32,
    /// The border of a focused field.
    pub focus_border: Color32,
    /// A selected row in an accent-colored list.
    pub accent_selection_fill: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub error: Color32,
    pub info: Color32,
    /// The sidebar fill (transparent when the window is translucent).
    pub sidebar: Color32,
    /// Floating panels: popovers, palettes, toasts.
    pub floating: Color32,
    /// Pill and tab fills by state.
    pub tab_active: Color32,
    pub tab_hover: Color32,
    pub tab_inactive: Color32,
    /// Pill and tab text by state.
    pub tab_active_text: Color32,
    pub tab_inactive_text: Color32,
    /// The window material lets the desktop show through.
    pub translucent: bool,
    /// The chrome contrast level: 0 subtle, 1 balanced, 2 strong.
    pub contrast: u8,
}

impl Default for Theme {
    fn default() -> Self {
        let ansi = [
            Color32::from_rgb(0x1d, 0x1f, 0x21),
            Color32::from_rgb(0xcc, 0x66, 0x66),
            Color32::from_rgb(0xb5, 0xbd, 0x68),
            Color32::from_rgb(0xf0, 0xc6, 0x74),
            Color32::from_rgb(0x81, 0xa2, 0xbe),
            Color32::from_rgb(0xb2, 0x94, 0xbb),
            Color32::from_rgb(0x8a, 0xbe, 0xb7),
            Color32::from_rgb(0xc5, 0xc8, 0xc6),
            Color32::from_rgb(0x66, 0x66, 0x66),
            Color32::from_rgb(0xd5, 0x4e, 0x53),
            Color32::from_rgb(0xb9, 0xca, 0x4a),
            Color32::from_rgb(0xe7, 0xc5, 0x47),
            Color32::from_rgb(0x7a, 0xa6, 0xda),
            Color32::from_rgb(0xc3, 0x97, 0xd8),
            Color32::from_rgb(0x70, 0xc0, 0xb1),
            Color32::from_rgb(0xea, 0xea, 0xea),
        ];
        let accent = Color32::from_rgb(0x4c, 0x9a, 0xff);
        let foreground = Color32::from_gray(220);
        let muted = Color32::from_gray(120);
        let alpha = |c: Color32, a: f32| c.gamma_multiply(a);
        Self {
            name: "Default".into(),
            background: Color32::from_gray(12),
            foreground,
            surface: Color32::from_gray(16),
            highlight: Color32::from_gray(28),
            border: Color32::from_gray(34),
            muted,
            accent,
            red: ansi[1],
            green: ansi[2],
            yellow: ansi[3],
            blue: ansi[4],
            ansi,
            dark: true,
            cursor: foreground,
            selection: alpha(accent, 0.3),
            backdrop: Color32::from_gray(8),
            raised: Color32::from_gray(24),
            text: foreground,
            text_secondary: alpha(muted, 0.7),
            text_tertiary: alpha(muted, 0.5),
            border_pane: Color32::from_gray(34),
            separator: alpha(muted, 0.2),
            hover_fill: alpha(foreground, 0.08),
            row_hover: Color32::from_gray(28),
            subtle_fill: alpha(foreground, 0.05),
            control_fill: alpha(foreground, 0.08),
            accent_emphasis: accent,
            focus_ring: alpha(accent, 0.6),
            focus_border: alpha(accent, 0.45),
            accent_selection_fill: alpha(accent, 0.22),
            success: ansi[2],
            warning: ansi[3],
            error: ansi[1],
            info: ansi[4],
            sidebar: Color32::from_gray(16),
            floating: Color32::from_gray(24),
            tab_active: Color32::from_gray(36),
            tab_hover: Color32::from_gray(28),
            tab_inactive: Color32::TRANSPARENT,
            tab_active_text: foreground,
            tab_inactive_text: muted,
            translucent: false,
            contrast: 1,
        }
    }
}

impl Theme {
    fn context_id() -> egui::Id {
        egui::Id::unique("boo.plugin.theme")
    }

    /// Makes this theme the one [`Theme::of`] returns for `ctx`: the host
    /// calls it when the theme changes, so widgets that only get a [`egui::Ui`]
    /// (the [`crate::style::Button`] family) draw in theme tokens.
    pub fn install(&self, ctx: &egui::Context) {
        ctx.data_mut(|d| d.insert_temp(Self::context_id(), std::sync::Arc::new(self.clone())));
    }

    /// The theme installed on `ctx` ([`Theme::install`]); the default dark
    /// theme when none is.
    pub fn of(ctx: &egui::Context) -> std::sync::Arc<Theme> {
        ctx.data(|d| d.get_temp::<std::sync::Arc<Theme>>(Self::context_id()))
            .unwrap_or_else(|| std::sync::Arc::new(Theme::default()))
    }
}

/// The terminal colors of a theme, for a preview (the theme picker's cards).
/// The host fills it from [`crate::Host::theme_preview`].
#[derive(Clone, Debug, PartialEq)]
pub struct ThemePreview {
    pub background: Color32,
    pub foreground: Color32,
    pub cursor: Color32,
    /// The 16 ANSI colors.
    pub ansi: [Color32; 16],
    pub dark: bool,
}

impl ThemePreview {
    /// A neutral stand-in for a theme whose colors the host cannot give.
    pub fn fallback(dark: bool) -> Self {
        let (background, foreground) = if dark {
            (Color32::from_rgb(0x1e, 0x1f, 0x24), Color32::from_rgb(0xe4, 0xe4, 0xe7))
        } else {
            (Color32::from_rgb(0xfb, 0xfb, 0xfa), Color32::from_rgb(0x27, 0x27, 0x2a))
        };
        Self { background, foreground, cursor: foreground, ansi: Theme::default().ansi, dark }
    }
}
