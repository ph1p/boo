//! Boo's visual language: one type scale, one spacing scale, one set of
//! control sizes and radii, and one icon set. The GUI and every plugin draw
//! through these names, so nothing picks its own font size, padding or icon.
//!
//! - [`Type`]: text roles (`caption` 10 … `display` 22), each a size, a real
//!   weight and a family. `Type::Body.font()` is a [`FontId`].
//! - [`Space`]: the spacing scale (`xxs` 2 … `xxl` 24) and the island
//!   metrics, named on it.
//! - [`Size`]: row and control heights, and the sidebar's widths.
//! - [`Motion`]: animation durations.
//! - [`Radius`]: corner radii.
//! - [`Icon`] and [`IconSize`]: Lucide stroke icons, drawn from the bundled
//!   icon font ([`paint_icon`], [`UiExt::icon_button`]).
//! - [`Button`], [`Segmented`], [`Switch`] and [`Select`]: the controls, in theme
//!   tokens ([`crate::Theme::of`]), with one hover, press, focus and
//!   disabled treatment.
//! - [`Scale`]: the interface size (Small, Medium, Large).
//! - [`crate::ui`]: the sidebar widgets built on these, and their rules
//!   ([`crate::ui::Header`]: every panel opens with one).
//!
//! # Interface size
//!
//! Every value above is the Medium size, in points. The Small and Large
//! interface sizes do not change them: [`Scale::apply`] sets egui's zoom
//! factor, which multiplies every point the chrome lays out (text, icons,
//! spacing, bars, island metrics, egui's own widgets) on the way to
//! physical pixels. The names stay `const`, the guide's numbers stay the
//! numbers the code uses, and nothing outside this module repeats a factor.
//! A scaled step need not be a whole point on screen (6 pt at Large is 6.75):
//! egui snaps the shapes it paints to physical pixels instead. The factors
//! are sixteenths, so the pixel grid and the point grid meet every few
//! points (on a 2x screen: every 8 pt at Small, every 4 pt at Large).
//!
//! Content that keeps its own size under the zoom (the terminal font, and
//! the editor and markdown views that share it) converts its size with
//! [`Scale::unscaled`]: 13 pt stays 13 pt on screen at every interface size.
//!
//! Colors are not here: they come from the theme ([`crate::Theme`]).
//!
//! The fonts behind the names are registered by [`install_fonts`]: the icon
//! font, and the weight families (`ui-medium`, `ui-semibold`, `ui-bold`).
//! The host loads real weighted faces into them first; without those they
//! fall back to the regular face, never to a drawn-twice faux bold.

mod button;
mod field;
mod focus;
mod icon;
mod select;
mod slider;

pub use button::{
    on_color, segment_width, submit_hint, Button, ButtonColors, ButtonSize, ButtonState, ButtonVariant, Segmented,
    Switch,
};
pub use field::{field_box, select_all};
pub use focus::{focus_ring, focus_ring_at};
pub use icon::{paint_icon, paint_icon_rotated, Icon, IconSize, UiExt};
pub use select::{chevron_box, paint_chevron_box, Select};
pub use slider::Slider;

use std::sync::{Arc, LazyLock};

use boo_core::settings::InterfaceSize;
use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, RichText, TextFormat};

/// A font weight. The UI family has a face (or variation instance) per
/// weight; see [`install_fonts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
    Bold,
}

impl Weight {
    pub const ALL: [Weight; 4] = [Weight::Regular, Weight::Medium, Weight::Semibold, Weight::Bold];

    /// The OpenType `wght` value (Apple's SF Pro scale).
    pub const fn wght(self) -> f32 {
        match self {
            Weight::Regular => 400.0,
            Weight::Medium => 510.0,
            Weight::Semibold => 590.0,
            Weight::Bold => 700.0,
        }
    }

