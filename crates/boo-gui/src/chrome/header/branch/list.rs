//! The switcher's popover: a filter field once there are many branches,
//! then one row per branch, the checked-out one ticked. Up and Down move,
//! Enter switches; Escape and a click outside close it.

use boo_core::git_branches::Branch;
use boo_plugin::style::{paint_icon, Icon, IconSize, Motion, Radius, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Key, Rect, Sense, Stroke, StrokeKind};

use super::super::super::Cx;
use super::super::fit;
use super::Switcher;

/// More branches than this get a filter field.
const FILTER_FROM: usize = 8;
/// The popover's width: room for a long branch name.
const WIDTH: f32 = Size::SIDEBAR_MIN;
/// The tallest the list grows before it scrolls.
const LIST_HEIGHT: f32 = 10.0 * Size::ROW;

/// The branches whose name holds `filter`, ignoring case, in list order.
pub(super) fn filtered<'a>(branches: &'a [Branch], filter: &str) -> Vec<&'a Branch> {
    let filter = filter.trim().to_lowercase();
    branches.iter().filter(|b| filter.is_empty() || b.name.to_lowercase().contains(&filter)).collect()
}

impl Switcher {
    /// The popover's content; the branch picked this frame, if any.
    pub(super) fn body(&mut self, ui: &mut egui::Ui, cx: &Cx) -> Option<String> {
        ui.set_width(WIDTH);
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let tokens = cx.tokens;
        let branches = match &self.branches {
            None => return note(ui, "Reading branches…", tokens.text_muted),
            Some(Err(message)) => return note(ui, message, tokens.error),
            Some(Ok(list)) => list.clone(),
        };
        if branches.len() > FILTER_FROM {
            self.filter_field(ui, cx);
        }
        let shown = filtered(&branches, &self.filter);
        if shown.is_empty() {
            return note(ui, "No matching branch", tokens.text_muted);
        }
        let (down, up, enter) =
            ui.input(|i| (i.key_pressed(Key::ArrowDown), i.key_pressed(Key::ArrowUp), i.key_pressed(Key::Enter)));
        let last = shown.len() - 1;
        self.cursor = if down { (self.cursor + 1).min(last) } else { self.cursor.min(last) };
        self.cursor = self.cursor.saturating_sub(usize::from(up));
        let mut picked = enter.then(|| shown[self.cursor].name.clone());
        let busy = self.switching.as_ref().map(|(name, _)| name.as_str());
        egui::ScrollArea::vertical().max_height(LIST_HEIGHT).auto_shrink([false, true]).show(ui, |ui| {
            for (i, branch) in shown.iter().enumerate() {
                let response = row(ui, branch, i == self.cursor, busy == Some(branch.name.as_str()), cx);
                if i == self.cursor && (down || up) {
                    response.scroll_to_me(None);
                }
                if response.hovered() {
                    self.cursor = i;
                }
                if response.clicked() {
                    picked = Some(branch.name.clone());
                }
            }
        });
        picked
    }

    /// The filter field, with a search icon, focused when the popover opens.
    fn filter_field(&mut self, ui: &mut egui::Ui, cx: &Cx) {
        let tokens = cx.tokens;
        let (outer, _) = ui.allocate_exact_size(vec2(WIDTH, Size::CONTROL + Space::XS), Sense::hover());
        let field = Rect::from_min_size(outer.min, vec2(WIDTH, Size::CONTROL));
        let painter = ui.painter();
        painter.rect_filled(field, Radius::CONTROL, tokens.theme.subtle_fill);
        painter.rect_stroke(field, Radius::CONTROL, Stroke::new(Size::HAIRLINE, tokens.border), StrokeKind::Inside);
        let icon = pos2(field.left() + Space::MD + IconSize::INLINE / 2.0, field.center().y);
        paint_icon(painter, icon, Icon::Search, IconSize::INLINE, tokens.text_muted);
        let text = Rect::from_min_max(
            pos2(icon.x + IconSize::INLINE / 2.0 + Space::ICON_GAP, field.top()),
            pos2(field.right() - Space::MD, field.bottom()),
        );
        let edit = egui::TextEdit::singleline(&mut self.filter)
            .frame(egui::Frame::NONE)
            .hint_text(Type::Body.rich("Filter branches").color(tokens.text_faint))
            .font(Type::Control.font())
            .text_color(tokens.text)
            .align(egui::Align2::LEFT_CENTER)
            .desired_width(text.width());
        let response = ui.put(text, edit);
        if std::mem::take(&mut self.focus) {
            response.request_focus();
        }
        if response.changed() {
            self.cursor = 0;
        }
    }
}

/// A line of muted or error text in place of the list.
fn note(ui: &mut egui::Ui, text: &str, color: egui::Color32) -> Option<String> {
    egui::Frame::new().inner_margin(Space::margin_xy(Space::MD, Space::SM)).show(ui, |ui| {
        ui.add(egui::Label::new(Type::Body.rich(text).color(color)).wrap());
    });
    None
}

/// One branch: a tick when checked out, its name, a hover fill as a menu
/// row's. `busy`: a switch to it is running.
fn row(ui: &mut egui::Ui, branch: &Branch, active: bool, busy: bool, cx: &Cx) -> egui::Response {
    let tokens = cx.tokens;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), Size::ROW), Sense::click());
    let label = branch.name.clone();
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, branch.current, &label));
    let ctx = ui.ctx();
    let hover = ctx.animate_bool_with_time(response.id.with("hover"), active, Motion::secs(ctx, Motion::HOVER));
    let painter = ui.painter();
    if hover > 0.0 {
        painter.rect_filled(rect, Radius::CONTROL, tokens.theme.hover_fill.gamma_multiply(hover));
    }
    let mid = rect.center().y;
    let check = pos2(rect.left() + Space::MD + IconSize::INLINE / 2.0, mid);
    let mark = if busy { Some(Icon::Loader) } else { branch.current.then_some(Icon::Check) };
    if let Some(icon) = mark {
        paint_icon(painter, check, icon, IconSize::INLINE, tokens.text);
    }
    let x = check.x + IconSize::INLINE / 2.0 + Space::ICON_GAP;
    let font = Type::Body.font();
    let galley = painter.layout_no_wrap(branch.name.clone(), font, tokens.text);
    let galley = fit(painter, galley, rect.right() - Space::MD - x);
    painter.galley(pos2(x, mid - galley.size().y / 2.0), galley, tokens.text);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(name: &str) -> Branch {
        Branch { name: name.into(), current: false }
    }

    #[test]
    fn the_filter_keeps_order_and_ignores_case() {
        let all = [branch("main"), branch("feat/Auth"), branch("fix/auth-token"), branch("release")];
        let names = |filter: &str| filtered(&all, filter).iter().map(|b| b.name.clone()).collect::<Vec<_>>();
        assert_eq!(names("AUTH"), ["feat/Auth", "fix/auth-token"]);
        assert_eq!(names("  ").len(), 4);
        assert!(names("nope").is_empty());
    }
}
