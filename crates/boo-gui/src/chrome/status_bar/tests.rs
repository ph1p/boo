use super::text::truncate_middle;
use super::*;

#[test]
fn home_reads_as_a_tilde() {
    assert_eq!(display_path("/Users/a", "/Users/a"), "~");
    assert_eq!(display_path("/Users/a/dev/boo", "/Users/a/"), "~/dev/boo");
    assert_eq!(display_path("/Users/ab", "/Users/a"), "/Users/ab");
    assert_eq!(display_path("/tmp", ""), "/tmp");
}

#[test]
fn long_paths_lose_their_middle() {
    assert_eq!(truncate_middle("~/dev", 10), "~/dev");
    let cut = truncate_middle("~/dev/projects/boo/rust/crates", 13);
    assert_eq!(cut.chars().count(), 13);
    assert!(cut.starts_with("~/d"));
    assert_eq!(cut, "~/de…t/crates");
    assert!(cut.contains('…'));
    assert_eq!(truncate_middle("abc", 1), "…");
}

#[test]
fn the_branch_gives_way_before_the_folder() {
    // Room for everything: nothing shrinks.
    assert_eq!(fit_left(&[200.0, 150.0], Some(1), 400.0), vec![200.0, 150.0]);
    // Short of room, the branch shrinks first and the folder keeps its text.
    assert_eq!(fit_left(&[200.0, 150.0], Some(1), 250.0), vec![100.0, 150.0]);
    // The branch stops at its floor; then the folder shrinks to its own.
    assert_eq!(fit_left(&[200.0, 300.0], Some(1), 150.0), vec![MIN_OTHER, MIN_PATH]);
    assert_eq!(fit_left(&[200.0, 300.0], Some(1), 250.0), vec![MIN_OTHER, 250.0 - MIN_OTHER]);
}

#[test]
fn path_styles_match_swift() {
    let path = "~/projects/.config/boo/Sources";
    assert_eq!(styled_path(path, StatusBarPathStyle::Abbreviated), path);
    assert_eq!(styled_path(path, StatusBarPathStyle::LastComponent), "Sources");
    assert_eq!(styled_path(path, StatusBarPathStyle::Compact), "~/p/.c/b/Sources");
    assert_eq!(styled_path("/usr/local/bin", StatusBarPathStyle::Compact), "/u/l/bin");
    assert_eq!(styled_path("~", StatusBarPathStyle::LastComponent), "~");
    assert_eq!(styled_path("/", StatusBarPathStyle::Compact), "/");
}

#[test]
fn the_clock_follows_its_format() {
    // Fri 2021-04-30 14:05:09 (local).
    let local = 1_619_791_509;
    assert_eq!(clock_text(StatusBarClockFormat::HoursMinutes, local), "14:05");
    assert_eq!(clock_text(StatusBarClockFormat::HoursMinutesSeconds, local), "14:05:09");
    assert_eq!(clock_text(StatusBarClockFormat::TwelveHour, local), "2:05 PM");
    assert_eq!(clock_text(StatusBarClockFormat::DateTime, local), "Fri 30 14:05");
    assert_eq!(clock_text(StatusBarClockFormat::TwelveHour, local - 14 * 3600), "12:05 AM");
    // The next repaint lands on the next minute, or the next second.
    assert_eq!(until_tick(StatusBarClockFormat::HoursMinutes, 250, local), Duration::from_millis(50_750));
    assert_eq!(until_tick(StatusBarClockFormat::HoursMinutesSeconds, 250, local), Duration::from_millis(750));
}

#[test]
fn pane_info_counts_tabs_only_past_one() {
    assert_eq!(pane_info_text(1, 1), "1 pane");
    assert_eq!(pane_info_text(2, 3), "2 panes \u{2022} 3 tabs");
}

#[test]
fn shells_are_not_a_process_segment() {
    assert_eq!(shown_process(""), None);
    assert_eq!(shown_process("-zsh"), None);
    assert_eq!(shown_process("/bin/bash"), None);
    assert_eq!(shown_process("ssh"), None);
    for quiet in ["telnet", "docker", "kubectl", "podman", "mosh", "et"] {
        assert_eq!(shown_process(quiet), None, "{quiet}");
    }
    assert_eq!(shown_process("vim"), Some("vim"));
    assert_eq!(shown_process("/usr/local/bin/cargo"), Some("cargo"));
}

