//! Labels the chrome can draw. Names come from users and shells, and may hold
//! emoji the bundled fonts lack; egui draws those as a striped box. A part
//! passes its label through [`drawable`] before it paints it.

use std::borrow::Cow;

use boo_plugin::icons::display_text;
use eframe::egui::{Context, FontId, Galley};

/// Cap height as a share of the font size (SF Pro and Inter sit near 0.7).
const CAP_RATIO: f32 = 0.7;

/// Top y to paint `galley` at so its cap band centres on `mid_y`, as Swift
/// Boo centres titles: the line box carries descender room, so centring it
/// sets the letters low.
pub fn cap_top(galley: &Galley, size: f32, mid_y: f32) -> f32 {
    let baseline = galley
        .rows
        .first()
        .and_then(|row| row.row.glyphs.first().map(|glyph| row.pos.y + glyph.pos.y))
        .unwrap_or(galley.size().y * 0.8);
    (mid_y + size * CAP_RATIO / 2.0 - baseline).round()
}

/// `text` without invisible selectors and without characters `font` has no
/// glyph for. Leading spaces left behind by a dropped emoji go too.
pub fn drawable<'a>(ctx: &Context, font: &FontId, text: &'a str) -> Cow<'a, str> {
    let text = display_text(text);
    if ctx.fonts_mut(|fonts| fonts.has_glyphs(font, &text)) {
        return text;
    }
    let kept: String =
        ctx.fonts_mut(|fonts| text.chars().filter(|c| c.is_whitespace() || fonts.has_glyph(font, *c)).collect());
    Cow::Owned(kept.trim_start().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_characters_without_a_glyph() {
        let ctx = boo_plugin::style::context();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let font = boo_plugin::style::Type::Body.font();
            assert_eq!(drawable(ui.ctx(), &font, "plain"), "plain");
            assert_eq!(drawable(ui.ctx(), &font, "\u{10FFFD} tw"), "tw");
        });
        output.textures_delta.clear();
    }
}
