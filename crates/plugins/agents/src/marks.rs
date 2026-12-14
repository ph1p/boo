//! The mark of each coding agent, painted from shapes so it needs no image
//! assets: a list row shows which harness runs at a glance. An agent Boo
//! does not know gets the robot head.

use std::f32::consts::{FRAC_PI_2, TAU};

use boo_core::agents::AgentKind;
use boo_plugin::egui::{self, vec2, Color32, Painter, Pos2, Shape, Stroke, Vec2};
use boo_plugin::style::{paint_icon, Icon};
use boo_plugin::Theme;

/// Claude's coral.
const CLAUDE: Color32 = Color32::from_rgb(0xD9, 0x77, 0x57);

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
    let r = size / 2.0;
    match kind_of(agent) {
        Some(AgentKind::ClaudeCode) => claude(painter, center, r, fade(CLAUDE)),
        Some(AgentKind::Codex) => codex(painter, center, r, ink),
        Some(AgentKind::OpenCode) => opencode(painter, center, r, ink),
        Some(AgentKind::Copilot) => copilot(painter, center, r, ink),
        Some(AgentKind::Pi) => pi(painter, center, size, ink),
        Some(AgentKind::Hermes) => {
            paint_icon(painter, center, Icon::Sparkles, size, fade(theme.yellow));
        }
        Some(AgentKind::Custom) | None => {
            paint_icon(painter, center, Icon::Bot, size, fallback);
        }
    }
}

/// The unit vector at `angle`, 0 pointing up and turning clockwise.
fn dir(angle: f32) -> Vec2 {
    let a = angle - FRAC_PI_2;
    vec2(a.cos(), a.sin())
}

/// A segment with round ends.
fn capsule(painter: &Painter, from: Pos2, to: Pos2, width: f32, color: Color32) {
    painter.line_segment([from, to], Stroke::new(width, color));
    painter.circle_filled(from, width / 2.0, color);
    painter.circle_filled(to, width / 2.0, color);
}

/// A burst of uneven rays, as in Claude's spark.
fn claude(painter: &Painter, center: Pos2, r: f32, color: Color32) {
    const RAYS: [f32; 12] = [1.0, 0.8, 0.94, 0.74, 1.0, 0.84, 0.9, 0.76, 0.98, 0.8, 0.92, 0.78];
    let width = r * 0.2;
    for (i, reach) in RAYS.iter().enumerate() {
        let d = dir(TAU * i as f32 / RAYS.len() as f32 + 0.08);
        capsule(painter, center + d * r * 0.12, center + d * (r - width / 2.0) * *reach, width, color);
    }
}

/// A hexagon with a spoke in from each corner, after the Codex knot.
fn codex(painter: &Painter, center: Pos2, r: f32, color: Color32) {
    let width = r * 0.2;
    let corner = |i: usize| center + dir(TAU * i as f32 / 6.0) * (r - width / 2.0) * 0.92;
    for i in 0..6 {
        capsule(painter, corner(i), corner(i + 1), width, color);
        let spoke = center + dir(TAU * (i as f32 + 0.5) / 6.0) * r * 0.18;
        capsule(painter, corner(i), spoke, width * 0.8, color);
    }
}

/// A square block with its lower half filled, after OpenCode's mark.
fn opencode(painter: &Painter, center: Pos2, r: f32, color: Color32) {
    let width = r * 0.22;
    let outer = egui::Rect::from_center_size(center, Vec2::splat(r * 1.7));
    painter.rect_stroke(outer, r * 0.18, Stroke::new(width, color), egui::StrokeKind::Inside);
    let inner = egui::Rect::from_min_max(
        egui::pos2(outer.left() + width * 1.8, center.y),
        egui::pos2(outer.right() - width * 1.8, outer.bottom() - width * 1.8),
    );
    painter.rect_filled(inner, 0.0, color);
}

/// Goggles over a face, after the Copilot pilot.
fn copilot(painter: &Painter, center: Pos2, r: f32, color: Color32) {
    let width = r * 0.16;
    let stroke = Stroke::new(width, color);
    let face = egui::Rect::from_min_max(
        egui::pos2(center.x - r * 0.88, center.y - r * 0.05),
        egui::pos2(center.x + r * 0.88, center.y + r * 0.85),
    );
    painter.rect_stroke(face, r * 0.35, stroke, egui::StrokeKind::Inside);
    for side in [-1.0, 1.0] {
        let eye = egui::pos2(center.x + side * r * 0.4, center.y - r * 0.38);
        painter.circle_stroke(eye, r * 0.36, stroke);
        let pupil = egui::Rect::from_center_size(
            egui::pos2(center.x + side * r * 0.3, center.y + r * 0.4),
            vec2(width, r * 0.32),
        );
        painter.rect_filled(pupil, width / 2.0, color);
    }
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
    fn inbox_names_find_their_agent() {
        assert_eq!(kind_of("claude"), Some(AgentKind::ClaudeCode));
        assert_eq!(kind_of("Codex"), Some(AgentKind::Codex));
        assert_eq!(kind_of("github-copilot"), Some(AgentKind::Copilot));
        assert_eq!(kind_of("pi"), Some(AgentKind::Pi));
        assert_eq!(kind_of("agent"), None);
    }
}