fn chip(key: &str, side: StatusSide, order: i32) -> Segment {
    Segment {
        key: key.into(),
        icon: None,
        text: String::new(),
        tooltip: String::new(),
        color: Color32::WHITE,
        side,
        order,
        click: Click::None,
    }
}

fn keys(segments: &[Segment], side: StatusSide) -> Vec<&str> {
    segments.iter().filter(|s| s.side == side).map(|s| s.key.as_str()).collect()
}

#[test]
fn the_default_layout_puts_the_lowest_right_order_at_the_edge() {
    let segments = vec![
        chip("pane-info", StatusSide::Right, PANE_INFO_ORDER),
        chip("process", StatusSide::Left, PROCESS_ORDER),
        chip("ports", StatusSide::Right, PORTS_ORDER),
        chip("environment", StatusSide::Left, ENVIRONMENT_ORDER),
        chip("time", StatusSide::Right, TIME_ORDER),
    ];
    let (defaults, out) = arranged(segments, &[], &Layout::default());
    assert_eq!(keys(&out, StatusSide::Left), ["environment", "process"]);
    assert_eq!(keys(&out, StatusSide::Right), ["ports", "pane-info", "time"]);
    // The folder is not shown but keeps its default slot.
    assert_eq!(defaults, status_layout::built_in_defaults());
}

#[test]
fn a_saved_layout_moves_chips_across_sides() {
    let segments = vec![
        chip("path", StatusSide::Left, PATH_ORDER),
        chip("process", StatusSide::Left, PROCESS_ORDER),
        chip("time", StatusSide::Right, TIME_ORDER),
    ];
    let layout = Layout {
        left: vec!["process".to_string()],
        right: vec!["time".to_string(), "path".to_string()],
        hidden: Vec::new(),
    };
    let (_, out) = arranged(segments, &[], &layout);
    assert_eq!(keys(&out, StatusSide::Left), ["process"]);
    assert_eq!(keys(&out, StatusSide::Right), ["time", "path"]);
}

#[test]
fn hidden_segments_leave_the_bar_but_not_the_defaults() {
    let segments = vec![
        chip("plugin/git/0", StatusSide::Left, 10),
        chip("path", StatusSide::Left, PATH_ORDER),
        chip("ipc/build", StatusSide::Right, 1990),
    ];
    let layout = Layout { hidden: vec!["path".into(), "ipc/build".into()], ..Layout::default() };
    let (defaults, out) = arranged(segments, &[], &layout);
    assert_eq!(keys(&out, StatusSide::Left), ["plugin/git/0"]);
    assert!(keys(&out, StatusSide::Right).is_empty());
    assert_eq!(defaults.left, ["environment", "plugin/git/0", "path", "process"]);
    assert_eq!(defaults.right, ["ipc/build", "ports", "pane-info", "time"]);
}

fn known(key: &str, name: &str, left: bool, order: i32) -> (StatusEntry, i32) {
    (StatusEntry { key: key.into(), name: name.into(), icon: Some(Icon::GitBranch), left }, order)
}

#[test]
fn the_catalog_names_every_segment_in_default_order() {
    let defaults = Arrangement { left: vec!["path".into(), "plugin/git/branch".into()], right: vec!["ipc/x".into()] };
    let items = catalog(&defaults, &[known("plugin/git/branch", "Git Branch", true, 15)]);
    let expected = [("path", "Folder", true), ("plugin/git/branch", "Git Branch", true), ("ipc/x", "ipc/x", false)];
    let names: Vec<(&str, &str, bool)> = items.iter().map(|e| (e.key.as_str(), e.name.as_str(), e.left)).collect();
    assert_eq!(names, expected);
    assert_eq!(items[1].icon, Some(Icon::GitBranch));
}