    /// The egui family name of this weight; `None` for regular, which is
    /// egui's proportional family.
    pub const fn family_name(self) -> Option<&'static str> {
        match self {
            Weight::Regular => None,
            Weight::Medium => Some("ui-medium"),
            Weight::Semibold => Some("ui-semibold"),
            Weight::Bold => Some("ui-bold"),
        }
    }

    /// The font data key the host registers this weight's face under (the
    /// family name: `ui-semibold`).
    pub const fn face_name(self) -> Option<&'static str> {
        self.family_name()
    }

    /// The egui family of this weight.
    pub fn family(self) -> FontFamily {
        match self.family_name() {
            None => FontFamily::Proportional,
            Some(name) => FontFamily::Name(name.into()),
        }
    }
}

/// The text roles. Every piece of UI text uses one of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Type {
    /// 11 regular (HIG Subheadline): status bar, metadata, timestamps.
    Caption,
    /// 11 semibold: badges and counters.
    CaptionStrong,
    /// 11 semibold, sentence case, muted: section headers ("Pinned").
    Section,
    /// 13 regular (HIG Body): pane tabs, sidebar rows, lists, menus, chips,
    /// tooltips.
    Body,
    /// 13 semibold: the selected tab, emphasised rows.
    BodyStrong,
    /// 13 regular: workspace rows, form rows, inputs, buttons, palette rows.
    Control,
    /// 13 semibold: the active workspace, the primary button.
    ControlStrong,
    /// 15 semibold (HIG Title 3): panel titles such as Files, Git, Agents.
    Headline,
    /// 17 semibold (HIG Title 2): dialog and settings page titles.
    Title,
    /// 26 bold (HIG Large Title): welcome and empty-state hero.
    Display,
    /// 11 monospace.
    MonoCaption,
    /// 13 monospace.
    MonoBody,
}

impl Type {
    pub const ALL: [Type; 12] = [
        Type::Caption,
        Type::CaptionStrong,
        Type::Section,
        Type::Body,
        Type::BodyStrong,
        Type::Control,
        Type::ControlStrong,
        Type::Headline,
        Type::Title,
        Type::Display,
        Type::MonoCaption,
        Type::MonoBody,
    ];

    /// The role's name in the style guide (`body-strong`).
    pub const fn name(self) -> &'static str {
        match self {
            Type::Caption => "caption",
            Type::CaptionStrong => "caption-strong",
            Type::Section => "section",
            Type::Body => "body",
            Type::BodyStrong => "body-strong",
            Type::Control => "control",
            Type::ControlStrong => "control-strong",
            Type::Headline => "headline",
            Type::Title => "title",
            Type::Display => "display",
            Type::MonoCaption => "mono-caption",
            Type::MonoBody => "mono-body",
        }
    }

    /// Size in points.
    pub const fn size(self) -> f32 {
        match self {
            Type::Caption | Type::CaptionStrong | Type::Section | Type::MonoCaption => 11.0,
            Type::Body | Type::BodyStrong | Type::MonoBody | Type::Control | Type::ControlStrong => 13.0,
            Type::Headline => 15.0,
            Type::Title => 17.0,
            Type::Display => 26.0,
        }
    }

    pub const fn weight(self) -> Weight {
        match self {
            Type::Display => Weight::Bold,
            Type::CaptionStrong
            | Type::Section
            | Type::BodyStrong
            | Type::ControlStrong
            | Type::Headline
            | Type::Title => Weight::Semibold,
            _ => Weight::Regular,
        }
    }

    pub const fn is_mono(self) -> bool {
        matches!(self, Type::MonoCaption | Type::MonoBody)
    }

    /// No role is set in capitals: section headers use sentence case.
    pub const fn uppercase(self) -> bool {
        false
    }

    /// Extra space between letters, in points.
    pub const fn letter_spacing(self) -> f32 {
        0.0
    }

    pub fn family(self) -> FontFamily {
        if self.is_mono() {
            FontFamily::Monospace
        } else {
            self.weight().family()
        }
    }

    /// The font of this role.
    pub fn font(self) -> FontId {
        FontId::new(self.size(), self.family())
    }

    /// `text` in this role: font, letter spacing and capitals applied.
    /// Add a color with `.color(...)`.
    pub fn rich(self, text: impl Into<String>) -> RichText {
        let text: String = text.into();
        let text = if self.uppercase() { text.to_uppercase() } else { text };
        RichText::new(text).font(self.font()).extra_letter_spacing(self.letter_spacing())
    }

    /// A [`TextFormat`] of this role, for layout jobs.
    pub fn format(self, color: Color32) -> TextFormat {
        TextFormat { font_id: self.font(), color, extra_letter_spacing: self.letter_spacing(), ..Default::default() }
    }
}

