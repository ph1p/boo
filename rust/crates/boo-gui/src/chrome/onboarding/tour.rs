//! The tour's steps and the geometry of a coach mark: which laid-out region
//! a step points at, the cutout around it, the dimmed rest of the window,
//! and where the step's card goes. Pure: no painting, no input.

use boo_core::settings::WorkspacesSlot;
use boo_plugin::style::Size;
use boo_plugin::Shortcut;
use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};

use super::super::islands::part;
use super::super::panes::PaneArea;
use crate::keys::Action;

/// What a step points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    /// The workspace list, wherever `workspacesSlot` puts it.
    Workspaces,
    /// The focused pane's tab bar.
    Tabs,
    /// The panes.
    Panes,
    /// The sidebar.
    Sidebar,
    /// Nothing on screen: the card sits in the middle of the window.
    Center,
}

/// The keys a step teaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keys {
    /// The shortcut of an app command.
    Action(Action),
    /// A shortcut spec of a plugin command, as `Primary+Shift+P`.
    Spec(&'static str),
}

/// One coach mark.
#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub title: &'static str,
    pub body: &'static str,
    pub anchor: Anchor,
    /// `(what it does, its keys)`.
    pub keys: &'static [(&'static str, Keys)],
}

/// The command palette's shortcut (`plugins/windows`).
pub const PALETTE: &str = "Primary+Shift+P";
/// The settings window's shortcut (`plugins/windows`).
pub const SETTINGS: &str = "Primary+Comma";

pub const STEPS: &[Step] = &[
    Step {
        title: "Workspaces",
        body: "Each project gets a workspace with its own tabs and splits. Agents that need you show up here.",
        anchor: Anchor::Workspaces,
        keys: &[
            ("New workspace", Keys::Action(Action::NewWorkspace)),
            ("Open a folder", Keys::Action(Action::OpenFolder)),
        ],
    },
    Step {
        title: "Tabs",
        body: "A pane holds tabs: shells, editors and previews. Drag a tab to reorder it or move it to another pane.",
        anchor: Anchor::Tabs,
        keys: &[("New tab", Keys::Action(Action::NewTab)), ("Next tab", Keys::Action(Action::NextTab))],
    },
    Step {
        title: "Panes",
        body: "Split the window to run a server, tests and an agent side by side. Drag a divider to resize.",
        anchor: Anchor::Panes,
        keys: &[("Split right", Keys::Action(Action::SplitRight)), ("Split down", Keys::Action(Action::SplitDown))],
    },
    Step {
        title: "Find anything",
        body: "Run any command by name, or jump to a workspace as you type.",
        anchor: Anchor::Center,
        keys: &[("Command palette", Keys::Spec(PALETTE)), ("Switch workspace", Keys::Action(Action::QuickSwitcher))],
    },
    Step {
        title: "Sidebar",
        body: "Files, git and your agents live here. Hide it when you want the room.",
        anchor: Anchor::Sidebar,
        keys: &[("Toggle sidebar", Keys::Action(Action::ToggleSidebar))],
    },
    Step {
        title: "Make it yours",
        body:
            "Fonts, themes, profiles and shortcuts are in Settings. Help \u{25B8} Show Welcome Tour plays this again.",
        anchor: Anchor::Center,
        keys: &[("Settings", Keys::Spec(SETTINGS))],
    },
];

/// The step after `step` of `len`; `None` past the last one (the tour ends).
pub fn next(step: usize, len: usize) -> Option<usize> {
    let next = step + 1;
    (next < len).then_some(next)
}

/// The step before `step`; the first stays the first.
pub fn back(step: usize) -> usize {
    step.saturating_sub(1)
}

/// The label of `keys` on this platform (`⌘T` on macOS, `Ctrl+Shift+T`
/// elsewhere); `None` for an action without a shortcut.
pub fn key_label(keys: Keys, mac: bool) -> Option<String> {
    let spec = match keys {
        Keys::Action(action) => crate::app_commands::title_and_shortcut(action).map(|(_, spec)| spec)?,
        Keys::Spec(spec) => spec,
    };
    Shortcut::parse(spec).map(|shortcut| shortcut.label(mac))
}

