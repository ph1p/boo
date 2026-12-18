//! Labels the chrome can draw. Names come from users and shells, and may hold
//! emoji the bundled fonts lack; egui draws those as a striped box. A part
//! passes its label through [`drawable`] before it paints it.

use std::borrow::Cow;
use std::sync::Arc;

use boo_plugin::icons::display_text;
use eframe::egui::{Context, FontId, Galley, Painter};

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

/// Where to draw `galley`, set in a `size` type, so it sits on the
/// baseline of text in an `anchor` type cap-centred on `mid_y`: a
/// smaller label beside a name, sharing its baseline.
pub fn baseline_top(galley: &Galley, size: f32, anchor: f32, mid_y: f32) -> f32 {
    cap_top(galley, size, mid_y + (anchor - size) * CAP_RATIO / 2.0)
}

/// `galley` cut to `room` points with a trailing ellipsis, when it is wider.
pub fn fit(painter: &Painter, galley: Arc<Galley>, room: f32) -> Arc<Galley> {
    if galley.size().x <= room + 0.5 {
        return galley;
    }
    let mut job = (*galley.job).clone();
    job.wrap = eframe::egui::text::TextWrapping::truncate_at_width(room.max(0.0));
    painter.layout_job(job)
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
