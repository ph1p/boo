//! Pictures of the shared picker as each quick-open window uses it (command
//! palette, command history, go to workspace or file, the Ctrl+Tab
//! switcher), in Boo Dark and Boo Light. `#[ignore]`d (they need a GPU);
//! see [`super::snapshot`]:
//!
//! ```sh
//! BOO_SNAPSHOT_DIR=/some/dir cargo test -p boo-gui picker_snapshots -- --ignored
//! ```

use boo_plugin::picker::{alt_enter_label, Hint, Item, Picker};
use boo_plugin::style::{Icon, Size};
use boo_plugin::theme::Theme;
use eframe::egui::{vec2, Color32};

use super::quick_switcher::file_icon;
use super::snapshot::{self, Shot};

const THEMES: [(&str, &str); 2] = [("Boo Dark", "dark"), ("Boo Light", "light")];

/// One picture per theme of the picker `make` sets up for that theme.
fn shoot(name: &str, height: f32, make: impl Fn(&Theme) -> Picker) {
    let model = snapshot::model();
    for (theme, suffix) in THEMES {
        let shot = Shot { name: &format!("{name}-{suffix}"), theme, size: vec2(820.0, height), pointer: None };
        let mut picker: Option<Picker> = None;
        let path = shot.render(&model, |ui, _cx| {
            let picker = picker.get_or_insert_with(|| make(&Theme::of(ui.ctx())));
            let _ = picker.show(ui.ctx());
        });
        eprintln!("{}", path.display());
    }
}

fn palette(query: &str) -> Picker {
    let mut picker = Picker::new("snapshot-palette");
    picker.placeholder = "Run a command\u{2026}".into();
    picker.status = "128 commands".into();
    picker.hints = vec![Hint::new("\u{21B5}", "Run"), Hint::new("Esc", "Close")];
    let commands = [
        ("New Tab", "File", "\u{2318}T", Icon::Plus),
        ("New Window", "File", "\u{21E7}\u{2318}N", Icon::Plus),
        ("Close Tab", "File", "\u{2318}W", Icon::X),
        ("Split Right", "View", "\u{2318}D", Icon::Columns2),
        ("Split Down", "View", "\u{21E7}\u{2318}D", Icon::Rows2),
        ("Toggle Sidebar", "View", "\u{2318}B", Icon::PanelLeft),
        ("Find", "Edit", "\u{2318}F", Icon::Search),
        ("Refresh", "Git", "", Icon::RefreshCw),
        ("Open Settings", "Boo", "\u{2318},", Icon::Settings),
    ];
    let items = commands
        .iter()
        .enumerate()
        .map(|(i, (title, group, keys, icon))| {
            let mut item =
                Item::new(i.to_string(), *title).subtitle(*group).match_subtitle().section(*group).icon(*icon);
            if !keys.is_empty() {
                item = item.shortcut(keys);
            }
            if *title == "Split Right" {
                item = item.recent(0);
            }
            if *title == "Find" {
                item = item.recent(1);
            }
            // Cannot run now: greyed out.
            if *title == "Close Tab" {
                item = item.disabled(true);
            }
            item
        })
        .collect();
    picker.set_items(items);
    picker.set_query(query);
    picker
}

fn history(theme: &Theme, preview: bool) -> Picker {
    let mut picker = Picker::new("snapshot-history");
    picker.placeholder = "Search command history\u{2026}".into();
    picker.width = 24.0 * Size::ROW;
    picker.status = "2,481 commands".into();
    picker.hints = vec![
        Hint::new("\u{21B5}", "Insert"),
        Hint::new(alt_enter_label(true), "Run"),
        Hint::new("\u{21E5}", "Details"),
    ];
    let commands = [
        ("cargo test --workspace", "~/dev/boo/rust", "2m", Some(0), true),
        ("cargo clippy --all-targets -- -D warnings", "~/dev/boo/rust", "5m", Some(101), true),
        ("git status", "~/dev/boo/rust", "12m", Some(0), true),
        ("pnpm dev", "~/dev/site", "1h", Some(130), false),
        ("ssh build.local", "~", "3h", Some(0), false),
        ("vim ~/.zshrc", "zsh", "", None, false),
        ("docker compose up -d", "~/dev/api", "2d", Some(0), false),
    ];
    let items = commands
        .iter()
        .enumerate()
        .map(|(i, (command, cwd, time, exit, here))| {
            let item = Item::new(i.to_string(), *command).subtitle(*cwd).detail(*time).section(if *here {
                "This Folder"
            } else {
                "All History"
            });
            match exit {
                Some(0) => item.icon(Icon::CircleCheck).tint(theme.success),
                Some(_) => item.icon(Icon::CircleX).tint(theme.error),
                None => item.icon(Icon::Terminal),
            }
        })
        .collect();
    picker.set_items(items);
    if preview {
        picker.move_by(1, false);
        picker.preview = Some(
            "cargo clippy --all-targets -- -D warnings\n\n~/dev/boo/rust  \u{00B7}  exit 101  \u{00B7}  5m ago  \u{00B7}  zsh"
                .into(),
        );
    }
    picker
}