/// Where things were drawn last frame, as a step needs them.
#[derive(Clone, Copy, Debug)]
pub struct Layout<'a> {
    /// Bars and side panels by part id.
    pub regions: &'a [(&'static str, Rect)],
    pub panes: &'a [PaneArea],
    /// The pane with focus.
    pub focused: Option<boo_core::Id>,
    pub slot: WorkspacesSlot,
}

impl Layout<'_> {
    fn region(&self, id: &str) -> Option<Rect> {
        self.regions.iter().find(|(part, rect)| *part == id && rect.is_positive()).map(|(_, rect)| *rect)
    }

    fn focused_area(&self) -> Option<&PaneArea> {
        self.panes.iter().find(|area| Some(area.pane) == self.focused).or(self.panes.first())
    }
}

/// The rect `anchor` points at; `None` when it is not on screen.
pub fn resolve(anchor: Anchor, layout: &Layout) -> Option<Rect> {
    match anchor {
        Anchor::Workspaces => {
            let in_sidebar = || {
                // The workspace section tops the sidebar, up to its share.
                layout.region(part::SIDEBAR).map(|sidebar| {
                    let height = sidebar.height() * Size::SIDEBAR_WORKSPACES_SHARE;
                    Rect::from_min_size(sidebar.min, vec2(sidebar.width(), height))
                })
            };
            match layout.slot {
                WorkspacesSlot::Rail => layout.region(part::WORKSPACE_RAIL).or_else(in_sidebar),
                WorkspacesSlot::Top => layout.region(part::WORKSPACE_BAR).or_else(in_sidebar),
                // The switcher sits in the header, beside the traffic lights.
                WorkspacesSlot::Titlebar => layout.region(part::HEADER).or_else(in_sidebar),
                WorkspacesSlot::Sidebar => in_sidebar()
                    .or_else(|| layout.region(part::WORKSPACE_RAIL))
                    .or_else(|| layout.region(part::WORKSPACE_BAR)),
            }
        }
        Anchor::Tabs => layout.focused_area().map(|area| area.bar).filter(Rect::is_positive),
        Anchor::Panes => {
            let union = layout.panes.iter().map(|area| area.body.union(area.bar)).reduce(|a, b| a.union(b));
            union.filter(Rect::is_positive)
        }
        Anchor::Sidebar => layout.region(part::SIDEBAR),
        Anchor::Center => None,
    }
}

/// The hole in the dim around `target`: `padding` larger, inside `window`,
/// and the corner radius that fits it.
pub fn cutout(target: Rect, window: Rect, padding: f32, radius: f32) -> Option<(Rect, f32)> {
    let cut = target.expand(padding).intersect(window);
    if !cut.is_positive() {
        return None;
    }
    let radius = radius.min(cut.width() / 2.0).min(cut.height() / 2.0).max(0.0);
    Some((cut, radius))
}

/// Points along each quarter circle of a rounded cutout.
pub const ARC_SEGMENTS: usize = 8;

/// Triangles covering `window` except the rounded rect `cut` (radius
/// `radius`): four bands around the cut's bounding box, then a fan in each
/// corner between the box and the arc. With no cut, the whole window.
pub fn dim_triangles(window: Rect, cut: Option<(Rect, f32)>) -> Vec<[Pos2; 3]> {
    let mut out = Vec::new();
    let mut quad = |rect: Rect| {
        if rect.is_positive() {
            out.push([rect.left_top(), rect.right_top(), rect.right_bottom()]);
            out.push([rect.left_top(), rect.right_bottom(), rect.left_bottom()]);
        }
    };
    let Some((cut, radius)) = cut.map(|(cut, r)| (cut.intersect(window), r)).filter(|(cut, _)| cut.is_positive())
    else {
        quad(window);
        return out;
    };
    // Above and below span the window; left and right fill the cut's height.
    quad(Rect::from_min_max(window.min, pos2(window.max.x, cut.min.y)));
    quad(Rect::from_min_max(pos2(window.min.x, cut.max.y), window.max));
    quad(Rect::from_min_max(pos2(window.min.x, cut.min.y), pos2(cut.min.x, cut.max.y)));
    quad(Rect::from_min_max(pos2(cut.max.x, cut.min.y), pos2(window.max.x, cut.max.y)));
    if radius <= 0.0 {
        return out;
    }
    // (corner, arc centre, start angle): the arc facing the corner.
    let corners = [
        (cut.left_top(), pos2(cut.min.x + radius, cut.min.y + radius), std::f32::consts::PI),
        (cut.right_top(), pos2(cut.max.x - radius, cut.min.y + radius), 1.5 * std::f32::consts::PI),
        (cut.right_bottom(), pos2(cut.max.x - radius, cut.max.y - radius), 0.0),
        (cut.left_bottom(), pos2(cut.min.x + radius, cut.max.y - radius), 0.5 * std::f32::consts::PI),
    ];
    for (corner, centre, start) in corners {
        let point = |i: usize| {
            let angle = start + std::f32::consts::FRAC_PI_2 * i as f32 / ARC_SEGMENTS as f32;
            centre + radius * vec2(angle.cos(), angle.sin())
        };
        for i in 0..ARC_SEGMENTS {
            out.push([corner, point(i), point(i + 1)]);
        }
    }
    out
}

