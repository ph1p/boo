use super::*;

/// `text` laid out in one line of `kind`, cut short at `max`.
pub(super) fn line(
    painter: &egui::Painter,
    ctx: &egui::Context,
    text: &str,
    kind: Type,
    color: Color32,
    max: f32,
) -> Arc<Galley> {
    let font = kind.font();
    let mut job = egui::text::LayoutJob::simple_singleline(drawable(ctx, &font, text).into_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max.max(0.0));
    painter.layout_job(job)
}

/// The room for a name `width` wide: more while it is `edited`, for the
/// cursor and for an emptied name.
pub(super) fn name_room(width: f32, edited: bool) -> f32 {
    if edited {
        (width + CURSOR).max(RENAME_MIN)
    } else {
        width
    }
}

/// A shortcut chip's width for its label.
pub(super) fn kbd_width(label: &Galley) -> f32 {
    (label.size().x + 2.0 * KBD_PAD).max(KBD_HEIGHT).ceil()
}

/// Paints a shortcut chip with `label`, its left edge at `left`.
pub(super) fn paint_kbd(painter: &egui::Painter, left: f32, mid: f32, label: Arc<Galley>, tokens: &Tokens) {
    let rect = Rect::from_min_size(pos2(left, mid - KBD_HEIGHT / 2.0), vec2(kbd_width(&label), KBD_HEIGHT));
    painter.rect_stroke(rect, Radius::SM, Stroke::new(Size::HAIRLINE, tokens.border), StrokeKind::Inside);
    let at = pos2(rect.center().x - label.size().x / 2.0, cap_top(&label, Type::Caption.size(), mid));
    painter.galley(at, label, tokens.text_muted);
}

/// `rect` moved by how far the pointer has travelled since the press.
pub(super) fn follow(ctx: &egui::Context, rect: Rect) -> Rect {
    let press = ctx.input(|i| i.pointer.press_origin());
    match (press, ctx.pointer_interact_pos()) {
        (Some(press), Some(pointer)) => rect.translate(pointer - press),
        _ => rect,
    }
}

/// A pill's width around a name `name` wide, with `extra` beside it.
pub(super) fn pill_width(name: f32, extra: f32) -> f32 {
    (PAD_LEFT + GLYPH + GLYPH_GAP + name + extra + PAD_RIGHT).ceil()
}

/// A tray's wash and hairline: its group colour, or a neutral grey for an
/// uncoloured group, a step stronger than any loose pill's fill. Translucent
/// materials wash out fills, so they get the bar's boost.
fn tray_colors(frame: &Frame, g: usize) -> (Color32, Color32) {
    let tokens = frame.cx.tokens;
    let boost = if tokens.material.island_alpha() < 1.0 { PILL_FILL_BOOST as f32 } else { 1.0 };
    let (base, fill, edge) = match group_tint(&frame.groups[g]) {
        // A faint edge: the wash already sets the tray apart, and a strong
        // ring makes the strip read as a row of boxes.
        Some(tint) => (tint, 0.1, 0.22),
        None => (tokens.text_muted, 0.06, 0.12),
    };
    (base.gamma_multiply(fill * boost), base.gamma_multiply(edge))
}

