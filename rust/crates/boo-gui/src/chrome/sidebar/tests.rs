use boo_core::settings::{AppSettings, MemoryStore};
use boo_plugin::style::Size;
use eframe::egui::{pos2, Rect};

use super::*;

#[test]
fn clamps_open_widths() {
    assert_eq!(clamp_width(100.0), Size::SIDEBAR_MIN);
    assert_eq!(clamp_width(300.0), 300.0);
    assert_eq!(clamp_width(900.0), Size::SIDEBAR_MAX);
    assert_eq!(clamp_width(f32::NAN), Size::SIDEBAR_DEFAULT);
    assert_eq!(clamp_width(f32::INFINITY), Size::SIDEBAR_DEFAULT);
}

#[test]
fn a_narrow_drag_snaps_to_collapsed() {
    assert_eq!(drag_width(Size::SIDEBAR_SNAP - 1.0), Width::Collapsed);
    assert_eq!(drag_width(-40.0), Width::Collapsed);
    assert_eq!(drag_width(f32::NAN), Width::Collapsed);
    // Between the snap and the minimum: open at the minimum.
    assert_eq!(drag_width(Size::SIDEBAR_SNAP), Width::Open(Size::SIDEBAR_MIN));
    assert_eq!(drag_width(180.0), Width::Open(Size::SIDEBAR_MIN));
    assert_eq!(drag_width(320.0), Width::Open(320.0));
    assert_eq!(drag_width(1000.0), Width::Open(Size::SIDEBAR_MAX));
}

#[test]
fn dragging_toward_the_panes_widens() {
    // Left sidebar: the panes are to the right.
    assert_eq!(dragged_width(260.0, 300.0, 340.0, true), 300.0);
    assert_eq!(dragged_width(260.0, 300.0, 250.0, true), 210.0);
    // Right sidebar: the panes are to the left.
    assert_eq!(dragged_width(260.0, 700.0, 660.0, false), 300.0);
    assert_eq!(dragged_width(260.0, 700.0, 750.0, false), 210.0);
}

#[test]
fn dragging_back_out_reopens() {
    let collapsed = drag_width(dragged_width(260.0, 300.0, 150.0, true));
    assert_eq!(collapsed, Width::Collapsed);
    let reopened = drag_width(dragged_width(260.0, 300.0, 260.0, true));
    assert_eq!(reopened, Width::Open(220.0));
}

#[test]
fn the_handle_sits_in_the_gap_facing_the_panes() {
    let sidebar = Rect::from_min_max(pos2(8.0, 40.0), pos2(268.0, 600.0));
    let left = handle_rect(sidebar, true, 8.0);
    assert_eq!(left.center().x, 272.0);
    assert_eq!(left.width(), Size::RESIZE_HANDLE);
    assert_eq!((left.top(), left.bottom()), (40.0, 600.0));
    let sidebar = Rect::from_min_max(pos2(732.0, 40.0), pos2(992.0, 600.0));
    let right = handle_rect(sidebar, false, 8.0);
    assert_eq!(right.center().x, 728.0);
}

#[test]
fn collapsed_extents() {
    assert_eq!(Collapsed::Hidden.extent(), 0.0);
    assert_eq!(Collapsed::Rail.extent(), Size::SIDEBAR_RAIL);
}

#[test]
fn hiding_never_turns_the_sidebar_into_a_rail() {
    use boo_core::settings::WorkspacesSlot;
    for slot in [WorkspacesSlot::Titlebar, WorkspacesSlot::Sidebar, WorkspacesSlot::Rail, WorkspacesSlot::Top] {
        assert_eq!(collapsed_for(slot), Collapsed::Hidden, "{slot:?}");
    }
}

#[test]
fn the_width_setting_defaults_to_the_style_default() {
    let settings = AppSettings::new(MemoryStore::new(), None, "/Users/me");
    assert_eq!(settings.sidebar_width() as f32, Size::SIDEBAR_DEFAULT);
}

#[test]
fn the_constants_order() {
    const { assert!(Size::SIDEBAR_RAIL < Size::SIDEBAR_SNAP) };
    const { assert!(Size::SIDEBAR_SNAP < Size::SIDEBAR_MIN) };
    const { assert!(Size::SIDEBAR_MIN <= Size::SIDEBAR_DEFAULT && Size::SIDEBAR_DEFAULT <= Size::SIDEBAR_MAX) };
}

#[test]
fn agents_panel_is_always_in_the_strip_and_apart_from_the_plugin_tab() {
    let ids: Vec<&str> = standard_panels().iter().map(|p| p.id()).collect();
    #[cfg(feature = "sidebar-agents")]
    assert!(ids.contains(&AGENTS_PANEL), "listed with no agent running: nothing else would ever reveal it");
    #[cfg(not(feature = "sidebar-agents"))]
    assert!(ids.is_empty());
    // The Agents plugin's tab is `agents`; the strip tells tabs apart by id.
    assert_ne!(AGENTS_PANEL, "agents");
    let mut seen = std::collections::HashSet::new();
    assert!(ids.iter().all(|id| seen.insert(*id)));
    let mut registry = boo_plugin::Registry::new();
    crate::plugins::register(&mut registry);
    let plugins = PluginHost::new(registry);
    assert!(plugins.panels().iter().all(|m| m.id != AGENTS_PANEL), "no plugin panel shares the built-in id");
}

