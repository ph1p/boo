use super::*;

/// The chip's label: the group's name, and how many tabs it hides.
fn chip_text(pane: &Pane, group: &TabGroup) -> String {
    let mut text = group.name.clone();
    if group.is_collapsed {
        let count = pane.tab_indices_in_group(group.id).len();
        text = if text.is_empty() { count.to_string() } else { format!("{text} {count}") };
    }
    text
}

/// How much of the active pill's fill an unfocused pane keeps.
pub(super) const UNFOCUSED: f32 = 0.55;

/// A group's color laid thinly over the pane: its chip and idle tabs. A
/// translucent tint reads the same on light and dark panes.
pub(super) fn group_tint(tokens: &crate::chrome::Tokens, group: &TabGroup) -> Color32 {
    tokens.group_color(group.color).gamma_multiply(0.16)
}

/// The group color dot in a chip.
const CHIP_DOT: f32 = Size::DOT;
/// The widest a chip gets in the horizontal strip.
const CHIP_MAX_WIDTH: f32 = 160.0;

fn chip_font() -> FontId {
    Type::Body.font()
}

/// Width of a group's chip slot in the horizontal strip (its pill plus
/// the gap after it).
pub(super) fn chip_width(ui: &egui::Ui, pane: &Pane, group: &TabGroup) -> f32 {
    let text = chip_text(pane, group);
    let text_width = if text.is_empty() {
        0.0
    } else {
        ui.painter().layout_no_wrap(text, chip_font(), ui.visuals().text_color()).size().x + Space::SM
    };
    (Space::MD + CHIP_DOT + text_width + Space::MD + PILL_GAP).min(CHIP_MAX_WIDTH)
}

/// Draws a group's chip (a row header when `vertical`): a pill in the
/// group's tint with its dot and name. A click collapses or expands, a
/// right click opens the group menu.
pub(crate) fn draw_chip(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    pane: &Pane,
    group: &TabGroup,
    vertical: bool,
    cx: &Cx,
    actions: &mut Vec<ChromeAction>,
) {
    use crate::chrome::tab_ops::TabOp;
    let tokens = cx.tokens;
    let painter = ui.painter().clone();
    let pill = pill_rect(rect, vertical);
    let response = ui.interact(pill, egui::Id::unique(("tab-group", group.id)), Sense::CLICK);
    let hover = ui.ctx().animate_bool_with_time(
        egui::Id::unique(("boo.tab.chip", group.id)),
        response.hovered(),
        Motion::secs(ui.ctx(), Motion::HOVER),
    );
    painter.rect_filled(pill, Radius::CONTROL, group_tint(tokens, group));
    if hover > 0.0 {
        painter.rect_filled(pill, Radius::CONTROL, tokens.tab_hover.gamma_multiply(hover));
    }
    let mid = pill.center().y;
    let mut x = pill.left() + Space::MD;
    if vertical {
        let arrow = if group.is_collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
        paint_icon(&painter, pos2(x + IconSize::INLINE / 2.0, mid), arrow, IconSize::INLINE, tokens.text_muted);
        x += IconSize::INLINE + Space::XS;
    }
    painter.circle_filled(pos2(x + CHIP_DOT / 2.0, mid), CHIP_DOT / 2.0, tokens.group_color(group.color));
    x += CHIP_DOT + Space::SM;
    let text = chip_text(pane, group);
    if !text.is_empty() {
        let kind = Type::Body;
        let galley = painter.layout_no_wrap(text, chip_font(), tokens.text);
        let clip = pill.intersect(egui::Rect::everything_left_of(pill.right() - Space::XS));
        let at = pos2(x, crate::chrome::text::cap_top(&galley, kind.size(), mid));
        painter.with_clip_rect(clip).galley(at, galley, tokens.text);
    }
    if response.clicked() {
        actions.push(ChromeAction::Tab(TabOp::ToggleGroup { pane: pane.id, group: group.id }));
    }
    response
        .on_hover_text(Type::Body.rich(if group.is_collapsed { "Expand group" } else { "Collapse group" }))
        .context_menu(|ui| crate::chrome::tab_menu::group_menu(ui, pane, group, cx, actions));
}