/// The spacing scale, in points. Paddings, gaps and margins come from here.
pub struct Space;

impl Space {
    pub const XXS: f32 = 2.0;
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 6.0;
    pub const MD: f32 = 8.0;
    pub const LG: f32 = 12.0;
    pub const XL: f32 = 16.0;
    pub const XXL: f32 = 24.0;

    /// The whole scale, smallest first, with names (for the style guide).
    pub const SCALE: [(&'static str, f32); 7] = [
        ("xxs", Self::XXS),
        ("xs", Self::XS),
        ("sm", Self::SM),
        ("md", Self::MD),
        ("lg", Self::LG),
        ("xl", Self::XL),
        ("xxl", Self::XXL),
    ];

    /// Between an icon and its label.
    pub const ICON_GAP: f32 = Self::SM;
    /// Inside an island, around its content.
    pub const CONTENT_INSET: f32 = Self::MD;
    /// Island metrics: between islands.
    pub const GAP: f32 = Self::MD;
    /// Between a bar and the panes.
    pub const BAR_GAP: f32 = Self::XS;
    /// Under the header, where it meets the panes. Off the scale: with
    /// `BAR_GAP` above, 3 leaves the header's pills as much room below as
    /// the window's top edge and border leave above.
    pub const HEADER_BOTTOM_GAP: f32 = 3.0;
    /// Above the status bar. A documented exception from Swift: off the scale.
    pub const FOOTER_TOP_GAP: f32 = 1.0;
    /// Below the status bar. A documented exception from Swift: off the scale.
    pub const FOOTER_BOTTOM_GAP: f32 = 3.0;

    /// The same margin on every side.
    pub fn margin(value: f32) -> Margin {
        Margin::same(value as i8)
    }

    /// A margin of `x` left and right and `y` top and bottom.
    pub fn margin_xy(x: f32, y: f32) -> Margin {
        Margin::symmetric(x as i8, y as i8)
    }
}

/// Heights of rows and controls, in points.
pub struct Size;

impl Size {
    /// Sidebar and list rows.
    pub const ROW: f32 = 28.0;
    /// File tree rows.
    pub const TREE_ROW: f32 = 26.0;
    /// Small buttons and inputs in panels.
    pub const CONTROL_SM: f32 = 24.0;
    /// Pills, toolbar buttons, form controls.
    pub const CONTROL: f32 = 28.0;
    /// Large and primary buttons.
    pub const CONTROL_LG: f32 = 32.0;
    /// The square hit box of an icon button.
    pub const ICON_BUTTON: f32 = 28.0;
    /// A close button.
    pub const CLOSE: f32 = 18.0;
    /// A pane tab strip.
    pub const TAB: f32 = 32.0;
    /// The toolbar strip at the top of the window.
    pub const TOOLBAR: f32 = 40.0;
    /// The sidebar's width when nothing set it, and after a double-click on
    /// its edge.
    pub const SIDEBAR_DEFAULT: f32 = 260.0;
    /// The narrowest an open sidebar gets.
    pub const SIDEBAR_MIN: f32 = 200.0;
    /// The widest the sidebar gets.
    pub const SIDEBAR_MAX: f32 = 480.0;
    /// Dragged narrower than this, the sidebar collapses.
    pub const SIDEBAR_SNAP: f32 = 160.0;
    /// The invisible hit strip on a resizable edge.
    pub const RESIZE_HANDLE: f32 = 6.0;
    /// The accent line marking where a dragged row or pill lands.
    pub const DROP_LINE: f32 = 2.0;
    /// A workspace tile in the rail.
    pub const RAIL_TILE: f32 = 36.0;
    /// The ring around a focused pane.
    pub const FOCUS_RING: f32 = 1.5;
    /// The ring around the shown workspace's rail tile.
    pub const ACTIVE_RING: f32 = 2.0;
    /// A workspace colour dot, or an attention badge.
    pub const DOT: f32 = 8.0;
    /// The most of the sidebar height its workspace section takes, as a
    /// fraction; longer lists scroll.
    pub const SIDEBAR_WORKSPACES_SHARE: f32 = 0.4;
    /// A two-line row: a name over a muted caption (bookmarks).
    pub const ROW_TWO_LINE: f32 = 40.0;
    /// A sparkline chart's height.
    pub const SPARKLINE: f32 = 28.0;
    /// A usage bar's height.
    pub const BAR: f32 = 6.0;
    /// A chart line's stroke width.
    pub const CHART_STROKE: f32 = 1.5;
    /// A hairline: card borders and thin rules.
    pub const HAIRLINE: f32 = 1.0;
}

/// Durations of chrome animations, in seconds.
pub struct Motion;

impl Motion {
    /// The sidebar opening or closing (ease-out).
    pub const SIDEBAR: f32 = 0.18;
    /// A disclosure chevron turning.
    pub const CHEVRON: f32 = 0.12;
    /// A group of workspaces folding or unfolding: its members shrink or
    /// grow in place, so a fold shows where they went (ease-out).
    pub const FOLD: f32 = 0.2;
    /// Dragged-past items sliding apart, or back on a cancel (ease-out).
    pub const SLIDE: f32 = 0.15;
    /// A control's hover fill fading in or out.
    pub const HOVER: f32 = 0.10;
    /// A pressed control's fill darkening.
    pub const PRESS: f32 = 0.08;
    /// A popover or new row popping in (ease-out).
    pub const POP: f32 = 0.18;

