//! What a tab drag does in the strip: pills and popover rows are drop
//! targets, and resting on a group head or "N more" springs its popover
//! open so the workspaces in it can be reached. A sprung popover closes
//! once the drag ends, moves away or has switched to a workspace.

use super::*;
use crate::chrome::drag::{self, Dwell};

/// What springs open under a resting tab.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Spring {
    Group(usize),
    More,
}

/// A popover a tab drag opened.
#[derive(Clone, Copy, Debug)]
pub(super) struct Sprung {
    /// The workspace shown when it opened.
    active: Option<usize>,
    /// Where it was last drawn.
    pub(super) area: Rect,
}

impl Sprung {
    fn new(active: Option<usize>) -> Self {
        Sprung { active, area: Rect::NOTHING }
    }

    /// Whether it stays open with the dragged tab at `pointer` (`None` once
    /// the drag ended): over it or its `anchor`, the head or button, and no
    /// other workspace shown since.
    pub(super) fn stays(&self, active: Option<usize>, anchor: Rect, pointer: Option<egui::Pos2>) -> bool {
        let near = |p| anchor.contains(p) || self.area.expand(Space::MD).contains(p);
        self.active == active && pointer.is_some_and(near)
    }
}

#[cfg(feature = "tab-drag")]
pub(super) use crate::chrome::tab_drag;

/// Without tab drags nothing is dragged.
#[cfg(not(feature = "tab-drag"))]
pub(super) mod tab_drag {
    use egui::{Context, Pos2, Rect};

    pub fn pointer(_: &Context) -> Option<Pos2> {
        None
    }

    pub fn held(_: &Context) -> bool {
        false
    }

    pub fn publish_workspace(_: &Context, _: usize, _: Rect) {}

    pub fn publish_cover(_: &Context, _: Rect) {}
}

/// Makes a popover's rows targets for a dragged tab, and its `area` hide
/// the ones under it.
pub(super) fn publish_popover(ctx: &egui::Context, area: Rect, rows: &[(usize, Rect)]) {
    tab_drag::publish_cover(ctx, area);
    for &(index, rect) in rows {
        tab_drag::publish_workspace(ctx, index, rect);
    }
}

impl Row {
    /// Opens the popover of the head or "N more" (at `more`) that a dragged
    /// tab rests on. Call after they drew and before the popovers.
    pub(super) fn spring(&mut self, frame: &Frame, more: Option<Rect>, now: f64) {
        let hovered = tab_drag::pointer(&frame.ctx)
            .filter(|_| !tab_drag::held(&frame.ctx))
            .and_then(|p| self.spring_at(frame.clip, more, p));
        let (dwell, due) = drag::dwell(self.spring, hovered, now, drag::HOVER_SWITCH_SECS);
        self.spring = dwell;
        let Some(Dwell { key, .. }) = dwell.filter(|_| due) else { return };
        let sprung = Some(Sprung::new(frame.active));
        match key {
            Spring::Group(g) => {
                self.popover = None;
                self.group_pop = Some(GroupPop { group: frame.groups[g].id.clone(), opened: now, drag: None, sprung });
            }
            Spring::More => {
                self.group_pop = None;
                // No row is chosen: the keyboard is not in play.
                self.popover = Some(Popover { selected: usize::MAX, opened: now, sprung, ..Popover::default() });
            }
        }
    }

    /// The head or button at `p`, unless an open popover covers it.
    fn spring_at(&self, clip: Rect, more: Option<Rect>, p: egui::Pos2) -> Option<Spring> {
        let open =
            [self.popover.as_ref().and_then(|pop| pop.sprung), self.group_pop.as_ref().and_then(|pop| pop.sprung)];
        if !clip.contains(p) || open.iter().flatten().any(|sprung| sprung.area.contains(p)) {
            return None;
        }
        if more.is_some_and(|button| button.contains(p)) {
            return Some(Spring::More);
        }
        self.heads.iter().find(|(_, head)| head.contains(p)).map(|&(g, _)| Spring::Group(g))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(w, h))
    }

    #[test]
    fn a_sprung_popover_stays_while_the_tab_is_over_it() {
        let head = rect(100.0, 0.0, 60.0, 24.0);
        let mut sprung = Sprung::new(Some(1));
        let stays = |sprung: &Sprung, active, x, y| sprung.stays(active, head, Some(pos2(x, y)));
        assert!(stays(&sprung, Some(1), 110.0, 10.0), "on the head, before it drew");
        assert!(!stays(&sprung, Some(1), 110.0, 80.0));
        sprung.area = rect(100.0, 30.0, 200.0, 100.0);
        assert!(stays(&sprung, Some(1), 250.0, 80.0), "over its rows");
        assert!(stays(&sprung, Some(1), 200.0, 28.0), "in the gap above it");
        assert!(!stays(&sprung, Some(1), 400.0, 300.0), "moved away");
        assert!(!stays(&sprung, Some(2), 250.0, 80.0), "a row switched workspaces");
        assert!(!sprung.stays(Some(1), head, None), "dropped or cancelled");
    }

    #[test]
    fn heads_and_more_spring_unless_a_popover_covers_them() {
        let clip = rect(0.0, 0.0, 300.0, 40.0);
        let more = Some(rect(200.0, 0.0, 60.0, 24.0));
        let mut row = Row { heads: vec![(3, rect(100.0, 0.0, 60.0, 24.0))], ..Row::default() };
        assert_eq!(row.spring_at(clip, more, pos2(110.0, 10.0)), Some(Spring::Group(3)));
        assert_eq!(row.spring_at(clip, more, pos2(210.0, 10.0)), Some(Spring::More));
        assert_eq!(row.spring_at(clip, None, pos2(210.0, 10.0)), None);
        assert_eq!(row.spring_at(clip, more, pos2(50.0, 10.0)), None);
        let area = rect(95.0, 0.0, 200.0, 200.0);
        let sprung = Some(Sprung { active: None, area });
        row.group_pop = Some(GroupPop { group: "g".into(), opened: 0.0, drag: None, sprung });
        assert_eq!(row.spring_at(clip, more, pos2(210.0, 10.0)), None);
    }
}
