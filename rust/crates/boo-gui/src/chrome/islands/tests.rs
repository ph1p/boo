use super::*;
use eframe::egui::vec2;

const W: f32 = 1200.0;
const H: f32 = 800.0;

fn window() -> Rect {
    Rect::from_min_size(pos2(0.0, 0.0), vec2(W, H))
}

/// Every part present: the sidebar 240 wide, everything else as the layout says.
fn all(region: &Region) -> Option<f32> {
    match region.parts.first().map(String::as_str) {
        Some(part::SIDEBAR) => Some(240.0),
        Some(part::WORKSPACE_BAR) => Some(36.0),
        Some(_) => Some(30.0),
        None => None,
    }
}

fn run(layout: &IslandLayout) -> Resolved {
    resolve(layout, window(), &Metrics::default(), &all)
}

fn rect(layout: &IslandLayout, resolved: &Resolved, id: &str) -> Rect {
    resolved.rect(layout, id).unwrap_or_else(|| panic!("{id} not shown"))
}

fn standard(workspaces: WorkspaceBarPosition, sidebar_left: bool) -> IslandLayout {
    IslandLayout::standard(Arrangement { workspaces, slot: WorkspacesSlot::Top, sidebar_left, status_top: false })
}

fn slotted(slot: WorkspacesSlot, sidebar_left: bool) -> IslandLayout {
    IslandLayout::standard(Arrangement {
        workspaces: WorkspaceBarPosition::Left,
        slot,
        sidebar_left,
        status_top: false,
    })
}

#[test]
fn metrics_default_to_swift_values() {
    let m = Metrics::default();
    assert_eq!((m.gap, m.bar_gap, m.header_bottom_gap), (8.0, 4.0, 2.0));
    assert_eq!((m.footer_top_gap, m.footer_bottom_gap), (1.0, 3.0));
    assert_eq!((m.radius, m.inner_radius, m.control_radius, m.border_width), (10.0, 8.0, 7.0, 1.0));
    assert_eq!(m.spacing(Spacing::Points(5.0)), 5.0);
    assert_eq!(m.spacing(Spacing::Points(-5.0)), 0.0);
    assert_eq!(m.radius(Radius::None), 0.0);
}

#[test]
fn standard_layout_matches_swift_geometry() {
    let layout = IslandLayout::default();
    let r = run(&layout);
    // Header: barGap from the top, as tall as the workspace bar's extent
    // (36), gap in from both sides.
    let header = rect(&layout, &r, "header");
    assert_eq!(header, Rect::from_min_max(pos2(8.0, 4.0), pos2(W - 8.0, 40.0)));
    // Status bar: footerBottomGap from the bottom, 28 tall.
    let status = rect(&layout, &r, "status");
    assert_eq!(status, Rect::from_min_max(pos2(8.0, H - 3.0 - 28.0), pos2(W - 8.0, H - 3.0)));
    // Sidebar on the right by default, gap from the edge, 240 wide; between
    // header + headerBottomGap and status - footerTopGap.
    let sidebar = rect(&layout, &r, "sidebar");
    assert_eq!(sidebar, Rect::from_min_max(pos2(W - 8.0 - 240.0, 42.0), pos2(W - 8.0, H - 31.0 - 1.0)));
    // Panes: gap from the left edge, gap before the sidebar.
    assert_eq!(r.fill, Rect::from_min_max(pos2(8.0, 42.0), pos2(sidebar.left() - 8.0, sidebar.bottom())));
    // The workspace bar sits in the header, so no side strip.
    assert!(r.rect(&layout, "workspaces").is_none());
}

#[test]
fn sidebar_left_is_a_data_change() {
    let layout = standard(WorkspaceBarPosition::Top, true);
    let r = run(&layout);
    let sidebar = rect(&layout, &r, "sidebar");
    assert_eq!(sidebar.left(), 8.0);
    assert_eq!(sidebar.width(), 240.0);
    assert_eq!(r.fill.left(), sidebar.right() + 8.0);
    assert_eq!(r.fill.right(), W - 8.0);
}

