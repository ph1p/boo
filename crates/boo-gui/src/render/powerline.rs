//! Powerline separators (U+E0B0–U+E0BF) drawn as shapes that fill the cell,
//! as Ghostty does. A font glyph sizes to the em box, so it leaves a gap
//! above and below in a taller cell; statuslines show it as a seam.

use egui::epaint::{PathShape, PathStroke};
use egui::{pos2, Color32, Pos2, Rect, Shape, Stroke};

/// Whether `c` is drawn by [`shapes`] in place of a glyph.
pub fn is_sprite(c: char) -> bool {
    ('\u{E0B0}'..='\u{E0BF}').contains(&c)
}

/// Segments per quarter circle of the rounded separators.
const ARC_STEPS: usize = 8;

/// The shapes for powerline character `c` filling `cell`, or none when `c`
/// is not one. `line` is the stroke width of the thin variants.
pub fn shapes(c: char, cell: Rect, color: Color32, line: f32) -> Vec<Shape> {
    let (l, r, t, b) = (cell.left(), cell.right(), cell.top(), cell.bottom());
    let mid = cell.center().y;
    let fill = |points: Vec<Pos2>| vec![Shape::convex_polygon(points, color, Stroke::NONE)];
    let stroke = |points: Vec<Pos2>| {
        vec![Shape::Path(PathShape {
            points,
            closed: false,
            fill: Color32::TRANSPARENT,
            stroke: PathStroke::new(line, color),
        })]
    };
    match c {
        '\u{E0B0}' => fill(vec![pos2(l, t), pos2(r, mid), pos2(l, b)]),
        '\u{E0B1}' => stroke(vec![pos2(l, t), pos2(r, mid), pos2(l, b)]),
        '\u{E0B2}' => fill(vec![pos2(r, t), pos2(r, b), pos2(l, mid)]),
        '\u{E0B3}' => stroke(vec![pos2(r, t), pos2(l, mid), pos2(r, b)]),
        '\u{E0B4}' => fill(half_round(cell, false)),
        '\u{E0B5}' => stroke(half_round(cell, false)),
        '\u{E0B6}' => fill(half_round(cell, true)),
        '\u{E0B7}' => stroke(half_round(cell, true)),
        '\u{E0B8}' => fill(vec![pos2(l, t), pos2(r, b), pos2(l, b)]),
        '\u{E0B9}' | '\u{E0BF}' => stroke(vec![pos2(l, t), pos2(r, b)]),
        '\u{E0BA}' => fill(vec![pos2(r, t), pos2(r, b), pos2(l, b)]),
        '\u{E0BB}' | '\u{E0BD}' => stroke(vec![pos2(r, t), pos2(l, b)]),
        '\u{E0BC}' => fill(vec![pos2(l, t), pos2(r, t), pos2(l, b)]),
        '\u{E0BE}' => fill(vec![pos2(l, t), pos2(r, t), pos2(r, b)]),
        _ => Vec::new(),
    }
}

/// A half disc bulging right from the cell's left edge (or left from its
/// right edge when `mirrored`), radius capped by the cell width: two quarter
/// circles joined by a straight edge in a tall cell.
fn half_round(cell: Rect, mirrored: bool) -> Vec<Pos2> {
    let radius = cell.width().min(cell.height() / 2.0);
    let (edge, dir) = if mirrored { (cell.right(), -1.0) } else { (cell.left(), 1.0) };
    let top = cell.top() + radius;
    let bottom = cell.bottom() - radius;
    let mut points = Vec::with_capacity(2 * ARC_STEPS + 2);
    for i in 0..=ARC_STEPS {
        let a = std::f32::consts::FRAC_PI_2 * i as f32 / ARC_STEPS as f32;
        points.push(pos2(edge + dir * radius * a.sin(), top - radius * a.cos()));
    }
    for i in 0..=ARC_STEPS {
        let a = std::f32::consts::FRAC_PI_2 * i as f32 / ARC_STEPS as f32;
        points.push(pos2(edge + dir * radius * a.cos(), bottom + radius * a.sin()));
    }
    if mirrored {
        points.reverse();
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

    fn cell() -> Rect {
        Rect::from_min_size(pos2(10.0, 20.0), vec2(8.0, 18.0))
    }

    #[test]
    fn only_the_powerline_block_is_drawn() {
        assert!(is_sprite('\u{E0B0}') && is_sprite('\u{E0BF}'));
        assert!(!is_sprite('\u{E0A0}') && !is_sprite('\u{E0C0}') && !is_sprite('a'));
        for c in '\u{E0B0}'..='\u{E0BF}' {
            assert!(!shapes(c, cell(), Color32::WHITE, 1.0).is_empty(), "{c:?}");
        }
    }

    #[test]
    fn solid_arrow_spans_the_full_cell_height() {
        let rect = shapes('\u{E0B0}', cell(), Color32::WHITE, 1.0)[0].visual_bounding_rect();
        assert_eq!((rect.top(), rect.bottom(), rect.left(), rect.right()), (20.0, 38.0, 10.0, 18.0));
    }

    #[test]
    fn half_round_stays_in_the_cell_and_touches_both_edges() {
        for mirrored in [false, true] {
            let points = half_round(cell(), mirrored);
            let bounds = Rect::from_points(&points);
            assert!(cell().expand(1e-3).contains_rect(bounds), "{bounds:?}");
            assert_eq!((bounds.top(), bounds.bottom()), (20.0, 38.0));
            assert!((bounds.width() - 8.0).abs() < 1e-3);
        }
    }
}
