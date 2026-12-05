//! Fades the ends of a scrolled strip to nothing, as an `NSScrollView` with a
//! gradient mask does in Swift: whatever the strip painted turns into
//! triangles whose colors drop to transparent across the faded band.
//!
//! egui has no masks, so [`EdgeFade::apply`] post-processes the shapes the
//! strip added to its layer: it tessellates them, cuts every triangle at the
//! fade's breakpoints (inside each piece the fade is linear in x, so per-vertex
//! alpha is exact) and drops the pieces that end up fully transparent.

use eframe::egui::{self, epaint, Color32, LayerId, Pos2, Shape};
use egui::layers::ShapeIdx;
use epaint::{Mesh, Tessellator, Vertex};

/// A horizontal fade: each enabled end goes from transparent at its edge to
/// opaque `width` points inside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeFade {
    pub left: f32,
    pub right: f32,
    pub width: f32,
    pub fade_left: bool,
    pub fade_right: bool,
}

impl EdgeFade {
    /// How opaque the fade leaves a point at `x`: 0 outside the faded ends,
    /// 1 in the middle.
    pub fn alpha(&self, x: f32) -> f32 {
        let width = self.width.max(f32::EPSILON);
        let mut alpha: f32 = 1.0;
        if self.fade_left {
            alpha = alpha.min((x - self.left) / width);
        }
        if self.fade_right {
            alpha = alpha.min((self.right - x) / width);
        }
        alpha.clamp(0.0, 1.0)
    }

    /// Where the fade bends, left to right: inside each span between two of
    /// them it is linear.
    fn breakpoints(&self) -> Vec<f32> {
        let mut at = Vec::with_capacity(4);
        if self.fade_left {
            at.extend([self.left, self.left + self.width]);
        }
        if self.fade_right {
            at.extend([self.right - self.width, self.right]);
        }
        at.sort_by(f32::total_cmp);
        at
    }

    /// The next free shape index on `layer`: pass it to [`Self::apply`]
    /// after painting the strip.
    pub fn mark(ctx: &egui::Context, layer: LayerId) -> ShapeIdx {
        ctx.graphics_mut(|g| g.entry(layer).next_idx())
    }

    /// Fades every shape painted on `layer` since `from`.
    pub fn apply(&self, ctx: &egui::Context, layer: LayerId, from: ShapeIdx) {
        if !self.fade_left && !self.fade_right {
            return;
        }
        let ppp = ctx.pixels_per_point();
        let options = ctx.tessellation_options(|o| *o);
        let font_size = ctx.fonts(|f| f.font_image_resolution());
        let mut tessellator = Tessellator::new(ppp, options, font_size, Vec::new());
        ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            for i in from.0..list.next_idx().0 {
                list.mutate_shape(ShapeIdx(i), |clipped| {
                    tessellator.set_clip_rect(clipped.clip_rect);
                    let shape = std::mem::replace(&mut clipped.shape, Shape::Noop);
                    clipped.shape = self.fade_shape(shape, &mut tessellator);
                });
            }
        });
    }

    fn fade_shape(&self, shape: Shape, tessellator: &mut Tessellator) -> Shape {
        let bounds = shape.visual_bounding_rect();
        if !bounds.is_positive() && !matches!(shape, Shape::Vec(_)) {
            return shape;
        }
        if self.solid(bounds) && !matches!(shape, Shape::Vec(_)) {
            let alpha = self.alpha(bounds.center().x);
            if alpha >= 1.0 {
                return shape;
            }
            if alpha <= 0.0 {
                return Shape::Noop;
            }
        }
        match shape {
            Shape::Vec(shapes) => Shape::Vec(shapes.into_iter().map(|s| self.fade_shape(s, tessellator)).collect()),
            Shape::Noop | Shape::Callback(_) => shape,
            Shape::Mesh(mesh) => Shape::mesh(self.fade_mesh(&mesh)),
            shape => {
                let mut mesh = Mesh::default();
                tessellator.tessellate_shape(shape, &mut mesh);
                Shape::mesh(self.fade_mesh(&mesh))
            }
        }
    }

    /// Whether no breakpoint falls inside `bounds`, so one alpha covers it.
    fn solid(&self, bounds: egui::Rect) -> bool {
        self.breakpoints().iter().all(|x| *x <= bounds.left() || *x >= bounds.right())
    }

    /// `mesh` with its colors faded, cut at the breakpoints.
    pub fn fade_mesh(&self, mesh: &Mesh) -> Mesh {
        let cuts = self.breakpoints();
        let mut out = Mesh::with_texture(mesh.texture_id);
        for tri in mesh.indices.as_chunks::<3>().0 {
            let corners = tri.map(|i| mesh.vertices[i as usize]);
            let (lo, hi) = corners
                .iter()
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| (lo.min(v.pos.x), hi.max(v.pos.x)));
            let mut edges = vec![f32::NEG_INFINITY];
            edges.extend(cuts.iter().copied().filter(|x| *x > lo && *x < hi));
            edges.push(f32::INFINITY);
            for band in edges.windows(2) {
                let piece = clip_band(&corners, band[0], band[1]);
                if piece.len() < 3 {
                    continue;
                }
                let faded: Vec<Vertex> =
                    piece.iter().map(|v| Vertex { color: v.color.gamma_multiply(self.alpha(v.pos.x)), ..*v }).collect();
                if faded.iter().all(|v| v.color == Color32::TRANSPARENT) {
                    continue;
                }
                let base = out.vertices.len() as u32;
                out.vertices.extend(faded.iter().copied());
                for k in 1..faded.len() as u32 - 1 {
                    out.indices.extend([base, base + k, base + k + 1]);
                }
            }
        }
        out
    }
}

