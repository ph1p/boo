use super::context::to_color;
use super::*;
use boo_plugin::style::Size;

#[test]
fn plugin_shortcuts_honour_overrides() {
    assert_eq!(effective_spec("git.pull", Some("Primary+L"), None), Some("Primary+L"));
    assert_eq!(effective_spec("git.pull", Some("Primary+L"), Some("Primary+K")), Some("Primary+K"));
    assert_eq!(effective_spec("git.pull", Some("Primary+L"), Some("")), None);
    assert_eq!(effective_spec("git.pull", None, Some("Primary+K")), Some("Primary+K"));
    assert_eq!(effective_spec("git.pull", None, None), None);
    // The keymap owns app.* overrides.
    assert_eq!(effective_spec("app.x", Some("Primary+L"), Some("")), Some("Primary+L"));
}

#[test]
fn switcher_tabs_shrink_before_they_overflow() {
    // Room for all at full width.
    let wide = switcher(300.0, 9, Some(0));
    assert_eq!(wide, Switcher { shown: (0..9).collect(), cell: TAB_CELL_WIDTH, overflow: false });
    // Narrower: every tab still has a cell, a smaller one.
    let snug = switcher(9.0 * TAB_CELL_MIN, 9, Some(0));
    assert!(!snug.overflow && snug.shown.len() == 9);
    assert_eq!(snug.cell, TAB_CELL_MIN);
    // The narrowest sidebar: the rest goes behind "…", nothing spills.
    let narrow = switcher(Size::SIDEBAR_MIN - 2.0 * Space::XS, 9, Some(0));
    assert!(narrow.overflow);
    assert_eq!(narrow.shown, (0..7).collect::<Vec<_>>());
    assert!(narrow.cell >= TAB_CELL_MIN);
    assert!((narrow.shown.len() + 1) as f32 * narrow.cell <= Size::SIDEBAR_MIN - 2.0 * Space::XS);
}

#[test]
fn the_selected_tab_keeps_its_cell() {
    let layout = switcher(4.0 * TAB_CELL_MIN, 9, Some(7));
    assert_eq!(layout.shown, vec![0, 1, 7]);
    assert!(layout.overflow);
    // A selected tab that fits stays where it is.
    assert_eq!(switcher(4.0 * TAB_CELL_MIN, 9, Some(1)).shown, vec![0, 1, 2]);
    // No room at all: one tab and the "…".
    assert_eq!(switcher(0.0, 3, Some(2)).shown, vec![2]);
    assert_eq!(switcher(100.0, 0, None).shown, Vec::<usize>::new());
}

/// The chrome metrics and the style scale
/// name the same numbers; one must not drift from the other.
#[test]
fn chrome_metrics_match_the_style_scale() {
    use boo_app::themes::chrome::metrics as m;
    use boo_plugin::style::Size;
    assert_eq!(m::GAP, Space::GAP);
    assert_eq!(m::BAR_GAP, Space::BAR_GAP);
    assert_eq!(m::HEADER_BOTTOM_GAP, Space::HEADER_BOTTOM_GAP);
    assert_eq!(m::FOOTER_TOP_GAP, Space::FOOTER_TOP_GAP);
    assert_eq!(m::FOOTER_BOTTOM_GAP, Space::FOOTER_BOTTOM_GAP);
    assert_eq!(m::CONTENT_INSET, Space::CONTENT_INSET);
    assert_eq!(m::RADIUS, boo_plugin::style::Radius::ISLAND);
    assert_eq!(m::INNER_RADIUS, boo_plugin::style::Radius::INNER);
    assert_eq!(m::CONTROL_RADIUS, boo_plugin::style::Radius::CONTROL);
    assert_eq!(m::CLOSE_BUTTON_SIZE, Size::CLOSE);
}

#[test]
fn diff_reports_focus_cwd_and_process() {
    let a = TerminalContext::local("/a");
    let mut b = a.clone();
    assert!(diff(&a, &b).is_empty());
    b.cwd = "/b".into();
    b.process = "vim".into();
    let tab = a.tab.unwrap();
    assert_eq!(
        diff(&a, &b),
        vec![
            PluginEvent::CwdChanged { tab, cwd: "/b".into() },
            PluginEvent::ProcessChanged { tab, process: "vim".into() }
        ]
    );
    let c = TerminalContext::local("/b");
    let events = diff(&b, &c);
    assert!(events.iter().any(|e| matches!(e, PluginEvent::FocusChanged { .. })));
}

#[test]
fn theme_follows_the_palette() {
    let theme = theme_from(&Palette::dark());
    assert!(theme.dark);
    assert_eq!(theme.red, to_color(Palette::dark().get(1)));
    assert_eq!(theme.background, to_color(Palette::dark().background()));
    assert_ne!(theme.text, theme.background);
    let light = Palette::from_theme(boo_app::themes::find("Boo Light"));
    assert!(!theme_from(&light).dark);
}

#[test]
fn a_file_opened_beside_the_terminal_keeps_the_context() {
    let mut ws = Workspace::new("/work", Default::default());
    let pane_id = ws.active_pane_id();
    let pane = ws.pane_mut(pane_id).unwrap();
    let terminal = pane.tabs()[0].id;
    pane.add_tab_of(ContentType::Editor, "/tmp/boo/main.rs", None);
    pane.set_active_tab(1);
    let context = terminal_context(&ws, Some(terminal));
    assert_eq!(context.tab, Some(terminal));
    assert_eq!(context.cwd, "/work");
    // With no terminal before, the pane's terminal is still the one.
    assert_eq!(terminal_context(&ws, None).tab, Some(terminal));
}
