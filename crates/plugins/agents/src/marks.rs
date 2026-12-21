//! The mark of each coding agent: a list row shows which harness runs at a
//! glance. Claude, Codex, OpenCode and Copilot draw their logos from SVG;
//! Pi gets its letter. An agent Boo does not know gets the robot head.

use boo_core::agents::AgentKind;
use boo_plugin::egui::emath::GuiRounding as _;
use boo_plugin::egui::{self, vec2, Color32, Painter, Pos2, Shape, Vec2};
use boo_plugin::style::{paint_icon, Icon};
use boo_plugin::Theme;

/// The agent behind an inbox `agent` name (`claude`, `codex`, ...), if Boo
/// knows it.
pub fn kind_of(agent: &str) -> Option<AgentKind> {
    // The same match the row's name went through.
    let agent = agent.trim();
    AgentKind::infer(agent, Some(agent))
}

/// Paints the mark of `agent` in a `size` square around `center`. `fallback`
/// colors the robot head of an unknown agent; `faded` dims any mark, for an
/// agent that is done.
pub fn paint(painter: &Painter, theme: &Theme, center: Pos2, size: f32, agent: &str, fallback: Color32, faded: bool) {
    let fade = |color: Color32| if faded { color.gamma_multiply(0.55) } else { color };
    let ink = fade(theme.foreground);
    match kind_of(agent) {
        Some(AgentKind::ClaudeCode) => logo(painter, center, size, Logo::Claude, fade(Color32::WHITE)),
        Some(AgentKind::Codex) => logo(painter, center, size, Logo::Codex, fade(Color32::WHITE)),
        Some(AgentKind::OpenCode) => logo(painter, center, size, Logo::OpenCode, ink),
        Some(AgentKind::Copilot) => logo(painter, center, size, Logo::Copilot, ink),
        Some(AgentKind::Pi) => pi(painter, center, size, ink),
        Some(AgentKind::Hermes) => {
            paint_icon(painter, center, Icon::Sparkles, size, fade(theme.yellow));
        }
        Some(AgentKind::Custom) | None => {
            paint_icon(painter, center, Icon::Bot, size, fallback);
        }
    }
}

/// An agent logo drawn from SVG. Claude and Codex keep their colours;
/// OpenCode and Copilot are white, so the tint gives them the theme's ink.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Logo {
    Claude,
    Codex,
    OpenCode,
    Copilot,
}

impl Logo {
    #[cfg(test)]
    const ALL: [Logo; 4] = [Logo::Claude, Logo::Codex, Logo::OpenCode, Logo::Copilot];

    fn svg(self) -> &'static str {
        match self {
            Logo::Claude => include_str!("../assets/claude.svg"),
            Logo::Codex => include_str!("../assets/codex.svg"),
            Logo::OpenCode => include_str!("../assets/opencode.svg"),
            Logo::Copilot => include_str!("../assets/copilot.svg"),
        }
    }

    /// How much of the square the logo fills. OpenCode's solid frame looks
    /// larger than the others at the same size.
    fn fill(self) -> f32 {
        match self {
            Logo::OpenCode => 0.88,
            Logo::Claude | Logo::Codex | Logo::Copilot => 1.0,
        }
    }
}

/// Paints `logo` in a `size` square around `center`, multiplied by `tint`.
/// Each logo is rasterized once per pixel size and kept in the context. It
/// sits on whole pixels, so it stays sharp.
fn logo(painter: &Painter, center: Pos2, size: f32, logo: Logo, tint: Color32) {
    let ctx = painter.ctx();
    let scale = ctx.pixels_per_point();
    let px = (size * scale).round().max(1.0) as u32;
    let id = egui::Id::unique(("boo.agents.logo", logo, px));
    let texture = ctx.data(|data| data.get_temp::<Option<egui::TextureHandle>>(id)).unwrap_or_else(|| {
        let texture = rasterize(logo, px)
            .map(|image| ctx.load_texture(format!("agent-logo-{logo:?}-{px}"), image, egui::TextureOptions::LINEAR));
        ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    });
    let Some(texture) = texture else { return };
    let side = Vec2::splat(px as f32 / scale);
    let rect = egui::Rect::from_min_size((center - side / 2.0).round_to_pixels(scale), side);
    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    painter.image(texture.id(), rect, uv, tint);
}

/// `logo` fitted and centered in a `px` square.
fn rasterize(logo: Logo, px: u32) -> Option<egui::ColorImage> {
    use resvg::{tiny_skia, usvg};
    let tree =
        usvg::Tree::from_data(logo.svg().as_bytes(), &usvg::Options::default(), &usvg::Resolvers::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(px, px)?;
    let (width, height) = (tree.size().width(), tree.size().height());
    let scale = px as f32 * logo.fill() / width.max(height);
    let offset = |extent: f32| (px as f32 - extent * scale) / 2.0;
    let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(offset(width), offset(height));
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(egui::ColorImage::from_rgba_premultiplied([px as usize, px as usize], pixmap.data()))
}

/// The letter pi.
fn pi(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    let font = egui::FontId::proportional(size * 1.15);
    let galley = painter.layout_no_wrap("\u{3c0}".to_string(), font, color);
    let at = center - galley.size() / 2.0 - vec2(0.0, size * 0.06);
    painter.add(Shape::galley(at, galley, color));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logos_rasterize() {
        for logo in Logo::ALL {
            let image = rasterize(logo, 32).expect("logo renders");
            assert!(image.pixels().iter().any(|pixel| pixel.a() > 0), "{logo:?} is blank");
            assert_eq!(image.pixels()[0].a(), 0, "{logo:?} has no tile behind it");
        }
    }

    #[test]
    fn inbox_names_find_their_agent() {
        assert_eq!(kind_of("claude"), Some(AgentKind::ClaudeCode));
        assert_eq!(kind_of("Codex"), Some(AgentKind::Codex));
        assert_eq!(kind_of("github-copilot"), Some(AgentKind::Copilot));
        assert_eq!(kind_of("pi"), Some(AgentKind::Pi));
        assert_eq!(kind_of("agent"), None);
    }
}