/// The part of convex polygon `poly` with `lo <= x <= hi`.
fn clip_band(poly: &[Vertex], lo: f32, hi: f32) -> Vec<Vertex> {
    let left = clip_half(poly, |v| v.pos.x - lo);
    clip_half(&left, |v| hi - v.pos.x)
}

/// Sutherland-Hodgman against one half plane: keeps `side(v) >= 0`.
fn clip_half(poly: &[Vertex], side: impl Fn(&Vertex) -> f32) -> Vec<Vertex> {
    if poly.iter().all(|v| side(v) >= 0.0) {
        return poly.to_vec();
    }
    let mut out = Vec::with_capacity(poly.len() + 2);
    for (i, a) in poly.iter().enumerate() {
        let b = &poly[(i + 1) % poly.len()];
        let (sa, sb) = (side(a), side(b));
        if sa >= 0.0 {
            out.push(*a);
        }
        if (sa >= 0.0) != (sb >= 0.0) {
            out.push(lerp(a, b, sa / (sa - sb)));
        }
    }
    out
}

fn lerp(a: &Vertex, b: &Vertex, t: f32) -> Vertex {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    let (ca, cb) = (a.color.to_array(), b.color.to_array());
    Vertex {
        pos: Pos2::new(a.pos.x + (b.pos.x - a.pos.x) * t, a.pos.y + (b.pos.y - a.pos.y) * t),
        uv: Pos2::new(a.uv.x + (b.uv.x - a.uv.x) * t, a.uv.y + (b.uv.y - a.uv.y) * t),
        color: Color32::from_rgba_premultiplied(
            mix(ca[0], cb[0]),
            mix(ca[1], cb[1]),
            mix(ca[2], cb[2]),
            mix(ca[3], cb[3]),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Rect};

    fn fade(left: bool, right: bool) -> EdgeFade {
        EdgeFade { left: 0.0, right: 100.0, width: 20.0, fade_left: left, fade_right: right }
    }

    fn square(x0: f32, x1: f32) -> Mesh {
        let mut mesh = Mesh::default();
        mesh.add_colored_rect(Rect::from_min_max(pos2(x0, 0.0), pos2(x1, 10.0)), Color32::WHITE);
        mesh
    }

    fn area(mesh: &Mesh) -> f32 {
        mesh.indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| mesh.vertices[i as usize].pos);
                ((b - a).x * (c - a).y - (b - a).y * (c - a).x).abs() / 2.0
            })
            .sum()
    }

    #[test]
    fn alpha_ramps_at_enabled_ends_only() {
        let both = fade(true, true);
        assert_eq!(both.alpha(-5.0), 0.0);
        assert_eq!(both.alpha(10.0), 0.5);
        assert_eq!(both.alpha(50.0), 1.0);
        assert_eq!(both.alpha(90.0), 0.5);
        assert_eq!(both.alpha(105.0), 0.0);
        assert_eq!(fade(false, true).alpha(-5.0), 1.0);
        assert_eq!(fade(true, false).alpha(105.0), 1.0);
    }

    #[test]
    fn the_middle_is_left_alone() {
        let mesh = square(30.0, 70.0);
        let out = fade(true, true).fade_mesh(&mesh);
        assert_eq!(area(&out), area(&mesh));
        assert!(out.vertices.iter().all(|v| v.color == Color32::WHITE));
    }

    #[test]
    fn a_shape_across_an_edge_is_cut_and_faded() {
        let out = fade(false, true).fade_mesh(&square(60.0, 120.0));
        // The part past the right edge is gone; the rest keeps its area.
        assert!((area(&out) - 40.0 * 10.0).abs() < 0.01, "{}", area(&out));
        assert!(out.vertices.iter().all(|v| v.pos.x <= 100.0));
        for v in &out.vertices {
            let expected = (255.0 * fade(false, true).alpha(v.pos.x)).round();
            assert!((v.color.a() as f32 - expected).abs() <= 1.0, "{v:?}");
        }
        assert!(out.vertices.iter().any(|v| v.pos.x == 80.0), "cut at the ramp's start");
    }

    #[test]
    fn a_shape_beyond_the_edge_disappears() {
        let out = fade(true, false).fade_mesh(&square(-40.0, -10.0));
        assert!(out.indices.is_empty());
    }

    #[test]
    fn apply_fades_only_shapes_after_the_mark() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let painter = ui.painter().clone();
            painter.rect_filled(Rect::from_min_size(pos2(90.0, 0.0), vec2(20.0, 10.0)), 0.0, Color32::RED);
            let from = EdgeFade::mark(ui.ctx(), painter.layer_id());
            painter.rect_filled(Rect::from_min_size(pos2(90.0, 0.0), vec2(20.0, 10.0)), 0.0, Color32::RED);
            fade(false, true).apply(ui.ctx(), painter.layer_id(), from);
            ui.ctx().graphics(|g| {
                let shapes: Vec<_> = g.get(painter.layer_id()).unwrap().all_entries().cloned().collect();
                assert!(matches!(shapes[from.0 - 1].shape, Shape::Rect(_)));
                assert!(matches!(shapes[from.0].shape, Shape::Mesh(_)));
            });
        });
        output.textures_delta.clear();
    }
}
