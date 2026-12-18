use super::*;
use crate::content::ContentType;
use crate::pane::WorkspaceColor;
use crate::status_layout;
use crate::workspace::{EffectiveSettings, Rgb, WorkspaceSettings};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{fs, io};

fn memory() -> AppSettings<MemoryStore> {
    AppSettings::new(MemoryStore::new(), None, "/Users/me")
}

/// A fresh folder under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("boo-settings-test-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn with_file(dir: &TempDir) -> AppSettings<MemoryStore> {
    AppSettings::new(MemoryStore::new(), Some(dir.file("settings.json")), "/Users/me")
}

fn file_json(dir: &TempDir) -> Value {
    serde_json::from_slice(&fs::read(dir.file("settings.json")).expect("file written")).expect("json")
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn int_enums_round_trip_raw_values() {
    assert_eq!(SidebarPosition::try_from(1), Ok(SidebarPosition::Right));
    assert_eq!(SidebarPosition::try_from(2), Err(2));
    assert_eq!(TabOverflowMode::try_from(2), Ok(TabOverflowMode::Vertical));
    assert_eq!(WorkspaceBarPosition::Top.raw(), 1);
    for style in CursorStyle::ALL {
        assert_eq!(CursorStyle::from_raw(style.raw()), Some(*style));
    }
    assert_eq!(WindowMaterial::from_stored(2), WindowMaterial::Vibrancy);
    assert_eq!(WindowMaterial::from_stored(0), WindowMaterial::Off);
    assert_eq!(StatusBarClockFormat::TwelveHour.date_format(), "h:mm a");
}

#[test]
fn string_enums_and_aliases() {
    assert_eq!(MarkdownOpenMode::TerminalEditor.raw(), "editor");
    assert_eq!(MarkdownOpenMode::MultiContent.normalized(), MarkdownOpenMode::BuiltInEditor);
    assert_eq!(TextOpenMode::MultiContent.normalized(), TextOpenMode::Editor);
    assert_eq!(LinkTarget::from_raw("monaco"), Some(LinkTarget::Editor));
    assert_eq!(serde_json::from_str::<LinkTarget>("\"monaco\"").ok(), Some(LinkTarget::Editor));
    assert_eq!(serde_json::to_string(&LinkTarget::Editor).ok().as_deref(), Some("\"editor\""));
    assert!(serde_json::from_str::<LinkTarget>("\"vim\"").is_err());
    assert_eq!(ExternalEditorPreset::Xcode.template(), Some("/usr/bin/xed -l {line} {path}"));
    assert_eq!(ExternalEditorPreset::Custom.template(), None);
}

#[test]
fn cursor_style_profile_values() {
    assert_eq!(CursorStyle::from_profile_value("Outline"), Some(CursorStyle::BlockOutline));
    assert_eq!(CursorStyle::from_profile_value("BEAM"), Some(CursorStyle::Beam));
    assert_eq!(CursorStyle::from_profile_value("bar"), None);
}

#[test]
fn coercion_follows_user_defaults() {
    assert!(coerce_bool(&json!("YES")));
    assert!(coerce_bool(&json!(2)));
    assert!(!coerce_bool(&json!("nope")));
    assert_eq!(coerce_integer(&json!(3.9)), 3);
    assert_eq!(coerce_integer(&json!("42")), 42);
    assert_eq!(coerce_integer(&json!(true)), 1);
    assert_eq!(coerce_double(&json!("1.5")), 1.5);
    assert_eq!(exact_integer(&json!(5.0)), Some(5));
    assert_eq!(exact_integer(&json!(5.5)), None);
    assert_eq!(exact_integer(&json!("5")), None);
}

#[test]
fn defaults_when_unset() {
    let s = memory();
    assert_eq!(s.font_size(), 13.0);
    assert_eq!(s.font_name(), "SF Mono");
    assert_eq!(s.theme_name(), "Boo Dark");
    assert_eq!(s.chrome_contrast(), ChromeContrast::Balanced);
    assert_eq!(s.interface_size(), InterfaceSize::Medium);
    assert_eq!(s.default_folder(), "/Users/me");
    assert_eq!(s.undo_close_seconds(), 10);
    assert_eq!(s.history_retention_days(), 365);
    assert_eq!(s.history_ignore_pattern(), DEFAULT_HISTORY_IGNORE_PATTERN);
    assert_eq!(s.recording_idle_time_limit(), 2.0);
    assert_eq!(s.recording_file_name_template(), "{date}-{time}-{title}");
    assert_eq!(s.remote_control_port(), 8899);
    assert_eq!(s.tmux_mode(), TmuxMode::Ask);
    assert_eq!(s.notify_min_command_seconds(), 10);
    assert_eq!(s.default_tab_type(), ContentType::Terminal);
    assert_eq!(s.default_profile(), None);
    assert!(!s.show_hidden_files() && s.explorer_icons_enabled());
    assert_eq!(s.explorer_navigation_mode(), ExplorerNavigationMode::Browse);
}

#[test]
fn clamps_and_coerced_reads() {
    let mut s = memory();
    s.put("undoCloseSeconds", json!(500));
    assert_eq!(s.undo_close_seconds(), 60);
    s.set_undo_close_seconds(-3);
    assert_eq!(s.integer("undoCloseSeconds"), 0);
    s.put("remoteControlPort", json!(80));
    assert_eq!(s.remote_control_port(), 8899);
    s.put("notifyMinCommandSeconds", json!(2.5));
    assert_eq!(s.notify_min_command_seconds(), 10, "as? Int rejects a fraction");
    s.put("cursorStyle", json!(9));
    assert_eq!(s.cursor_style(), CursorStyle::Block);
    s.put("windowMaterial", json!(2));
    assert_eq!(s.window_material(), WindowMaterial::Vibrancy);
    s.set_status_bar_branch_max_length(200);
    assert_eq!(s.status_bar_branch_max_length(), 80);
    s.put("recordingFileNameTemplate", json!("  "));
    assert_eq!(s.recording_file_name_template(), DEFAULT_RECORDING_TEMPLATE);
    s.set_tmux_mode(TmuxMode::Always);
    s.set_tmux_integration(false);
    assert_eq!(s.tmux_mode(), TmuxMode::Never);
    s.set_default_profile(Some("Prod"));
    assert_eq!(s.default_profile().as_deref(), Some("Prod"));
    s.set_default_profile(None);
    assert_eq!(s.object("defaultProfile"), Some(json!("")));
}

#[test]
fn one_font_everywhere_overrides_names() {
    let mut s = memory();
    s.set_font_name("Menlo");
    s.set_editor_font_name("Fira Code");
    assert_eq!(s.editor_font().name, "Fira Code");
    s.set_use_one_font_everywhere(true);
    assert_eq!(s.editor_font(), Font { name: "Menlo".into(), size: 13.0 });
    assert_eq!(s.effective_sidebar_font_name(), "Menlo");
    assert_eq!(s.effective_app_font_name(), "Menlo");
}

#[test]
fn layout_positions_default_and_round_trip() {
    let mut s = memory();
    assert_eq!(s.sidebar_position(), SidebarPosition::Right);
    assert_eq!(s.workspace_bar_position(), WorkspaceBarPosition::Top);
    assert_eq!(s.sidebar_tab_bar_position(), SidebarTabBarPosition::Bottom);
    assert_eq!(s.sidebar_density(), SidebarDensity::Comfortable);
    assert!(!s.sidebar_default_hidden());
    s.set_sidebar_position(SidebarPosition::Left);
    s.set_workspace_bar_position(WorkspaceBarPosition::Right);
    assert_eq!(s.sidebar_position(), SidebarPosition::Left);
    assert_eq!(s.workspace_bar_position(), WorkspaceBarPosition::Right);
    s.set_sidebar_default_hidden(true);
    assert!(s.sidebar_default_hidden());
}

#[test]
fn workspaces_slot_defaults_to_titlebar_and_ignores_unknown_values() {
    let mut s = memory();
    assert_eq!(s.workspaces_slot(), WorkspacesSlot::Titlebar);
    s.set_workspaces_slot(WorkspacesSlot::Sidebar);
    assert_eq!(s.workspaces_slot(), WorkspacesSlot::Sidebar);
    // The retired rail is the sidebar panel, drawn narrow.
    s.put("workspacesSlot", json!("rail"));
    assert_eq!(s.workspaces_slot(), WorkspacesSlot::Sidebar);
    // The retired top bar becomes the title bar.
    s.put("workspacesSlot", json!("top"));
    assert_eq!(s.workspaces_slot(), WorkspacesSlot::Titlebar);
    // A value written by a newer build, or a wrong type, falls back to the default.
    s.put("workspacesSlot", json!("floating"));
    assert_eq!(s.workspaces_slot(), WorkspacesSlot::Titlebar);
    s.put("workspacesSlot", json!(3));
    assert_eq!(s.workspaces_slot(), WorkspacesSlot::Titlebar);
    s.put("workspacesSlot", json!("titlebar"));
    assert_eq!(s.workspaces_slot(), WorkspacesSlot::Titlebar);
}

#[test]
fn sidebar_dock_column_defaults_to_the_edge() {
    let mut s = memory();
    assert_eq!(s.sidebar_dock_column(), 0);
    s.set_sidebar_dock_column(2);
    assert_eq!(s.sidebar_dock_column(), 2);
    // The old key keeps its own meaning.
    assert_eq!(s.workspace_bar_position(), WorkspaceBarPosition::Top);
}

#[test]
fn sidebar_scope_migrates_from_per_workspace_toggle() {
    let mut s = memory();
    assert!(!s.sidebar_per_workspace_state());
    assert_eq!(s.sidebar_state_scope(), SidebarStateScope::Window);
    s.put("sidebarPerWorkspaceState", json!(true));
    assert_eq!(s.sidebar_state_scope(), SidebarStateScope::Workspace);
    s.set_sidebar_state_scope(SidebarStateScope::Tab);
    assert_eq!(s.sidebar_state_scope(), SidebarStateScope::Tab);
    assert!(s.bool_or("sidebarPerWorkspaceState", false));
    s.set_sidebar_per_workspace_state(true);
    assert_eq!(s.sidebar_state_scope(), SidebarStateScope::Tab, "unchanged toggle keeps the tab scope");
    s.set_sidebar_state_scope(SidebarStateScope::Window);
    assert!(!s.bool_or("sidebarPerWorkspaceState", true));
}

#[test]
fn quick_terminal_height_clamps() {
    let mut s = memory();
    assert_eq!(s.quick_terminal_height(), 0.4);
    s.set_quick_terminal_height(2.0);
    assert_eq!(s.quick_terminal_height(), 0.9);
    s.set_quick_terminal_height(0.0);
    assert_eq!(s.quick_terminal_height(), 0.2);
}

#[test]
fn remember_sidebar_defaults_saves_only_changes() {
    let dir = TempDir::new();
    let mut s = with_file(&dir);
    s.remember_sidebar_defaults(Some(false), Some(260.0));
    assert!(!dir.file("settings.json").exists(), "nothing changed, nothing saved");
    s.remember_sidebar_defaults(Some(true), Some(300.0));
    assert_eq!(file_json(&dir)["sidebarWidth"], json!(300));
    assert_eq!(file_json(&dir)["sidebarDefaultHidden"], json!(true));
}

#[test]
fn effective_settings_use_global_values() {
    let mut s = memory();
    s.set_sidebar_position(SidebarPosition::Left);
    s.set_tab_overflow_mode(TabOverflowMode::Wrap);
    let resolved = s.effective_settings(None);
    assert_eq!(resolved, EffectiveSettings::resolve(None, SidebarPosition::Left, TabOverflowMode::Wrap));
}

#[test]
fn vertical_tabs_take_the_workspace_side_over_the_global_one() {
    let mut s = memory();
    assert_eq!(s.effective_vertical_tab_side(None), VerticalTabSide::Left);
    s.set_vertical_tab_side(VerticalTabSide::Right);
    assert_eq!(s.effective_vertical_tab_side(None), VerticalTabSide::Right);
    let left = WorkspaceSettings { vertical_tab_side: Some(0), ..Default::default() };
    assert_eq!(s.effective_vertical_tab_side(Some(&left)), VerticalTabSide::Left);
    let unknown = WorkspaceSettings { vertical_tab_side: Some(7), ..Default::default() };
    assert_eq!(s.effective_vertical_tab_side(Some(&unknown)), VerticalTabSide::Right);
}

#[test]
fn status_bar_segments_route_to_their_toggle() {
    let mut s = memory();
    s.set_status_bar_segment("time", true);
    assert!(!s.status_bar_show_time());
    assert!(s.is_status_bar_segment_hidden("time"));
    assert!(s.status_bar_hidden_segments().is_empty());
    s.set_status_bar_segment("kube", true);
    assert_eq!(s.status_bar_hidden_segments(), ["kube"]);
    assert!(s.is_status_bar_segment_hidden("kube"));
    s.set_status_bar_segment("kube", false);
    assert!(s.status_bar_hidden_segments().is_empty());
    s.set_status_bar_segment("path", true);
    assert!(s.is_status_bar_segment_hidden("path"));
    assert_eq!(s.plugin_value("file-tree-local", "showPath"), None, "the explorer header keeps its own toggle");
    s.set_status_bar_segment("environment", true);
    assert!(!s.status_bar_show_connection());
    s.set_status_bar_show_connection(true);
    assert!(!s.is_status_bar_segment_hidden("environment"));
    assert_eq!(s.status_bar_layout().hidden, ["time", "path"]);
}

#[test]
fn status_bar_order_and_reset() {
    let mut s = memory();
    s.set_status_bar_order(&strings(&["path"]), &strings(&["time"]));
    assert_eq!(s.status_bar_left_order(), ["path"]);
    assert_eq!(s.status_bar_right_order(), ["time"]);
    s.set_status_bar_segment("ports", true);
    s.reset_status_bar_layout();
    assert!(s.status_bar_left_order().is_empty() && s.status_bar_right_order().is_empty());
    assert!(!s.is_status_bar_segment_hidden("ports"));
}

#[test]
fn status_bar_layout_round_trips_through_the_settings_file() {
    let dir = TempDir::new();
    let mut s = with_file(&dir);
    s.set_status_bar_order(&strings(&["time"]), &strings(&["path"]));
    s.set_status_bar_segment("kube", true);
    let text = fs::read_to_string(dir.file("settings.json")).expect("read");
    assert!(text.contains("\"statusBarLayout\""));
    // The older keys follow, for the Swift app.
    let file: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(file["statusBarLeftOrder"], json!(["time"]));
    assert_eq!(file["statusBarHiddenSegments"], json!(["kube"]));
    let reopened = AppSettings::open(MemoryStore::new(), Some(dir.file("settings.json")), "/Users/me");
    assert_eq!(reopened.status_bar_layout(), s.status_bar_layout());
}

#[test]
fn status_bar_layout_migrates_the_older_keys_once() {
    let mut store = MemoryStore::new();
    store.set("statusBarLeftOrder", json!(["path", "environment"]));
    store.set("statusBarRightOrder", json!(["time"]));
    store.set("statusBarHiddenSegments", json!(["kube"]));
    store.set("statusBarShowTime", json!(false));
    store.set("pluginSettings", json!({ "file-tree-local": { "showPath": false } }));
    let mut s = AppSettings::open(store, None, "/Users/me");
    let layout = s.status_bar_layout();
    assert_eq!(layout.left, ["path", "environment"]);
    assert_eq!(layout.right, ["time"]);
    assert_eq!(layout.hidden, ["kube", "path", "time"]);
    assert!(s.has(keys::STATUS_BAR_LAYOUT), "written at open");
    // Later changes to the older keys no longer apply.
    s.put("statusBarShowTime", json!(true));
    assert!(s.is_status_bar_segment_hidden("time"));
    assert!(!s.status_bar_show_time());
}

#[test]
fn status_bar_layout_is_not_written_for_default_settings() {
    let s = AppSettings::open(MemoryStore::new(), None, "/Users/me");
    assert!(!s.has(keys::STATUS_BAR_LAYOUT));
    assert_eq!(s.status_bar_layout(), status_layout::Layout::default());
    assert_eq!(s.effective_object(keys::STATUS_BAR_LAYOUT), Some(status_layout::Layout::default().to_value()));
}

#[test]
fn plugin_enablement() {
    let mut s = memory();
    assert!(s.agents_enabled());
    s.set_agents_enabled(false);
    s.set_plugin_enabled("kube", false);
    s.set_plugin_enabled("kube", false);
    assert_eq!(s.disabled_plugin_ids(), ["agents", "kube"]);
    s.set_plugin_enabled("agents", true);
    assert_eq!(s.disabled_plugin_ids(), ["kube"]);
}

#[test]
fn hiding_a_panel_keeps_its_plugin_on() {
    let mut s = memory();
    s.set_sidebar_panel_hidden("git", true);
    s.set_sidebar_panel_hidden("git", true);
    s.set_sidebar_panel_hidden("notes", true);
    assert_eq!(s.hidden_sidebar_panels(), ["git", "notes"]);
    assert!(s.is_plugin_enabled("git"), "hiding is not disabling");
    s.set_sidebar_panel_hidden("git", false);
    assert_eq!(s.hidden_sidebar_panels(), ["notes"]);
    assert!(!s.is_sidebar_panel_hidden("git"));
}

#[test]
fn plugin_settings_reads_like_swift_casts() {
    let mut s = memory();
    s.put(keys::PLUGIN_SETTINGS, json!({"a": {"flag": 1, "n": 2.5, "s": "x"}}));
    assert!(s.plugin_bool("a", "flag", false));
    assert_eq!(s.plugin_double("a", "n", 0.0), 2.5);
    assert_eq!(s.plugin_string("a", "s", "d"), "x");
    assert_eq!(s.plugin_string("a", "n", "d"), "d");
    s.put(keys::PLUGIN_SETTINGS, json!({"a": {"flag": true}, "b": 3}));
    assert!(s.plugin_settings().is_empty(), "one non-object entry empties the dict");
}

#[test]
fn sidebar_state_round_trips() {
    let mut s = memory();
    let heights: BTreeMap<String, f64> = [("files".to_string(), 120.0)].into();
    let order: BTreeMap<String, Vec<String>> = [("git".to_string(), strings(&["b", "a"]))].into();
    let expanded: BTreeSet<String> = ["z".to_string(), "y".to_string()].into();
    let offsets: BTreeMap<String, (f64, f64)> = [("files".to_string(), (0.0, 42.5))].into();
    s.save_sidebar_state(&heights, &order, Some(&expanded), None, Some("git"), Some(&offsets));
    assert_eq!(s.sidebar_section_heights(), heights);
    assert_eq!(s.sidebar_section_order(), order);
    assert_eq!(s.sidebar_global_expanded_section_ids(), expanded);
    assert!(s.sidebar_global_user_collapsed_section_ids().is_empty());
    assert_eq!(s.sidebar_global_selected_plugin_tab_id().as_deref(), Some("git"));
    assert_eq!(s.sidebar_global_scroll_offsets(), offsets);
    assert_eq!(s.plugin_value("__sidebar", "globalExpandedSectionIDs"), Some(json!(["y", "z"])));
}

#[test]
fn scroll_offsets_skip_entries_without_two_numbers() {
    let mut s = memory();
    s.set_plugin_setting("__sidebar", "globalScrollOffsets", json!({"a": [1, 2], "b": [1]}));
    assert_eq!(s.sidebar_global_scroll_offsets(), [("a".to_string(), (1.0, 2.0))].into());
}

#[test]
fn migrate_plugin_identity_moves_everything() {
    let mut s = memory();
    s.put(
        keys::PLUGIN_SETTINGS,
        json!({"old": {"k": 1}, "__sidebar": {"sectionOrder": {"old": ["x"]}, "globalSelectedPluginTabID": "old"}}),
    );
    s.set_sidebar_tab_order(&strings(&["old", "new", "git"]));
    s.set_disabled_plugin_ids(&strings(&["old", "kube"]));
    s.migrate_plugin_identity("old", "new");
    assert_eq!(s.plugin_settings_for("new"), json!({"k": 1}).as_object().cloned().unwrap_or_default());
    assert_eq!(s.sidebar_section_order(), [("new".to_string(), strings(&["x"]))].into());
    assert_eq!(s.sidebar_global_selected_plugin_tab_id().as_deref(), Some("new"));
    assert_eq!(s.sidebar_tab_order(), ["new", "git"]);
    assert_eq!(s.disabled_plugin_ids(), ["kube", "new"]);
}

#[test]
fn retire_sidebar_panel_moves_the_layout_to_the_plugin_panel() {
    let mut s = memory();
    s.put(
        keys::PLUGIN_SETTINGS,
        json!({
            "agents.list": {"sectionSizes": [0.5]},
            "__sidebar": {"sectionOrder": {"agents.list": ["x"]}, "globalSelectedPluginTabID": "agents.list"}
        }),
    );
    s.set_sidebar_tab_order(&strings(&["git", "agents.list", "agents"]));
    s.set_disabled_plugin_ids(&strings(&["agents.list", "kube"]));
    s.retire_sidebar_panel(RETIRED_AGENTS_PANEL_ID, AGENTS_PLUGIN_ID);
    assert!(!s.plugin_settings().contains_key("agents.list"), "saved sizes go");
    assert_eq!(s.sidebar_section_order(), [("agents".to_string(), strings(&["x"]))].into());
    assert_eq!(s.sidebar_global_selected_plugin_tab_id().as_deref(), Some("agents"));
    assert_eq!(s.sidebar_tab_order(), ["git", "agents"], "the old slot wins, no duplicate");
    assert_eq!(s.disabled_plugin_ids(), ["kube"], "the Agents plugin stays enabled");
}

#[test]
fn retire_sidebar_panel_leaves_other_layouts_alone() {
    let mut s = memory();
    s.put(keys::PLUGIN_SETTINGS, json!({"__sidebar": {"globalSelectedPluginTabID": "git"}}));
    s.set_sidebar_tab_order(&strings(&["git", "agents"]));
    s.set_disabled_plugin_ids(&strings(&["kube"]));
    let before = s.plugin_settings();
    s.retire_sidebar_panel(RETIRED_AGENTS_PANEL_ID, AGENTS_PLUGIN_ID);
    assert_eq!(s.plugin_settings(), before);
    assert_eq!(s.sidebar_tab_order(), ["git", "agents"]);
    assert_eq!(s.disabled_plugin_ids(), ["kube"]);
}
#[test]
fn migrate_plugin_settings_runs_once() {
    let mut s = memory();
    s.put("statusBarShowGitBranch", json!(false));
    s.put("showHiddenFiles", json!(true));
    s.put("explorerIconsEnabled", json!(false));
    s.migrate_plugin_settings();
    assert!(!s.status_bar_show_git_branch());
    assert!(s.show_hidden_files());
    assert!(!s.explorer_icons_enabled());
    s.set_show_hidden_files(false);
    s.migrate_plugin_settings();
    assert!(!s.show_hidden_files(), "the second run changes nothing");
}

#[test]
fn default_off_plugins_apply_once() {
    let mut s = AppSettings::open(MemoryStore::new(), None, "/Users/me");
    s.apply_default_off_plugins(&["kube", "1password"]);
    assert_eq!(s.disabled_plugin_ids(), ["kube", "1password"]);
    s.set_plugin_enabled("kube", true);
    s.apply_default_off_plugins(&["kube", "1password"]);
    assert_eq!(s.disabled_plugin_ids(), ["1password"]);
    assert_eq!(s.string_array(keys::DEFAULT_OFF_PLUGINS_APPLIED), Some(strings(&["kube", "1password"])));
}

#[test]
fn ssh_approval_is_tristate() {
    let dir = TempDir::new();
    let mut s = with_file(&dir);
    assert_eq!(s.ssh_control_master_approved(), None);
    s.set_ssh_control_master_approved(Some(false));
    assert_eq!(s.ssh_control_master_approved(), Some(false));
    assert_eq!(file_json(&dir)["sshControlMasterApproved"], json!(false));
    s.set_ssh_control_master_approved(None);
    assert!(file_json(&dir).get("sshControlMasterApproved").is_none());
}

#[test]
fn unique_theme_names() {
    let mut s = memory();
    assert_eq!(s.unique_theme_name("Mine", &["Boo Dark"]), "Mine");
    assert_eq!(s.unique_theme_name("Boo Dark", &["Boo Dark"]), "Boo Dark 2");
    let first = s.save_custom_theme(json!({"name": "Boo Dark", "bg": "#000000"}), None, &["Boo Dark"]);
    assert_eq!(first, "Boo Dark 2");
    let second = s.save_custom_theme(json!({"name": "Boo Dark"}), None, &["Boo Dark"]);
    assert_eq!(second, "Boo Dark 3");
    assert_eq!(s.theme_name(), "Boo Dark 3");
    let replaced = s.save_custom_theme(json!({"name": "Renamed"}), Some("Boo Dark 2"), &["Boo Dark"]);
    assert_eq!(replaced, "Renamed");
    let names: Vec<Value> = s.custom_themes().iter().map(|t| t["name"].clone()).collect();
    assert_eq!(names, [json!("Renamed"), json!("Boo Dark 3")], "a replaced theme keeps its place");
}

#[test]
fn auto_theme_follows_appearance() {
    let mut s = memory();
    s.set_auto_theme(false);
    assert!(!s.apply_system_appearance(false));
    s.set_auto_theme(true);
    assert!(s.apply_system_appearance(false));
    assert_eq!(s.theme_name(), "Boo Light");
    assert!(!s.apply_system_appearance(false));
}

#[test]
fn fresh_settings_follow_the_system_appearance() {
    let mut s = memory();
    assert!(s.auto_theme(), "nothing stored: auto theme is on");
    assert_eq!(s.effective_object("autoTheme"), Some(Value::Bool(true)));
    assert!(s.object("autoTheme").is_none());
    // Dark system: Boo Dark is already the default, nothing is written.
    assert!(!s.apply_system_appearance(true));
    assert!(!s.has("themeName"));
    // Light system: Boo Light, and auto theme stays on.
    assert!(s.apply_system_appearance(false));
    assert_eq!(s.theme_name(), "Boo Light");
    assert_eq!(s.object("autoTheme"), Some(Value::Bool(true)), "stored, so the written themeName is no pick");
    assert!(s.auto_theme());
    // And back.
    assert!(s.apply_system_appearance(true));
    assert_eq!(s.theme_name(), "Boo Dark");
}

#[test]
fn a_picked_theme_stops_the_default_auto_theme() {
    let mut s = memory();
    s.set_theme_name("Nord");
    assert!(!s.auto_theme(), "themeName stored without autoTheme: a pick");
    assert_eq!(s.effective_object("autoTheme"), Some(Value::Bool(false)));
    assert!(!s.apply_system_appearance(false));
    assert_eq!(s.theme_name(), "Nord");
}

#[test]
fn an_explicit_auto_theme_wins() {
    let mut s = memory();
    s.set_auto_theme(false);
    assert!(!s.auto_theme(), "autoTheme false, nothing else stored");
    assert!(!s.apply_system_appearance(false));
    assert_eq!(s.theme_name(), "Boo Dark");

    let mut s = memory();
    s.set_theme_name("Nord");
    s.set_auto_theme(true);
    assert!(s.auto_theme(), "autoTheme true beats a stored themeName");
    assert!(s.apply_system_appearance(false));
    assert_eq!(s.theme_name(), "Boo Light");
}

#[test]
fn the_default_auto_theme_survives_the_settings_file() {
    let dir = TempDir::new();
    let mut s = with_file(&dir);
    s.set_chrome_contrast(ChromeContrast::Strong);
    assert_eq!(file_json(&dir)["autoTheme"], json!(true), "the file holds the default as read");
    let reopened = AppSettings::open(MemoryStore::new(), Some(dir.file("settings.json")), "/Users/me");
    assert!(reopened.auto_theme());
}

#[test]
fn workspace_group_create_assign_delete() {
    let mut s = memory();
    assert_eq!(s.create_workspace_group("  ", &strings(&["a"])), None);
    assert_eq!(s.create_workspace_group("X", &[]), None);
    let id = s.create_workspace_group(" Client ", &strings(&["a", "b"])).expect("created");
    assert_eq!(s.workspace_group(&id).map(|g| g.name), Some("Client".into()));
    assert_eq!(s.workspace_group_for_member("b").map(|g| g.id), Some(id.clone()));
    let other = s.create_workspace_group("Other", &strings(&["c"])).expect("created");
    assert!(s.assign_workspace("c", Some(&id)));
    assert!(s.workspace_group(&other).is_none(), "an emptied group is dropped");
    assert_eq!(s.workspace_groups().len(), 1);
    assert!(s.remove_workspaces_from_groups(&strings(&["a"])));
    assert_eq!(s.workspace_group(&id).map(|g| g.members), Some(strings(&["b", "c"])));
    assert!(s.delete_workspace_group(&id));
    assert!(s.workspace_groups().is_empty());
}

#[test]
fn workspace_group_names_and_colors() {
    let mut s = memory();
    assert_eq!(s.next_workspace_group_name(), "Group");
    let id = s.create_workspace_group("Group", &strings(&["a"])).expect("created");
    assert_eq!(s.next_workspace_group_name(), "Group 2");
    s.create_workspace_group("Group 2", &strings(&["b"]));
    assert_eq!(s.next_workspace_group_name(), "Group 3");
    assert!(s.set_workspace_group_color(&id, WorkspaceColor::Purple));
    assert_eq!(s.workspace_group(&id).map(|g| g.color), Some(WorkspaceColor::Purple));
    assert!(s.set_workspace_group_custom_color(&id, Rgb::new(0.2, 0.4, 0.6)));
    assert_eq!(s.workspace_group(&id).and_then(|g| g.custom_color_hex).as_deref(), Some("#336699"));
    assert!(s.set_workspace_group_color(&id, WorkspaceColor::Green));
    assert_eq!(s.workspace_group(&id).and_then(|g| g.custom_color_hex), None, "a preset clears the custom color");
    assert!(s.rename_workspace_group(&id, "Renamed"));
    assert!(s.set_workspace_group_collapsed(&id, true));
    assert_eq!(s.workspace_group(&id).map(|g| (g.name, g.is_collapsed)), Some(("Renamed".into(), true)));
}

#[test]
fn unreadable_group_list_reads_empty() {
    let mut s = memory();
    s.put(keys::WORKSPACE_GROUPS, json!([{"id": "x"}, 3]));
    assert!(s.workspace_groups().is_empty());
}

#[test]
fn setters_write_the_settings_file() {
    let dir = TempDir::new();
    let mut s = with_file(&dir);
    s.set_font_size(16.0);
    s.set_sidebar_width(350.0);
    s.set_default_main_page("https://boo.dev");
    s.set_default_tab_type(ContentType::Browser);
    s.set_browser_persistent_website_data_enabled(true);
    s.set_sidebar_global_state(true);
    s.set_sidebar_state_scope(SidebarStateScope::Tab);
    let text = fs::read_to_string(dir.file("settings.json")).expect("written");
    assert!(text.contains("\"fontSize\": 16,"), "whole doubles are written as integers");
    let file = file_json(&dir);
    assert_eq!(file["sidebarWidth"], json!(350));
    assert_eq!(file["defaultMainPage"], json!("https://boo.dev"));
    assert_eq!(file["defaultTabType"], json!("browser"));
    assert_eq!(file["browserPersistentWebsiteDataEnabled"], json!(true));
    assert_eq!(file["sidebarGlobalState"], json!(true));
    assert_eq!(file["sidebarPerWorkspaceState"], json!(true));
    assert_eq!(file["sidebarStateScope"], json!("tab"));
    assert_eq!(file["tmuxMode"], json!("ask"));
    assert_eq!(file["defaultProfile"], json!(""));
    assert!(file.get("sshControlMasterApproved").is_none());
    assert!(file.get("customThemesV2").is_none());
    let keys: Vec<&String> = file.as_object().map(|m| m.keys().collect()).unwrap_or_default();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted, "keys are sorted");
}