    /// The cubic ease-out every chrome animation uses: fast start, soft
    /// landing. `t` is clamped to 0..=1.
    pub fn ease_out(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(3)
    }

    /// `target`, reached over `secs` with [`Motion::ease_out`] from wherever
    /// the value under `id` was when `target` last changed. Starts at
    /// `target` the first time it is asked; snaps while motion is reduced.
    /// Repaints until it lands. `id` must be stable across frames (and
    /// carry the viewport where windows can differ).
    pub fn ease(ctx: &egui::Context, id: egui::Id, target: f32, secs: f32) -> f32 {
        #[derive(Clone, Copy)]
        struct Eased {
            from: f32,
            to: f32,
            start: f64,
        }
        let now = ctx.input(|i| i.time);
        let secs = Self::secs(ctx, secs);
        let value = ctx.data_mut(|data| {
            let eased = data.get_temp_mut_or_insert_with(id, || Eased { from: target, to: target, start: now });
            let at = |e: &Eased| {
                if secs <= 0.0 {
                    e.to
                } else {
                    e.from + (e.to - e.from) * Self::ease_out(((now - e.start) / secs as f64) as f32)
                }
            };
            if eased.to != target {
                // Without motion the value lands at once: a later tween
                // starts from here, not from where an old one left off.
                let from = if secs <= 0.0 { target } else { at(eased) };
                *eased = Eased { from, to: target, start: now };
            }
            at(eased)
        });
        if (value - target).abs() > 0.01 {
            ctx.request_repaint();
            value
        } else {
            target
        }
    }

    /// Whether motion is reduced: the host turned egui's animations off
    /// (the system's Reduce Motion, see [`Motion::sync`]).
    pub fn reduced(ctx: &egui::Context) -> bool {
        ctx.global_style().animation_time <= 0.0
    }

    /// `secs`, or 0 while motion is reduced: an animation of that length
    /// then snaps to its end.
    pub fn secs(ctx: &egui::Context, secs: f32) -> f32 {
        if Self::reduced(ctx) {
            0.0
        } else {
            secs
        }
    }

