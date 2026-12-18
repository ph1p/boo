//! Grouping a dragged tab with another tab of its strip. The middle third
//! of a tab groups only once armed: the pointer rests there for
//! [`GROUP_DWELL_SECS`], or Option (Alt) is held. Until then the whole tab
//! reorders, so a quick drag across the strip never groups by accident.
//! Leaving the middle disarms.

use boo_core::tab_drop::{resolve_drop, DropQuery, DropTarget, DropZone, PaneGeometry};
use boo_core::Id;
use boo_plugin::style::{Motion, Radius, Size, Space, Type};
use eframe::egui::{self, pos2, vec2, Color32, Stroke};

use super::super::drag::{self, Dwell};
use super::super::Cx;

/// How long the pointer rests on a tab's middle before a drop groups.
pub(super) const GROUP_DWELL_SECS: f64 = 0.4;

/// The tab the pointer rests on, as its pane and index.
pub(super) type Rest = Dwell<(Id, usize)>;

/// The group target under the pointer, armed or not.
fn candidate(target: Option<DropTarget>) -> Option<(Id, usize)> {
    target.and_then(|target| match target.zone {
        DropZone::Group(index) => Some((target.pane, index)),
        _ => None,
    })
}

/// Whether a rest on `candidate` arms grouping: `alt` at once, else once
/// it lasted [`GROUP_DWELL_SECS`]. Returns the next rest too.
pub(super) fn arm(rest: Option<Rest>, candidate: Option<(Id, usize)>, alt: bool, now: f64) -> (Option<Rest>, bool) {
    let (rest, _) = drag::dwell(rest, candidate, now, GROUP_DWELL_SECS);
    let armed = candidate.is_some() && (alt || rest.is_some_and(|rest| rest.fired));
    (rest, armed)
}

/// Resolves `query`, grouping only when armed. Returns the target and the
/// next rest.
pub(super) fn resolve(
    ctx: &egui::Context,
    query: DropQuery,
    rest: Option<Rest>,
    alt: bool,
    now: f64,
) -> (Option<DropTarget>, Option<Rest>) {
    let grouped = resolve_drop(&DropQuery { group: true, ..query });
    let (rest, armed) = arm(rest, candidate(grouped), alt, now);
    if rest.is_some_and(|rest| !rest.fired) {
        // Wake up when the rest arms, even if the pointer stays still.
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
    if armed {
        return (grouped, rest);
    }
    (resolve_drop(&DropQuery { group: false, ..query }), rest)
}

fn fade_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique("boo.tab_drag.group").with(ctx.viewport_id())
}

/// How far the group highlight faded in: toward 1 while grouping is armed,
/// toward 0 otherwise. Call every dragging frame so it starts from 0.
pub(super) fn fade(ctx: &egui::Context, armed: bool) -> f32 {
    Motion::ease(ctx, fade_id(ctx), if armed { 1.0 } else { 0.0 }, Motion::POP)
}

/// The tint a group with tab `index` of `pane` shows: its group's color,
/// else the accent.
fn tint(cx: &Cx, pane: Id, index: usize) -> Color32 {
    cx.model
        .ws
        .pane(pane)
        .and_then(|pane| pane.group(pane.tabs().get(index)?.group_id))
        .map_or(cx.tokens.accent, |group| cx.tokens.group_color(group.color))
}

/// Paints the group target `index` of `pane` (shown at `rect`) at `fade`:
/// a tinted fill and outline on the tab, and a "Group with <title>" hint
/// under the ghost.
pub(super) fn paint(
    painter: &egui::Painter,
    cx: &Cx,
    pane: &PaneGeometry,
    index: usize,
    rect: egui::Rect,
    ghost: egui::Rect,
    fade: f32,
) {
    let tint = tint(cx, pane.pane, index);
    let rect = rect.shrink(Space::XXS);
    painter.rect_filled(rect, Radius::CONTROL, tint.gamma_multiply(0.22 * fade));
    painter.rect_stroke(
        rect,
        Radius::CONTROL,
        Stroke::new(Size::ACTIVE_RING, tint.gamma_multiply(fade)),
        egui::StrokeKind::Inside,
    );

    let Some(title) = cx.model.ws.pane(pane.pane).and_then(|p| p.tabs().get(index)).map(crate::actions::tab_label)
    else {
        return;
    };
    let tokens = cx.tokens;
    let galley = painter.layout_no_wrap(hint(&title), Type::CaptionStrong.font(), tokens.on_accent);
    let size = galley.size() + vec2(2.0 * Space::MD, 2.0 * Space::XS);
    let at = pos2(ghost.left(), ghost.bottom() + Space::XS);
    let pill = egui::Rect::from_min_size(at, size);
    painter.rect_filled(pill, size.y / 2.0, tint.gamma_multiply(fade));
    painter.galley(pill.min + vec2(Space::MD, Space::XS), galley, tokens.on_accent.gamma_multiply(fade));
}

/// The hint's text, the title cut to a readable length.
fn hint(title: &str) -> String {
    const MAX: usize = 32;
    if title.chars().count() <= MAX {
        return format!("Group with {title}");
    }
    let cut: String = title.chars().take(MAX - 1).collect();
    format!("Group with {}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rest_arms_after_the_dwell() {
        let tab = (Id::new(), 1);
        let (rest, armed) = arm(None, Some(tab), false, 10.0);
        assert!(!armed);
        let (rest, armed) = arm(rest, Some(tab), false, 10.2);
        assert!(!armed);
        let (rest, armed) = arm(rest, Some(tab), false, 10.0 + GROUP_DWELL_SECS);
        assert!(armed);
        // Stays armed while the pointer stays.
        let (_, armed) = arm(rest, Some(tab), false, 12.0);
        assert!(armed);
    }

    #[test]
    fn alt_arms_at_once_but_only_over_a_middle() {
        let tab = (Id::new(), 0);
        assert!(arm(None, Some(tab), true, 0.0).1);
        assert!(!arm(None, None, true, 0.0).1);
    }

    #[test]
    fn leaving_the_middle_disarms() {
        let pane = Id::new();
        let (rest, _) = arm(None, Some((pane, 1)), false, 0.0);
        let (rest, armed) = arm(rest, Some((pane, 1)), false, 1.0);
        assert!(armed);
        let (rest, armed) = arm(rest, None, false, 1.1);
        assert!(!armed && rest.is_none());
        // Back on it: the dwell starts over.
        let (rest, armed) = arm(rest, Some((pane, 1)), false, 1.2);
        assert!(!armed);
        // Another tab starts over too.
        let (_, armed) = arm(rest, Some((pane, 2)), false, 1.2 + GROUP_DWELL_SECS - 0.01);
        assert!(!armed);
    }

    #[test]
    fn the_hint_names_the_tab() {
        assert_eq!(hint("zsh"), "Group with zsh");
        let long = "a".repeat(40);
        assert_eq!(hint(&long).chars().count(), "Group with ".len() + 32);
    }
}