#[test]
fn known_items_keep_their_slot_while_they_show_nothing() {
    let segments = vec![chip("path", StatusSide::Left, PATH_ORDER)];
    let known =
        [known("plugin/git/branch", "Git Branch", true, 15), known("plugin/docker/containers", "Docker", false, 10)];
    let (defaults, out) = arranged(segments, &known, &Layout::default());
    assert_eq!(keys(&out, StatusSide::Left), ["path"]);
    assert_eq!(defaults.left, ["environment", "plugin/git/branch", "path", "process"]);
    assert!(defaults.right.contains(&"plugin/docker/containers".to_string()));
}

#[test]
fn a_named_item_keys_by_its_id_not_its_position() {
    let theme = crate::plugin_host::theme_from(&crate::palette::Palette::default());
    let mut item = StatusItem::new("CPU 5%").named("cpu", "CPU Usage");
    item.plugin = "system-info".into();
    assert_eq!(plugin_segment(3, item, &theme).key, "plugin/system-info/cpu");
    let mut item = StatusItem::new("x");
    item.plugin = "debug".into();
    assert_eq!(plugin_segment(2, item, &theme).key, "plugin/debug/2");
}

#[test]
fn the_menu_checks_the_shown_segments_and_ends_with_customize() {
    let arrangement = Arrangement { left: vec!["path".into()], right: vec!["time".into()] };
    let layout = Layout { hidden: vec!["time".into()], ..Layout::default() };
    let (_, actions) = bar_menu(&arrangement, &layout, &std::collections::HashMap::new()).finish();
    let expected = [BarAction::Toggle("path".into()), BarAction::Toggle("time".into()), BarAction::Customize];
    assert_eq!(actions, expected);
}

#[test]
fn a_connection_chip_names_the_kind_and_target() {
    let theme = crate::plugin_host::theme_from(&crate::palette::Palette::default());
    let ssh = RemoteSessionType::Ssh { host: "box".into(), alias: None };
    let segment = connection_segment(&ssh, &theme);
    assert_eq!(segment.key, "environment");
    assert!(segment.text.ends_with("ssh: box"));
    assert_eq!(segment.side, StatusSide::Left);
}
#[test]
fn plugin_items_keep_how_they_click() {
    let theme = crate::plugin_host::theme_from(&crate::palette::Palette::default());
    let mut item = StatusItem::new("main").popover("branches").icon(Icon::GitBranch);
    item.plugin = "git-panel".into();
    let segment = plugin_segment(0, item, &theme);
    assert_eq!(segment.click, Click::Popover { plugin: "git-panel".into(), key: "branches".into() });
    assert_eq!(segment.icon, Some(Icon::GitBranch));
    let segment = plugin_segment(1, StatusItem::new("x").on_click("a.b"), &theme);
    assert_eq!(segment.click, Click::Command("a.b".into()));
}

#[test]
fn a_leading_icon_glyph_moves_to_the_icon_slot() {
    let theme = crate::plugin_host::theme_from(&crate::palette::Palette::default());
    let segment = plugin_segment(0, StatusItem::new(format!("{} 5", Icon::Bug)), &theme);
    assert_eq!((segment.icon, segment.text.as_str()), (Some(Icon::Bug), "5"));
    let segment = plugin_segment(1, StatusItem::new("main"), &theme);
    assert_eq!((segment.icon, segment.text.as_str()), (None, "main"));
}

#[test]
fn a_port_names_the_workspace_it_was_started_in() {
    let shell = |pid: i32, workspace: &str| TerminalShell { tab: Id::new(), pid, workspace: workspace.into() };
    let shells = [shell(10, "web"), shell(20, "db")];
    let server = |port, shell| PortServer { port, pid: 99, process: "node".into(), shell };
    // A server of a terminal that closed meanwhile has no pane to go to.
    let found = listening(vec![server(3000, 20), server(5173, 30)], &shells);
    assert_eq!(found, [Listening { server: server(3000, 20), shell: shells[1].clone() }]);
    let ctx = egui::Context::default();
    let action = port_action(PortAction::Show(found[0].shell.tab), &ctx);
    assert!(matches!(action, Some(ChromeAction::ShowTab(tab)) if tab == shells[1].tab));
}