#[test]
fn side_workspace_strip_compacts_the_header() {
    let layout = standard(WorkspaceBarPosition::Left, false);
    let r = run(&layout);
    let header = rect(&layout, &r, "header");
    assert_eq!(header.height(), 40.0);
    let strip = rect(&layout, &r, "workspaces");
    assert_eq!(strip.left(), 8.0);
    assert_eq!(strip.width(), 46.0);
    // Same vertical span as the sidebar and panes.
    let sidebar = rect(&layout, &r, "sidebar");
    assert_eq!((strip.top(), strip.bottom()), (sidebar.top(), sidebar.bottom()));
    assert_eq!(r.fill.left(), 8.0 + 46.0 + 8.0);
    // The header only lists the header part then: the workspaces own the strip.
    let header_region = layout.regions.iter().find(|r| r.id == "header").unwrap();
    assert_eq!(header_region.parts, vec![part::HEADER.to_string()]);
}

#[test]
fn right_workspace_strip_sits_outside_the_sidebar() {
    let layout = standard(WorkspaceBarPosition::Right, false);
    let r = run(&layout);
    let strip = rect(&layout, &r, "workspaces");
    let sidebar = rect(&layout, &r, "sidebar");
    assert_eq!(strip.right(), W - 8.0);
    assert_eq!(sidebar.right(), strip.left() - 8.0);
    assert_eq!(r.fill.right(), sidebar.left() - 8.0);
    assert_eq!(r.fill.left(), 8.0);
}

#[test]
fn sidebar_slot_keeps_workspaces_out_of_the_header() {
    // The side strip setting is ignored: the list lives in the sidebar.
    let layout = slotted(WorkspacesSlot::Sidebar, false);
    let named: Vec<&str> = layout.regions.iter().flat_map(|r| r.parts.iter().map(String::as_str)).collect();
    assert!(!named.contains(&part::WORKSPACE_BAR));
    assert!(!named.contains(&part::WORKSPACE_RAIL));
    assert!(layout.regions.iter().all(|r| r.id != "workspaces"));
    let header = layout.regions.iter().find(|r| r.id == "header").unwrap();
    assert_eq!(header.parts, vec![part::HEADER.to_string()]);
    assert_eq!(header.size, Size::Fixed(m::COMPACT_TOOLBAR_HEIGHT));
}

#[test]
fn rail_slot_sits_outside_the_sidebar_on_its_edge() {
    for sidebar_left in [false, true] {
        let layout = slotted(WorkspacesSlot::Rail, sidebar_left);
        let r = run(&layout);
        let rail = rect(&layout, &r, "workspaces");
        let sidebar = rect(&layout, &r, "sidebar");
        assert_eq!(rail.width(), 30.0);
        if sidebar_left {
            assert_eq!(rail.left(), 8.0);
            assert_eq!(sidebar.left(), rail.right() + 8.0);
            assert_eq!(r.fill.left(), sidebar.right() + 8.0);
        } else {
            assert_eq!(rail.right(), W - 8.0);
            assert_eq!(sidebar.right(), rail.left() - 8.0);
            assert_eq!(r.fill.right(), sidebar.left() - 8.0);
        }
        let named: Vec<&str> = layout.regions.iter().flat_map(|r| r.parts.iter().map(String::as_str)).collect();
        assert!(!named.contains(&part::WORKSPACE_BAR));
    }
}

#[test]
fn status_bar_on_top_is_a_data_change() {
    let layout = IslandLayout::standard(Arrangement {
        workspaces: WorkspaceBarPosition::Top,
        slot: WorkspacesSlot::Top,
        sidebar_left: false,
        status_top: true,
    });
    let r = run(&layout);
    let header = rect(&layout, &r, "header");
    let status = rect(&layout, &r, "status");
    assert_eq!(header.top(), 4.0);
    assert_eq!(status.top(), header.bottom() + 2.0);
    // Nothing was carved from the bottom: the panes keep a gap there.
    assert_eq!(r.fill.bottom(), H - 8.0);
    assert_eq!(r.fill.top(), status.bottom() + 2.0);
}

#[test]
fn a_hidden_part_hides_its_region_and_its_gaps() {
    let layout = IslandLayout::default();
    let no_sidebar = |region: &Region| match region.parts.first().map(String::as_str) {
        Some(part::SIDEBAR) => Some(0.0),
        _ => all(region),
    };
    let r = resolve(&layout, window(), &Metrics::default(), &no_sidebar);
    assert!(r.rect(&layout, "sidebar").is_none());
    // The panes take the sidebar's place, with the outer gap on the right.
    assert_eq!(r.fill.right(), W - 8.0);
}