fn go_to(theme: &Theme, query: &str, search: bool) -> Picker {
    let mut picker = Picker::new("snapshot-goto");
    picker.search = search;
    picker.placeholder = "Go to workspace or file\u{2026}".into();
    picker.width = if search { 24.0 * Size::ROW } else { 20.0 * Size::ROW };
    if search {
        picker.status = "1,204 files in ~/dev/boo/rust".into();
        picker.hints = vec![
            Hint::new("\u{21B5}", "Open"),
            Hint::new(alt_enter_label(true), "Open Externally"),
            Hint::new("Esc", "Close"),
        ];
    } else {
        picker.status = "Release Ctrl to switch".into();
    }
    let workspaces = [
        ("boo", Some("main"), [90, 140, 250], Some(("2 working", theme.accent)), "\u{2318}1"),
        ("website", Some("feat/docs"), [230, 150, 60], Some(("needs input", theme.warning)), "\u{2318}2"),
        ("notes", None, [120, 190, 120], None, "\u{2318}3"),
    ];
    let mut items: Vec<Item> = workspaces
        .iter()
        .enumerate()
        .map(|(i, (name, branch, [r, g, b], agents, keys))| {
            let mut item = Item::new(format!("w{i}"), *name)
                .dot(Color32::from_rgb(*r, *g, *b))
                .section("Workspaces")
                .shortcut(keys);
            if let Some(branch) = branch {
                item = item.subtitle(*branch).keywords(*branch);
            }
            if let Some((label, color)) = agents {
                item = item.detail(*label).detail_tint(*color);
            }
            item
        })
        .collect();
    if search {
        let files = [
            ("src/chrome/quick_switcher.rs", "Recently Opened"),
            ("Cargo.toml", "Files"),
            ("README.md", "Files"),
            ("crates/boo-plugin/src/picker/mod.rs", "Files"),
            ("crates/boo-plugin/src/picker/walk.rs", "Files"),
            ("crates/boo-gui/src/main.rs", "Files"),
            ("assets/icon.png", "Files"),
        ];
        for (path, section) in files {
            let (dir, name) = boo_plugin::picker::walk::split(path);
            items.push(
                Item::new(format!("f:{path}"), name)
                    .subtitle(dir)
                    .match_subtitle()
                    .icon(file_icon(name))
                    .section(section),
            );
        }
    }
    picker.set_items(items);
    picker.set_query(query);
    if query.is_empty() {
        picker.select(1);
    }
    picker
}

#[test]
#[ignore = "renders with wgpu; run with --ignored"]
fn picker_snapshots() {
    shoot("picker-1-palette", 560.0, |_| palette(""));
    shoot("picker-2-palette-query", 400.0, |_| palette("split"));
    shoot("picker-3-history", 520.0, |t| history(t, false));
    shoot("picker-4-history-preview", 620.0, |t| history(t, true));
    shoot("picker-5-goto", 640.0, |t| go_to(t, "", true));
    shoot("picker-6-goto-query", 400.0, |t| go_to(t, "pickmod", true));
    shoot("picker-7-switcher", 300.0, |t| go_to(t, "", false));
    shoot("picker-8-empty", 300.0, |t| go_to(t, "zzzz", true));
}