/// Paints the shape that marks where a drag lands: the dragged pill or
/// tray, faint, sliding to the room the strip makes for it.
pub(super) fn paint_fill(frame: &Frame, gap: &Gap) {
    let ctx = &frame.ctx;
    // A fill with no rest place in the strip (out of a popover, from
    // another window) grows with the room its neighbours make, so it never
    // covers one still sliding aside. Eased every frame, so it closes too.
    let line = gap.slide.open.map_or(f32::NEG_INFINITY, |(line, _)| line);
    let room = (gap.slide.shift(ctx, "boo.workspace_row.fill_room", line) - GAP).max(0.0);
    let Some(fill) = &gap.fill else { return };
    let tokens = frame.cx.tokens;
    let id = egui::Id::unique(("boo.workspace_row.fill", fill.key));
    // Eased like every other slide in the strip; a linear one stops dead.
    let id = id.with(ctx.viewport_id());
    let left = Motion::ease(ctx, id, fill.left, SLIDE_SECS);
    let height = if matches!(fill.what, Filler::Tray(_)) { TRAY_HEIGHT } else { HEIGHT };
    let full = Rect::from_min_size(pos2(left, frame.mid - height / 2.0), vec2(fill.width, height));
    let grown = if fill.lifted.is_none() { (room / fill.width.max(1.0)).min(1.0) } else { 1.0 };
    if grown <= 0.0 {
        return;
    }
    let rect = Rect::from_min_size(full.min, vec2(fill.width * grown, height));
    let mut ink = frame.painter.with_clip_rect(rect.intersect(frame.clip));
    ink.multiply_opacity(FILL_INK * grown);
    match &fill.what {
        Filler::Tray(g) => {
            let (fill, edge) = tray_colors(frame, *g);
            frame.painter.rect_filled(rect, TRAY_RADIUS, fill.gamma_multiply(FILL_INK));
            frame.painter.rect_stroke(rect, TRAY_RADIUS, Stroke::new(Size::HAIRLINE, edge), StrokeKind::Inside);
        }
        Filler::Pill(index, chip) => {
            frame.painter.rect_filled(rect, Radius::CONTROL, tokens.hover);
            frame.paint_pill(&ink, full, *index, *chip, 0.0, 0.0);
        }
        Filler::Incoming(name) => {
            frame.painter.rect_filled(rect, Radius::CONTROL, tokens.hover);
            let name = name.clone();
            let at = pos2(full.left() + PAD_LEFT + GLYPH + GLYPH_GAP, cap_top(&name, Type::Control.size(), frame.mid));
            ink.galley(at, name, tokens.text);
        }
    }
}

impl Frame<'_> {
    /// Whether group `g` holds the active workspace.
    pub(super) fn holds_active(&self, g: usize) -> bool {
        self.active.is_some_and(|a| self.group_of.get(a).copied().flatten() == Some(g))
    }

    /// A pill's width: padding, glyph, name and, when `chip`, the active
    /// one's branch.
    pub(super) fn pill_width(&self, index: usize, chip: bool) -> f32 {
        let branch = match (&self.branch, chip && self.active == Some(index)) {
            (Some(branch), true) => BRANCH_GAP + BRANCH_ICON + BRANCH_ICON_GAP + branch.size().x,
            _ => 0.0,
        };
        pill_width(self.name_width(index), branch)
    }

    /// The room for a pill's name: the name, or the typed text and the
    /// cursor while it is edited.
    fn name_width(&self, index: usize) -> f32 {
        name_room(self.names[index].size().x, self.renaming == Some(index))
    }

    /// The ink of a pill's name.
    pub(super) fn name_ink(&self, index: usize, hover: f32) -> Color32 {
        let tokens = self.cx.tokens;
        if self.active == Some(index) {
            tokens.tab_active_text
        } else {
            tokens.text_muted.lerp_to_gamma(tokens.text, hover)
        }
    }

    /// Where a pill's name sits in `rect`: the label's box, which the
    /// rename field takes so the text stays in place.
    pub(super) fn name_rect(&self, rect: Rect, index: usize) -> Rect {
        let name = &self.names[index];
        let left = rect.left() + PAD_LEFT + GLYPH + GLYPH_GAP;
        let top = cap_top(name, Type::Control.size(), rect.center().y);
        Rect::from_min_size(pos2(left, top), vec2(self.name_width(index), name.size().y))
    }

    /// Paints the glyph of workspace `index` centred at `center`: its
    /// status, or a pin for an idle pinned one.
    pub(super) fn glyph(&self, painter: &egui::Painter, index: usize, center: egui::Pos2) {
        let ws = &self.cx.model.workspaces[index];
        let status = self.statuses[index];
        let color = ws.color.map(rgb);
        if ws.pinned && status == Status::Idle {
            paint_icon(painter, center, Icon::Pin, IconSize::INLINE, color.unwrap_or(self.cx.tokens.text_muted));
        } else if status == Status::Idle {
            // A solid dot, as the sidebar list draws it: a hollow ring reads
            // as an empty radio or a stalled spinner.
            painter.circle_filled(center, Size::DOT / 2.0, color.unwrap_or(self.cx.tokens.neutral));
        } else {
            let id = egui::Id::unique(("boo.workspace_status", ws.id));
            agent_status::paint(&self.ctx, painter, id, center, status, color, self.cx.tokens);
        }
    }

    /// Paints a pill's face in `rect`: fill, glyph, name, branch. As
    /// `close` goes from 0 to 1 the glyph gives way to the close X.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_pill(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        index: usize,
        chip: bool,
        hover: f32,
        close: f32,
    ) {
        let tokens = self.cx.tokens;
        // The active workspace sits on a quiet fill. Its name keeps the
        // regular weight: a bold one is wider and shifts the pills after it.
        let is_active = self.active == Some(index);
        if is_active {
            let edge = Stroke::new(1.0, tokens.accent.gamma_multiply(SELECTED_EDGE));
            painter.rect(rect, Radius::CONTROL, tokens.selected, edge, egui::StrokeKind::Inside);
        } else if hover > 0.0 {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover.gamma_multiply(hover));
        }
        let mid = rect.center().y;
        let glyph = pos2(rect.left() + PAD_LEFT + GLYPH / 2.0, mid);
        if close < 1.0 {
            let mut faded = painter.clone();
            faded.multiply_opacity(1.0 - close);
            self.glyph(&faded, index, glyph);
        }
        let ink = self.name_ink(index, hover);
        if close > 0.0 {
            paint_icon(painter, glyph, Icon::X, IconSize::INLINE, ink.gamma_multiply(close));
        }
        let name = self.name_rect(rect, index);
        if self.renaming != Some(index) {
            painter.galley(name.min, self.names[index].clone(), ink);
        }
        if let (true, true, Some(branch)) = (chip, is_active, &self.branch) {
            // Plain text behind a branch icon, tinted toward the accent: a
            // boxed chip outweighs the name, and a muted grey sinks into the fill.
            let ink = tokens.tab_active_text.lerp_to_gamma(tokens.accent, BRANCH_TINT);
            let left = name.right() + BRANCH_GAP;
            paint_icon(painter, pos2(left + BRANCH_ICON / 2.0, mid), Icon::GitBranch, BRANCH_ICON, ink);
            let at = pos2(left + BRANCH_ICON + BRANCH_ICON_GAP, cap_top(branch, Type::MonoCaption.size(), mid));
            painter.galley(at, branch.clone(), ink);
        }
    }
}