#[test]
fn missing_parts_hide_every_strip() {
    let layout = IslandLayout::default();
    let none = |_: &Region| None;
    let r = resolve(&layout, window(), &Metrics::default(), &none);
    assert!(r.placed.is_empty());
    assert_eq!(r.fill, window().shrink(8.0));
}

#[test]
fn first_present_part_draws_the_header() {
    // The header lists the workspace bar first and takes its extent.
    let layout = IslandLayout::default();
    let header = layout.regions.iter().find(|r| r.id == "header").unwrap();
    assert_eq!(header.parts, vec![part::WORKSPACE_BAR.to_string(), part::HEADER.to_string()]);
    assert_eq!(header.size, Size::Part);
}

#[test]
fn invisible_region_is_skipped() {
    let mut layout = IslandLayout::default();
    layout.regions.iter_mut().find(|r| r.id == "status").unwrap().visible = false;
    let r = run(&layout);
    assert!(r.rect(&layout, "status").is_none());
    assert_eq!(r.fill.bottom(), H - 8.0);
}

#[test]
fn side_regions_take_at_most_half() {
    let layout = IslandLayout::default();
    let wide = |region: &Region| match region.parts.first().map(String::as_str) {
        Some(part::SIDEBAR) => Some(5000.0),
        Some(_) => Some(30.0),
        None => None,
    };
    let r = resolve(&layout, window(), &Metrics::default(), &wide);
    let sidebar = rect(&layout, &r, "sidebar");
    assert!(sidebar.width() <= (W - 8.0) / 2.0 + 0.01);
    assert!(r.fill.width() > 0.0);
}

#[test]
fn tiny_window_never_inverts_a_rect() {
    let layout = standard(WorkspaceBarPosition::Left, true);
    for size in [0.0, 5.0, 20.0, 60.0, 100.0] {
        let win = Rect::from_min_size(pos2(10.0, 10.0), vec2(size, size));
        let r = resolve(&layout, win, &Metrics::default(), &all);
        for p in &r.placed {
            assert!(p.rect.width() >= 0.0 && p.rect.height() >= 0.0, "{size}: {:?}", p.rect);
        }
        assert!(r.fill.width() >= 0.0 && r.fill.height() >= 0.0, "{size}: {:?}", r.fill);
    }
}

#[test]
fn window_offset_moves_every_rect() {
    let layout = IslandLayout::default();
    let at = |origin: f32| {
        let win = Rect::from_min_size(pos2(origin, origin), vec2(W, H));
        resolve(&layout, win, &Metrics::default(), &all)
    };
    let (a, b) = (at(0.0), at(100.0));
    assert_eq!(a.fill.translate(vec2(100.0, 100.0)), b.fill);
    for (pa, pb) in a.placed.iter().zip(&b.placed) {
        assert_eq!(pa.rect.translate(vec2(100.0, 100.0)), pb.rect);
    }
}

#[test]
fn custom_metrics_change_the_gaps() {
    let layout = IslandLayout::default();
    let metrics = Metrics { gap: 0.0, bar_gap: 0.0, header_bottom_gap: 0.0, ..Metrics::default() };
    let r = resolve(&layout, window(), &metrics, &all);
    assert_eq!(rect(&layout, &r, "header").min, pos2(0.0, 0.0));
    assert_eq!(r.fill.left(), 0.0);
}

#[test]
fn part_sized_regions_follow_the_extent() {
    let layout = IslandLayout {
        regions: vec![
            Region {
                id: "find".into(),
                parts: vec!["find-bar".into()],
                edge: Edge::Bottom,
                size: Size::Part,
                visible: true,
                outer: Spacing::None,
                inner: Spacing::Points(2.0),
                cross: Spacing::None,
                card: None,
            },
            Region {
                id: "panes".into(),
                parts: vec![],
                edge: Edge::Fill,
                size: Size::Part,
                visible: true,
                outer: Spacing::None,
                inner: Spacing::None,
                cross: Spacing::None,
                card: None,
            },
        ],
    };
    let r = resolve(&layout, window(), &Metrics::default(), &|_| Some(30.0));
    assert_eq!(rect(&layout, &r, "find"), Rect::from_min_max(pos2(0.0, H - 30.0), pos2(W, H)));
    assert_eq!(r.fill.bottom(), H - 32.0);
}