/// The sidebar of a first run: every plugin registered, no agent running,
/// nothing picked. The agents list icon is there, not selected. At its default width, and at its
/// narrowest (`narrow-sidebar-*`), where the switcher must still fit.
/// `#[ignore]`d: needs a GPU.
#[test]
#[ignore]
fn first_run_sidebar_snapshots() {
    use super::super::snapshot::{self, Shot};
    let model = snapshot::model();
    assert!(model.agents.is_empty());
    let shots = [("first-run", Size::SIDEBAR_DEFAULT), ("narrow", Size::SIDEBAR_MIN)];
    for ((theme, tag), (prefix, width)) in
        [("Boo Dark", "dark"), ("Boo Light", "light")].into_iter().flat_map(|t| shots.map(|s| (t, s)))
    {
        let mut registry = boo_plugin::Registry::new();
        crate::plugins::register(&mut registry);
        let mut plugins = PluginHost::new(registry);
        let mut sidebar = Sidebar::new(standard_panels());
        let mut started = false;
        let size = eframe::egui::vec2(width + 16.0, 520.0);
        let shot = Shot { name: &format!("{prefix}-sidebar-{tag}"), theme, size, pointer: None };
        let path = shot.render(&model, |ui, cx| {
            if !std::mem::replace(&mut started, true) {
                plugins.begin_frame(cx.core, ui.ctx(), &cx.model.ws, &crate::palette::Palette::default());
            }
            let rect = Rect::from_min_size(pos2(8.0, 8.0), size - eframe::egui::vec2(16.0, 16.0));
            ui.painter().rect_filled(rect, boo_plugin::style::Radius::ISLAND, cx.tokens.surface);
            let _ = sidebar.show(ui, rect, cx, &mut plugins);
        });
        assert_eq!(plugins.selected_panel(), None, "nothing picked on a first run");
        eprintln!("{}", path.display());
    }
}

/// The built-in agents list, empty and with agents in every state.
/// `#[ignore]`d: needs a GPU.
#[test]
#[ignore]
fn agents_list_snapshots() {
    use boo_core::agents::State;

    use super::super::snapshot::{self, Shot};
    use crate::workspaces::{AgentRow, WorkspaceInfo};

    let empty = snapshot::model();
    let mut full = snapshot::model();
    let tabs: Vec<boo_core::Id> = (0..4).map(|_| boo_core::Id::new()).collect();
    full.workspaces = vec![WorkspaceInfo {
        id: boo_core::Id::new(),
        name: "boo".into(),
        color: None,
        pinned: false,
        branch: None,
        panes: 1,
        tabs: tabs.clone(),
        folder: "/tmp".into(),
    }];
    full.active = Some(0);
    let rows = [
        ("t1", "claude", State::Working, false, "Edit · sidebar.rs"),
        ("t2", "codex", State::NeedsInput, true, "Run cargo test?"),
        ("t3", "review", State::Done, false, "Finished: 3 findings"),
        ("t4", "claude", State::Error, false, ""),
    ];
    full.agents = std::sync::Arc::new(
        tabs.iter()
            .zip(rows)
            .map(|(tab, (handle, name, state, attention, detail))| AgentRow {
                tab: *tab,
                handle: handle.into(),
                name: name.into(),
                state,
                attention,
                detail: detail.into(),
            })
            .collect(),
    );
    for (theme, tag) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
        // The full list with the pointer on the grip: its bar is in.
        let grip = Some(pos2(8.0 + Size::SIDEBAR_DEFAULT / 2.0, 12.0));
        for (prefix, model, pointer) in [("agents-list-empty", &empty, None), ("agents-list", &full, grip)] {
            let mut registry = boo_plugin::Registry::new();
            crate::plugins::register(&mut registry);
            let mut plugins = PluginHost::new(registry);
            let mut sidebar = Sidebar::new(standard_panels());
            let mut started = false;
            let size = eframe::egui::vec2(Size::SIDEBAR_DEFAULT + 16.0, 420.0);
            let shot = Shot { name: &format!("{prefix}-{tag}"), theme, size, pointer };
            let path = shot.render(model, |ui, cx| {
                if !std::mem::replace(&mut started, true) {
                    plugins.begin_frame(cx.core, ui.ctx(), &cx.model.ws, &crate::palette::Palette::default());
                    plugins.select_panel(AGENTS_PANEL);
                }
                let rect = Rect::from_min_size(pos2(8.0, 8.0), size - eframe::egui::vec2(16.0, 16.0));
                ui.painter().rect_filled(rect, boo_plugin::style::Radius::ISLAND, cx.tokens.surface);
                let _ = sidebar.show(ui, rect, cx, &mut plugins);
            });
            eprintln!("{}", path.display());
        }
    }
}