/// The wash behind the tray of group `g` while it holds the active
/// workspace: a whisper of its colour, or the hover grey without one.
pub(super) fn tray_wash(frame: &Frame, g: usize) -> Color32 {
    group_tint(&frame.groups[g]).map_or(frame.cx.tokens.hover, |tint| tint.gamma_multiply(TRAY_WASH_INK))
}

/// Paints the hover (`amount` 0..1) or, `pressed`, the pressed fill of a
/// part of group `g`'s tray. Over the wash of the tray holding the active
/// workspace it is a deeper wash of the group colour, inset so it nests
/// inside: a grey box there muddies the tint and doubles the edge.
pub(super) fn tray_fill(frame: &Frame, painter: &egui::Painter, rect: Rect, g: usize, amount: f32, pressed: bool) {
    let tokens = frame.cx.tokens;
    match group_tint(&frame.groups[g]).filter(|_| frame.holds_active(g)) {
        Some(tint) => {
            let deeper = if pressed { 2.0 } else { amount };
            if deeper > 0.0 {
                let inset = rect.shrink2(vec2(Space::XXS, Space::XXS));
                let fill = tint.gamma_multiply((TRAY_WASH_INK * deeper).min(1.0));
                painter.rect_filled(inset, Radius::CONTROL - Space::XXS, fill);
            }
        }
        None if pressed => {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover_strong);
        }
        None if amount > 0.0 => {
            painter.rect_filled(rect, Radius::CONTROL, tokens.hover.gamma_multiply(amount));
        }
        None => {}
    }
}

/// The capsule behind a tray that does not hold the active workspace: a
/// trace of its colour, or of the hover grey without one.
pub(super) fn tray_rest(frame: &Frame, g: usize) -> Color32 {
    let tokens = frame.cx.tokens;
    group_tint(&frame.groups[g]).map_or(tokens.hover.gamma_multiply(0.6), |tint| tint.gamma_multiply(TRAY_REST_INK))
}

/// Paints the divider between group `g`'s head and its shown member,
/// centred at `x`: a short rounded hairline in its colour, or the border
/// grey for a group without one.
pub(super) fn tray_divider(frame: &Frame, g: usize, x: f32) {
    let color =
        group_tint(&frame.groups[g]).map_or(frame.cx.tokens.border, |tint| tint.gamma_multiply(TRAY_DIVIDER_INK));
    let half = HEIGHT * TRAY_DIVIDER_HEIGHT / 2.0;
    let x = x.round() + 0.5;
    frame.painter.line_segment([pos2(x, frame.mid - half), pos2(x, frame.mid + half)], Stroke::new(1.0, color));
}