    /// Turns egui's animations off while `reduced`, and back to `normal`
    /// seconds after. For the host, once a frame after it set the style.
    pub fn sync(ctx: &egui::Context, reduced: bool, normal: f32) {
        let want = if reduced { 0.0 } else { normal };
        if ctx.global_style().animation_time != want {
            ctx.all_styles_mut(|style| style.animation_time = want);
        }
    }
}

/// Corner radii, in points.
pub struct Radius;

impl Radius {
    /// Badges, checkboxes, inline code.
    pub const SM: f32 = 4.0;
    /// Pills, buttons, inputs, hover fills, selected rows.
    pub const CONTROL: f32 = 7.0;
    /// Nested islands and cards.
    pub const INNER: f32 = 8.0;
    /// Islands, groups, dialogs.
    pub const ISLAND: f32 = 10.0;

    /// `radius` on every corner.
    pub fn corners(radius: f32) -> CornerRadius {
        CornerRadius::same(radius as u8)
    }
}

/// Fonts the user picked in settings for the sidebar and the code editor.
/// The host sets them each frame; plugins read them. None keeps the default
/// of the role.
pub struct UserFont;

#[derive(Clone, PartialEq)]
struct SidebarOverride(Option<FontId>);

#[derive(Clone, PartialEq)]
struct EditorOverride(Option<FontId>);

impl UserFont {
    /// Sets the sidebar font; writes only when it changed.
    pub fn set_sidebar(ctx: &egui::Context, font: Option<FontId>) {
        let new = SidebarOverride(font);
        if ctx.data(|d| d.get_temp::<SidebarOverride>(egui::Id::NULL)).as_ref() != Some(&new) {
            ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, new));
        }
    }

    /// Sets the editor font; writes only when it changed.
    pub fn set_editor(ctx: &egui::Context, font: Option<FontId>) {
        let new = EditorOverride(font);
        if ctx.data(|d| d.get_temp::<EditorOverride>(egui::Id::NULL)).as_ref() != Some(&new) {
            ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, new));
        }
    }

    /// The font of sidebar rows: the user's, else the body font.
    pub fn sidebar(ctx: &egui::Context) -> FontId {
        ctx.data(|d| d.get_temp::<SidebarOverride>(egui::Id::NULL))
            .and_then(|o| o.0)
            .unwrap_or_else(|| Type::Body.font())
    }

    /// `text` in the sidebar font (see [`UserFont::sidebar`]); add a color with `.color(...)`.
    pub fn sidebar_text(ctx: &egui::Context, text: impl Into<String>) -> RichText {
        RichText::new(text).font(Self::sidebar(ctx))
    }

    /// The font of the code editor: the user's, else `default`.
    pub fn editor(ctx: &egui::Context, default: FontId) -> FontId {
        ctx.data(|d| d.get_temp::<EditorOverride>(egui::Id::NULL)).and_then(|o| o.0).unwrap_or(default)
    }
}

/// The interface size: one factor on the whole chrome. See the module docs
/// ("Interface size") for how it is applied.
pub struct Scale;

impl Scale {
    // Sixteenths, so a scaled point lands on a whole pixel often: at 2x,
    // every 8 pt is 15 px at Small and every 4 pt is 9 px at Large.
    pub const SMALL: f32 = 0.9375;
    pub const MEDIUM: f32 = 1.0;
    pub const LARGE: f32 = 1.125;

    /// The factor of `size`.
    pub const fn of(size: InterfaceSize) -> f32 {
        match size {
            InterfaceSize::Small => Self::SMALL,
            InterfaceSize::Medium => Self::MEDIUM,
            InterfaceSize::Large => Self::LARGE,
        }
    }

    /// Scales the chrome of every viewport of `ctx` to `size`, from the next
    /// pass on. Cheap to call every frame: an unchanged size does nothing.
    pub fn apply(ctx: &egui::Context, size: InterfaceSize) {
        ctx.set_zoom_factor(Self::of(size));
    }