#[test]
fn only_sidebar_and_panes_paint_cards() {
    let layout = IslandLayout::default();
    let carded: Vec<_> = layout.regions.iter().filter(|r| r.card.is_some()).map(|r| r.id.as_str()).collect();
    assert_eq!(carded, ["sidebar", "panes"]);
    let panes = layout.fill().unwrap().card.unwrap();
    assert_eq!((panes.radius, panes.border, panes.focus), (Radius::Inner, Border::Pane, true));
    let sidebar = layout.regions.iter().find(|r| r.id == "sidebar").unwrap().card.unwrap();
    assert_eq!((sidebar.radius, sidebar.border, sidebar.fill), (Radius::Outer, Border::Chrome, Fill::Surface));
}

#[test]
fn island_style_picks_tokens() {
    let tokens = Tokens::default();
    let metrics = Metrics::default();
    let layout = IslandLayout::default();
    let pane = layout.fill().unwrap().card.unwrap();
    let idle = IslandStyle::of(&pane, &tokens, &metrics, false);
    assert_eq!((idle.fill, idle.border.color, idle.radius), (tokens.pane, tokens.border_pane, 8.0));
    let focused = IslandStyle::of(&pane, &tokens, &metrics, true);
    assert_eq!(focused.border.color, tokens.focus_border);
    assert_eq!(focused.border.width, 1.0);
    // A card without `focus` ignores focus.
    let sidebar = layout.regions.iter().find(|r| r.id == "sidebar").unwrap().card.unwrap();
    let style = IslandStyle::of(&sidebar, &tokens, &metrics, true);
    assert_eq!((style.fill, style.border.color, style.radius), (tokens.surface, tokens.border, 10.0));
    assert_eq!(style.fill_only().border, Stroke::NONE);
    assert_eq!(style.border_only().fill, Color32::TRANSPARENT);
}

#[test]
fn corner_helpers_round_one_side() {
    assert_eq!(top_corners(8.0), CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 });
    assert_eq!(left_corners(7.6), CornerRadius { nw: 8, ne: 0, sw: 8, se: 0 });
}

#[test]
fn layout_round_trips_through_json() {
    for layout in [
        IslandLayout::default(),
        standard(WorkspaceBarPosition::Left, true),
        IslandLayout::standard(Arrangement {
            workspaces: WorkspaceBarPosition::Right,
            slot: WorkspacesSlot::Top,
            sidebar_left: false,
            status_top: true,
        }),
    ] {
        let json = serde_json::to_string(&layout).unwrap();
        let back: IslandLayout = serde_json::from_str(&json).unwrap();
        assert_eq!(back, layout);
    }
}

#[test]
fn json_defaults_fill_in_omitted_fields() {
    let json = r#"{"regions":[
        {"id":"status","parts":["status-bar"],"edge":"top","size":{"fixed":28},"outer":"barGap"},
        {"id":"panes","edge":"fill","outer":"gap",
         "card":{"fill":"pane","border":"pane","radius":"inner","focus":true}}
    ]}"#;
    let layout: IslandLayout = serde_json::from_str(json).unwrap();
    let status = &layout.regions[0];
    assert!(status.visible);
    assert_eq!((status.inner, status.cross, status.card), (Spacing::None, Spacing::None, None));
    let r = run(&layout);
    assert_eq!(rect(&layout, &r, "status"), Rect::from_min_max(pos2(0.0, 4.0), pos2(W, 32.0)));
    assert_eq!(r.fill, Rect::from_min_max(pos2(8.0, 32.0), pos2(W - 8.0, H - 8.0)));
}

#[test]
fn json_names_are_camel_case() {
    let json = serde_json::to_value(IslandLayout::default()).unwrap();
    let status = &json["regions"][0];
    assert_eq!(status["outer"], "footerBottomGap");
    assert_eq!(status["edge"], "bottom");
    assert_eq!(status["size"]["fixed"], 28.0);
}