/// Where a card of `size` goes next to `target`, `gap` away: to its right,
/// below, to its left or above, the first that fits in `window` (`gap` from
/// its edges); else over the middle of the target. Always inside the window.
pub fn place_card(target: Option<Rect>, size: Vec2, window: Rect, gap: f32) -> Rect {
    let room = window.shrink(gap);
    let clamp = |min: Pos2| {
        let x = min.x.clamp(room.min.x, (room.max.x - size.x).max(room.min.x));
        let y = min.y.clamp(room.min.y, (room.max.y - size.y).max(room.min.y));
        Rect::from_min_size(pos2(x, y), size)
    };
    let Some(target) = target else { return clamp(window.center() - size / 2.0) };
    let candidates = [
        (target.right() + gap + size.x <= room.right()).then(|| pos2(target.right() + gap, target.top())),
        (target.bottom() + gap + size.y <= room.bottom()).then(|| pos2(target.left(), target.bottom() + gap)),
        (target.left() - gap - size.x >= room.left()).then(|| pos2(target.left() - gap - size.x, target.top())),
        (target.top() - gap - size.y >= room.top()).then(|| pos2(target.left(), target.top() - gap - size.y)),
    ];
    match candidates.into_iter().flatten().next() {
        Some(min) => clamp(min),
        None => clamp(target.center() - size / 2.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_core::Id;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(w, h))
    }

    fn area(triangles: &[[Pos2; 3]]) -> f32 {
        triangles.iter().map(|[a, b, c]| ((b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y)).abs() / 2.0).sum()
    }

    fn pane(bar: Rect, body: Rect) -> PaneArea {
        PaneArea { pane: Id::new(), bar, body, inner: body }
    }

    #[test]
    fn steps_walk_forward_and_back_and_end_after_the_last() {
        let len = STEPS.len();
        assert!((4..=6).contains(&len));
        assert_eq!(next(0, len), Some(1));
        assert_eq!(next(len - 2, len), Some(len - 1));
        assert_eq!(next(len - 1, len), None);
        assert_eq!(next(0, 0), None);
        assert_eq!(back(2), 1);
        assert_eq!(back(0), 0);
    }

    #[test]
    fn every_step_has_words_and_keys_with_labels() {
        for step in STEPS {
            assert!(!step.title.is_empty() && !step.body.is_empty());
            assert!(!step.keys.is_empty(), "{}", step.title);
            for (what, keys) in step.keys {
                assert!(key_label(*keys, true).is_some(), "{what}");
                assert!(key_label(*keys, false).is_some(), "{what}");
            }
        }
    }

    #[test]
    fn key_labels_follow_the_platform() {
        assert_eq!(key_label(Keys::Action(Action::NewTab), true).as_deref(), Some("\u{2318}T"));
        assert_eq!(key_label(Keys::Action(Action::NewTab), false).as_deref(), Some("Ctrl+Shift+T"));
        assert_eq!(key_label(Keys::Spec(PALETTE), true).as_deref(), Some("\u{21E7}\u{2318}P"));
        assert_eq!(key_label(Keys::Spec(PALETTE), false).as_deref(), Some("Ctrl+Shift+P"));
        assert_eq!(key_label(Keys::Action(Action::Welcome { splash: false }), true), None);
    }

    #[test]
    fn anchors_come_from_the_laid_out_regions() {
        let sidebar = rect(0.0, 40.0, 260.0, 600.0);
        let rail = rect(0.0, 40.0, 56.0, 600.0);
        let regions = [(part::HEADER, rect(0.0, 0.0, 1000.0, 40.0)), (part::SIDEBAR, sidebar)];
        let left = pane(rect(270.0, 40.0, 300.0, 32.0), rect(270.0, 72.0, 300.0, 568.0));
        let right = pane(rect(580.0, 40.0, 400.0, 32.0), rect(580.0, 72.0, 400.0, 568.0));
        let panes = [left, right];
        let layout =
            Layout { regions: &regions, panes: &panes, focused: Some(right.pane), slot: WorkspacesSlot::Sidebar };

        let workspaces = resolve(Anchor::Workspaces, &layout).unwrap();
        assert_eq!(workspaces.min, sidebar.min);
        assert_eq!(workspaces.width(), sidebar.width());
        assert!((workspaces.height() - sidebar.height() * Size::SIDEBAR_WORKSPACES_SHARE).abs() < 1e-3);
        assert_eq!(resolve(Anchor::Sidebar, &layout), Some(sidebar));
        assert_eq!(resolve(Anchor::Tabs, &layout), Some(right.bar));
        assert_eq!(resolve(Anchor::Panes, &layout), Some(rect(270.0, 40.0, 710.0, 600.0)));
        assert_eq!(resolve(Anchor::Center, &layout), None);

        // The rail when the workspaces live there.
        let regions = [(part::WORKSPACE_RAIL, rail), (part::SIDEBAR, sidebar)];
        let layout = Layout { regions: &regions, slot: WorkspacesSlot::Rail, ..layout };
        assert_eq!(resolve(Anchor::Workspaces, &layout), Some(rail));
    }

    #[test]
    fn missing_regions_leave_the_card_in_the_middle() {
        let layout = Layout { regions: &[], panes: &[], focused: None, slot: WorkspacesSlot::Top };
        for anchor in [Anchor::Workspaces, Anchor::Tabs, Anchor::Panes, Anchor::Sidebar] {
            assert_eq!(resolve(anchor, &layout), None, "{anchor:?}");
        }
        // A hidden sidebar is laid out empty: not a target.
        let regions = [(part::SIDEBAR, rect(0.0, 40.0, 0.0, 600.0))];
        let layout = Layout { regions: &regions, ..layout };
        assert_eq!(resolve(Anchor::Sidebar, &layout), None);
        // No tab bar (vertical tabs elsewhere, or none): the focused pane has an empty bar.
        let panes = [pane(Rect::NOTHING, rect(0.0, 0.0, 100.0, 100.0))];
        let layout = Layout { panes: &panes, ..layout };
        assert_eq!(resolve(Anchor::Tabs, &layout), None);
    }

    #[test]
    fn the_cutout_pads_and_stays_in_the_window() {
        let window = rect(0.0, 0.0, 800.0, 600.0);
        let (cut, radius) = cutout(rect(100.0, 100.0, 200.0, 50.0), window, 6.0, 10.0).unwrap();
        assert_eq!(cut, rect(94.0, 94.0, 212.0, 62.0));
        assert_eq!(radius, 10.0);
        // At the edge it is clipped to the window.
        let (cut, _) = cutout(rect(0.0, 0.0, 56.0, 600.0), window, 6.0, 10.0).unwrap();
        assert_eq!(cut, rect(0.0, 0.0, 62.0, 600.0));
        // A thin target gets a radius that fits.
        let (_, radius) = cutout(rect(10.0, 10.0, 100.0, 2.0), window, 2.0, 10.0).unwrap();
        assert_eq!(radius, 3.0);
        assert!(cutout(rect(900.0, 0.0, 10.0, 10.0), window, 2.0, 4.0).is_none());
    }

    #[test]
    fn the_dim_covers_the_window_but_the_rounded_cutout() {
        let window = rect(0.0, 0.0, 800.0, 600.0);
        assert!((area(&dim_triangles(window, None)) - 800.0 * 600.0).abs() < 0.5);

        let cut = rect(100.0, 120.0, 300.0, 200.0);
        let square = area(&dim_triangles(window, Some((cut, 0.0))));
        assert!((square - (800.0 * 600.0 - 300.0 * 200.0)).abs() < 0.5);

        // Each corner fan adds r² less the inscribed quarter polygon, a
        // little more than r² - πr²/4.
        let r = 12.0;
        let rounded = area(&dim_triangles(window, Some((cut, r))));
        let step = std::f32::consts::FRAC_PI_2 / ARC_SEGMENTS as f32;
        let quarter = ARC_SEGMENTS as f32 * r * r / 2.0 * step.sin();
        let exact = 800.0 * 600.0 - 300.0 * 200.0 + 4.0 * (r * r - quarter);
        assert!((rounded - exact).abs() < 0.5, "{rounded} vs {exact}");
        assert!(rounded > 800.0 * 600.0 - 300.0 * 200.0 + (4.0 - std::f32::consts::PI) * r * r);

        // A cut at the window's edge: no band of negative size.
        let edge = rect(0.0, 0.0, 60.0, 600.0);
        let at_edge = area(&dim_triangles(window, Some((edge, 0.0))));
        assert!((at_edge - 740.0 * 600.0).abs() < 0.5);
    }

    #[test]
    fn the_dim_never_covers_the_middle_of_the_cutout() {
        let window = rect(0.0, 0.0, 800.0, 600.0);
        let cut = rect(100.0, 120.0, 300.0, 200.0);
        let inside = |p: Pos2, [a, b, c]: [Pos2; 3]| {
            let side = |p1: Pos2, p2: Pos2| (p2.x - p1.x) * (p.y - p1.y) - (p2.y - p1.y) * (p.x - p1.x);
            let (d1, d2, d3) = (side(a, b), side(b, c), side(c, a));
            let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
            let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
            !(neg && pos)
        };
        let triangles = dim_triangles(window, Some((cut, 12.0)));
        for p in [cut.center(), cut.min + vec2(12.0, 12.0), cut.max - vec2(12.0, 12.0)] {
            assert!(!triangles.iter().any(|t| inside(p, *t)), "{p:?}");
        }
        // The window's corner is dimmed.
        assert!(triangles.iter().any(|t| inside(pos2(1.0, 1.0), *t)));
    }

    #[test]
    fn cards_go_beside_their_target_and_stay_in_the_window() {
        let window = rect(0.0, 0.0, 1000.0, 700.0);
        let size = vec2(300.0, 180.0);
        let gap = 12.0;
        // Right of a sidebar.
        let sidebar = rect(0.0, 40.0, 260.0, 600.0);
        assert_eq!(place_card(Some(sidebar), size, window, gap).min, pos2(272.0, 40.0));
        // Below a tab bar at the right edge.
        let bar = rect(800.0, 40.0, 200.0, 32.0);
        assert_eq!(place_card(Some(bar), size, window, gap).min, pos2(688.0, 84.0));
        // A target filling the window: the card sits over its middle.
        let panes = rect(0.0, 0.0, 1000.0, 700.0);
        assert_eq!(place_card(Some(panes), size, window, gap), Rect::from_center_size(panes.center(), size));
        // No target: the middle of the window.
        assert_eq!(place_card(None, size, window, gap).center(), window.center());
        // A window too small for the card: pinned to its top left.
        let tiny = rect(0.0, 0.0, 200.0, 100.0);
        assert_eq!(place_card(None, size, tiny, gap).min, pos2(gap, gap));
        // Anywhere: inside the window.
        for target in [sidebar, bar, rect(900.0, 600.0, 90.0, 90.0), rect(-50.0, -50.0, 60.0, 60.0)] {
            let card = place_card(Some(target), size, window, gap);
            assert!(window.contains_rect(card), "{target:?} -> {card:?}");
        }
    }
}