#[test]
fn quiet_setters_skip_the_file() {
    let dir = TempDir::new();
    let mut s = with_file(&dir);
    s.set_welcome_shown(true);
    s.set_palette_recents(&(0..60).map(|i| i.to_string()).collect::<Vec<_>>());
    assert!(!dir.file("settings.json").exists());
    assert_eq!(s.palette_recents().len(), PALETTE_RECENT_LIMIT);
    assert!(s.welcome_shown());
}

#[test]
fn load_fills_only_missing_keys_and_skips_nulls() {
    let dir = TempDir::new();
    fs::write(dir.file("settings.json"), r#"{"fontSize": 20, "fontName": "Menlo", "themeName": null, "x": [1, null]}"#)
        .expect("write");
    let mut store = MemoryStore::new();
    store.set("fontName", json!("Monaco"));
    let s = AppSettings::open(store, Some(dir.file("settings.json")), "/Users/me");
    assert_eq!(s.font_size(), 20.0);
    assert_eq!(s.font_name(), "Monaco", "the store wins");
    assert!(!s.has("themeName"));
    assert!(!s.has("x"));
    assert!(json::contains_null(&json!({"a": [null]})));
    assert!(!json::contains_null(&json!({"a": [1]})));
}

#[test]
fn reload_keys_overwrites_and_removes() {
    let dir = TempDir::new();
    let mut s = with_file(&dir);
    s.set_theme_name("Dracula");
    s.set_font_size(18.0);
    assert!(!s.reload_keys_from_file(&["themeName"]), "the file matches the store");
    fs::write(dir.file("settings.json"), r#"{"themeName": "Nord", "fontSize": 30}"#).expect("write");
    assert!(s.reload_keys_from_file(&["themeName", "chromeContrast"]));
    assert_eq!(s.theme_name(), "Nord");
    assert_eq!(s.font_size(), 18.0, "keys not asked for stay");
    fs::write(dir.file("settings.json"), "{}").expect("write");
    assert!(s.reload_keys_from_file(&["themeName"]));
    assert!(!s.has("themeName"));
    fs::write(dir.file("settings.json"), "{ half").expect("write");
    assert!(!s.reload_keys_from_file(&["themeName"]), "a half-written file changes nothing");
}

#[test]
fn load_ignores_a_bad_file() {
    let dir = TempDir::new();
    fs::write(dir.file("settings.json"), "not json").expect("write");
    let mut s = with_file(&dir);
    s.load_from_file();
    assert!(s.store().keys().is_empty());
}

#[test]
fn sync_snapshot_round_trips() {
    let mut a = memory();
    a.set_font_size(18.0);
    a.set_theme_name("Dracula");
    a.set_sync_folder("/sync");
    a.set_custom_themes(vec![json!({"name": "Mine"})]);
    let snapshot = a.sync_snapshot();
    assert!(!snapshot.contains_key("syncFolder"), "machine paths stay local");
    assert!(!snapshot.contains_key("defaultFolder"));
    assert_eq!(snapshot["customThemesV2"], json!([{"name": "Mine"}]));
    assert!(SYNCED_KEYS.iter().all(|k| snapshot.contains_key(*k)), "every synced key is in the snapshot");
    let mut b = memory();
    let mut incoming = snapshot.clone();
    incoming.insert("syncFolder".into(), json!("/elsewhere"));
    incoming.insert("fontName".into(), Value::Null);
    b.apply_sync_snapshot(&incoming);
    assert_eq!(b.font_size(), 18.0);
    assert_eq!(b.theme_name(), "Dracula");
    assert_eq!(b.sync_folder(), "", "unsynced keys are ignored");
    assert!(!b.has("fontName"), "nulls are skipped");
    assert_eq!(b.custom_themes(), vec![json!({"name": "Mine"})]);
}

#[test]
fn json_file_store_persists() {
    let dir = TempDir::new();
    let path = dir.file("nested/defaults.json");
    let mut store = JsonFileStore::open(&path).expect("missing file is empty");
    store.set("b", json!(1.0));
    store.set("a", json!("x"));
    assert_eq!(store.last_error(), None);
    let reopened = JsonFileStore::open(&path).expect("reads");
    assert_eq!(reopened.keys(), ["a", "b"]);
    assert_eq!(reopened.get("b"), Some(json!(1.0)));
    let mut store = reopened;
    store.remove("a");
    assert_eq!(JsonFileStore::open(&path).expect("reads").keys(), ["b"]);
    fs::write(&path, "[1]").expect("write");
    assert_eq!(JsonFileStore::open(&path).map(|_| ()).map_err(|e| e.kind()), Err(io::ErrorKind::InvalidData));
}

#[test]
fn settings_over_a_json_file_store() {
    let dir = TempDir::new();
    let store = JsonFileStore::open(dir.file("defaults.json")).expect("opens");
    let mut s = AppSettings::open(store, Some(dir.file("settings.json")), "/Users/me");
    s.apply_default_off_plugins(&["kube", "1password"]);
    s.set_editor_autosave(EditorAutosave::AfterDelay);
    let reopened = AppSettings::new(JsonFileStore::open(dir.file("defaults.json")).expect("opens"), None, "/x");
    assert_eq!(reopened.editor_autosave(), EditorAutosave::AfterDelay);
    assert_eq!(reopened.disabled_plugin_ids(), ["kube", "1password"]);
}

#[test]
fn unique_name_counts_up() {
    let taken: HashSet<String> = ["a".to_string(), "a 2".to_string()].into();
    assert_eq!(unique_name("a", &taken), "a 3");
    assert_eq!(unique_name("b", &taken), "b");
}

#[test]
fn interface_size_reads_its_raw_value_and_falls_back_to_medium() {
    let mut s = memory();
    for (raw, size) in
        [("small", InterfaceSize::Small), ("medium", InterfaceSize::Medium), ("large", InterfaceSize::Large)]
    {
        s.put("interfaceSize", json!(raw));
        assert_eq!(s.interface_size(), size, "{raw}");
    }
    for unknown in [json!("huge"), json!("Large"), json!(2), json!(true)] {
        s.put("interfaceSize", unknown.clone());
        assert_eq!(s.interface_size(), InterfaceSize::Medium, "{unknown}");
    }
    s.set_interface_size(InterfaceSize::Small);
    assert_eq!(s.object("interfaceSize"), Some(json!("small")));
    assert_eq!(s.file_dictionary().get("interfaceSize"), Some(&json!("small")));
    assert!(SYNCED_KEYS.contains(&"interfaceSize"));
}

#[test]
fn theme_slots_round_trip_and_drive_the_appearance() {
    let dir = TempDir::new();
    let mut s = with_file(&dir);
    s.set_light_theme_name("Gruvbox Light");
    s.set_dark_theme_name("Tokyo Night");
    assert!(s.auto_theme(), "filling a slot is no pick: still following");
    assert!(!s.has("themeName"));
    assert_eq!(file_json(&dir)["lightThemeName"], json!("Gruvbox Light"), "Swift's key");
    assert_eq!(file_json(&dir)["darkThemeName"], json!("Tokyo Night"), "Swift's key");

    let mut s = with_file(&dir);
    s.load_from_file();
    assert_eq!((s.light_theme_name(), s.dark_theme_name()), ("Gruvbox Light".into(), "Tokyo Night".into()));
    assert!(s.apply_system_appearance(false));
    assert_eq!(s.theme_name(), "Gruvbox Light");
    // A new pick for the slot on screen applies on the next sync.
    s.set_light_theme_name("Catppuccin Latte");
    assert!(s.apply_system_appearance(false));
    assert_eq!(s.theme_name(), "Catppuccin Latte");
    // The other slot changes nothing until the appearance flips.
    s.set_dark_theme_name("Nord");
    assert!(!s.apply_system_appearance(false));
    assert!(s.apply_system_appearance(true));
    assert_eq!(s.theme_name(), "Nord");
}

#[test]
fn closed_items_live_ten_minutes_unless_set() {
    let mut s = memory();
    assert_eq!(s.keep_closed_minutes(), 10);
    assert_eq!(s.closed_items_lifetime(), Some(600));
    s.set_keep_closed_minutes(0);
    assert_eq!(s.closed_items_lifetime(), None, "0 keeps them until quit");
    s.put("keepClosedMinutes", json!(500));
    assert_eq!(s.closed_items_lifetime(), Some(3_600));
}

#[test]
fn new_tabs_open_in_the_workspace_folder_unless_told_to_follow_the_tab() {
    let mut s = memory();
    assert_eq!(s.effective_new_tab_cwd_mode(None), NewTabCwdMode::WorkspaceFolder);
    let follow = WorkspaceSettings { new_tab_cwd_mode: Some(NewTabCwdMode::SamePath.raw()), ..Default::default() };
    assert_eq!(s.effective_new_tab_cwd_mode(Some(&follow)), NewTabCwdMode::SamePath);
    s.set_new_tab_cwd_mode(NewTabCwdMode::SamePath);
    assert_eq!(s.effective_new_tab_cwd_mode(Some(&WorkspaceSettings::default())), NewTabCwdMode::SamePath);
    let own = WorkspaceSettings { new_tab_cwd_mode: Some(NewTabCwdMode::WorkspaceFolder.raw()), ..Default::default() };
    assert_eq!(s.effective_new_tab_cwd_mode(Some(&own)), NewTabCwdMode::WorkspaceFolder);
}