    /// The factor `ctx` draws with this pass.
    pub fn current(ctx: &egui::Context) -> f32 {
        let zoom = ctx.zoom_factor();
        if zoom.is_finite() && zoom > 0.0 {
            zoom
        } else {
            Self::MEDIUM
        }
    }

    /// `points` of content that keeps its own size (the terminal font), in
    /// the points `ctx` lays out with this pass: on screen it stays `points`
    /// at every interface size.
    pub fn unscaled(ctx: &egui::Context, points: f32) -> f32 {
        Self::unscaled_by(points, Self::current(ctx))
    }

    /// `points` under a chrome `scale`; see [`Scale::unscaled`].
    pub fn unscaled_by(points: f32, scale: f32) -> f32 {
        points / scale
    }
}

/// egui's bundled fonts with glyphs in Lucide's private-use range.
const EGUI_ICON_FONTS: &[&str] = &["egui-icons", "emoji-icon-font", "NotoEmoji-Regular"];
/// The name the bundled Lucide font is registered under.
pub const ICON_FONT: &str = "lucide";
/// The egui family of [`Icon`]s.
pub const ICON_FAMILY: &str = "icons";
/// Lucide's icon font (ISC licence, `assets/LICENSE-lucide.txt`), packed by
/// `build.rs` and inflated on first use.
static LUCIDE: LazyLock<Arc<FontData>> =
    LazyLock::new(|| Arc::new(FontData::from_owned(unpack(include_bytes!(concat!(env!("OUT_DIR"), "/lucide.ttf.z"))))));

/// Nerd Font icons (MIT licence, `assets/LICENSE-SymbolsNerdFont.txt`), for
/// the host's monospace chain. Packed like [`LUCIDE`].
pub static NERD_SYMBOLS_FONT: LazyLock<Arc<FontData>> = LazyLock::new(|| {
    Arc::new(FontData::from_owned(unpack(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/SymbolsNerdFontMono-Regular.ttf.z"
    )))))
});

/// Inflates a zlib stream `build.rs` packed: a bundled font.
fn unpack(packed: &[u8]) -> Vec<u8> {
    miniz_oxide::inflate::decompress_to_vec_zlib(packed).expect("a build.rs packed this stream")
}

/// Registers what the style names need: the icon font and family (also as
/// the last fallback of the proportional family, so an icon inside a label
/// draws), and one family per [`Weight`]. A weight family starts with the
/// face registered under [`Weight::face_name`] when the host added one, then
/// follows the proportional family. Call it after the UI font is in place.
pub fn install_fonts(fonts: &mut FontDefinitions) {
    fonts.font_data.insert(ICON_FONT.to_owned(), LUCIDE.clone());
    fonts.families.insert(FontFamily::Name(ICON_FAMILY.into()), vec![ICON_FONT.to_owned()]);
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    // Ahead of egui's bundled icon fonts: they draw other glyphs at some of
    // Lucide's private-use code points.
    proportional.retain(|name| name != ICON_FONT);
    let at =
        proportional.iter().position(|name| EGUI_ICON_FONTS.contains(&name.as_str())).unwrap_or(proportional.len());
    proportional.insert(at, ICON_FONT.to_owned());
    let proportional = proportional.clone();
    for weight in Weight::ALL {
        let (Some(family), Some(face)) = (weight.family_name(), weight.face_name()) else { continue };
        let mut chain = Vec::new();
        if fonts.font_data.contains_key(face) {
            chain.push(face.to_owned());
        }
        chain.extend(proportional.iter().filter(|name| name.as_str() != face).cloned());
        fonts.families.insert(FontFamily::Name(family.into()), chain);
    }
}

/// A context with egui's default fonts plus [`install_fonts`]: for tests
/// and tools that draw plugin UI without the host.
pub fn context() -> egui::Context {
    let ctx = egui::Context::default();
    let mut fonts = FontDefinitions::default();
    install_fonts(&mut fonts);
    ctx.set_fonts(fonts);
    ctx
}

#[cfg(test)]
mod tests;
