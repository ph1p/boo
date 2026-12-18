//! Pictures of the tab bars in every state worth looking at, in Boo Dark and
//! Boo Light. `#[ignore]`d (they need a GPU); see [`super::snapshot`]:
//!
//! ```sh
//! BOO_SNAPSHOT_DIR=/some/dir cargo test -p boo-gui tab_bar_snapshots -- --ignored
//! ```

use std::sync::Arc;

use boo_core::agents::State;
use boo_core::content::ContentType;
use boo_core::pane::Pane;
use eframe::egui::{self, pos2, vec2, Pos2, Stroke};

use super::islands::{paint_island, IslandStyle};
use super::snapshot::{self, Shot};
use super::tab_bar::{HorizontalTabBar, TabBar};
use super::Cx;
use crate::workspaces::AgentRow;

const THEMES: [(&str, &str); 2] = [("Boo Dark", "dark"), ("Boo Light", "light")];
/// Margin around the pane island, showing the window behind it.
const MARGIN: f32 = 12.0;
/// How much of the pane's body shows under the bar.
const BODY: f32 = 44.0;

/// A pane with `titles` as tabs (terminals unless named `*.rs`, `*.md` or
/// `http…`), the tab at `active` selected.
fn pane(titles: &[&str], active: usize) -> Pane {
    let mut pane = Pane::default();
    for title in titles {
        let kind = if title.ends_with(".rs") {
            ContentType::Editor
        } else if title.ends_with(".md") {
            ContentType::MarkdownPreview
        } else if title.starts_with("http") {
            ContentType::Browser
        } else {
            ContentType::Terminal
        };
        pane.add_tab_of(kind, "/tmp", Some(title));
    }
    pane.set_active_tab(active);
    pane
}

/// Draws `pane` as an island the way the window does: fill, bar, border.
fn island_style(tokens: &super::Tokens, focused: bool) -> IslandStyle {
    let border = if focused { tokens.focus_border } else { tokens.border_pane };
    IslandStyle {
        fill: tokens.pane,
        border: Stroke::new(1.0, border),
        radius: boo_app::themes::chrome::metrics::INNER_RADIUS,
    }
}

fn island(ui: &mut egui::Ui, cx: &Cx, rect: egui::Rect, pane: &Pane, focused: bool, bar: &mut dyn TabBar) {
    let style = island_style(cx.tokens, focused);
    let painter = ui.painter().clone();
    paint_island(&painter, rect, &style.fill_only());
    let (strip, _body) = bar.split(rect);
    let _ = bar.show(ui, strip, pane, focused, cx);
    let _ = bar.finish(ui, cx);
    paint_island(&painter, rect, &style.border_only());
}

/// One horizontal-bar picture per theme: a pane `width` wide.
fn horizontal(name: &str, width: f32, pane: &Pane, focused: bool, pointer: Option<Pos2>, agents: Vec<AgentRow>) {
    let mut model = snapshot::model();
    model.agents = Arc::new(agents);
    for (theme, suffix) in THEMES {
        let size = vec2(width + 2.0 * MARGIN, HorizontalTabBar::default().height + BODY + 2.0 * MARGIN);
        let shot = Shot { name: &format!("{name}-{suffix}"), theme, size, pointer };
        let mut bar = HorizontalTabBar::default();
        let path = shot.render(&model, |ui, cx| {
            let rect = egui::Rect::from_min_size(pos2(MARGIN, MARGIN), size - vec2(2.0 * MARGIN, 2.0 * MARGIN));
            island(ui, cx, rect, pane, focused, &mut bar);
        });
        eprintln!("{}", path.display());
    }
}

fn agent(pane: &Pane, index: usize, state: State) -> AgentRow {
    AgentRow {
        tab: pane.tabs()[index].id,
        handle: format!("t{index}"),
        name: "claude".into(),
        state,
        attention: false,
        detail: String::new(),
    }
}

const FIVE: [&str; 5] = ["zsh", "claude", "cargo watch", "tab_bar.rs", "README.md"];

#[test]
#[ignore = "renders with wgpu; run with --ignored"]
fn tab_bar_snapshots() {
    let one = pane(&["zsh"], 0);
    horizontal("tabbar-1-one", 640.0, &one, true, None, Vec::new());

    let five = pane(&FIVE, 1);
    horizontal("tabbar-2-five", 640.0, &five, true, None, Vec::new());

    let many: Vec<String> = (1..=12).map(|i| format!("server {i}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let overflow = pane(&many, 3);
    horizontal("tabbar-3-overflow", 640.0, &overflow, true, None, Vec::new());

    // The pointer over the third tab, an idle one.
    let hover = pos2(MARGIN + 2.5 * 640.0 / 5.0, MARGIN + 16.0);
    horizontal("tabbar-4-hover", 640.0, &five, true, Some(hover), Vec::new());

    horizontal("tabbar-5-unfocused", 640.0, &five, false, None, Vec::new());

    let agents =
        vec![agent(&five, 1, State::Working), agent(&five, 2, State::NeedsInput), agent(&five, 4, State::Done)];
    horizontal("tabbar-6-agents", 640.0, &five, true, None, agents);

    let long = pane(&["~/dev/projects/boo/rust/crates/boo-gui — cargo test --workspace --all-features", "zsh"], 0);
    horizontal("tabbar-7-long-title", 420.0, &long, true, None, Vec::new());

    // The pointer over the split-right button, left of split down and more.
    let split = pos2(MARGIN + 640.0 - 3.0 * 26.0, MARGIN + 18.0);
    horizontal("tabbar-9-split-hover", 640.0, &five, true, Some(split), Vec::new());

    #[cfg(feature = "tab-groups")]
    {
        let mut grouped = pane(&FIVE, 2);
        let group = grouped.create_group(&[1, 2]).expect("group");
        grouped.update_group(group, |g| g.name = "agents".into());
        horizontal("tabbar-8-groups", 720.0, &grouped, true, None, Vec::new());
    }
}

#[cfg(feature = "vertical-tabs")]
#[test]
#[ignore = "renders with wgpu; run with --ignored"]
fn vertical_tab_bar_snapshots() {
    use super::vertical_tab_bar::VerticalTabBar;
    let five = pane(&FIVE, 1);
    let mut model = snapshot::model();
    model.agents = Arc::new(vec![agent(&five, 1, State::Working), agent(&five, 2, State::NeedsInput)]);
    for focused in [true, false] {
        for (theme, suffix) in THEMES {
            let size = vec2(420.0 + 2.0 * MARGIN, 300.0 + 2.0 * MARGIN);
            let name = format!("vertical-{}-{suffix}", if focused { "focused" } else { "unfocused" });
            let pointer = Some(pos2(MARGIN + 60.0, MARGIN + 36.0 * 2.5 + 8.0));
            let shot = Shot { name: &name, theme, size, pointer };
            let mut bar = VerticalTabBar::default();
            let path = shot.render(&model, |ui, cx| {
                let rect = egui::Rect::from_min_size(pos2(MARGIN, MARGIN), size - vec2(2.0 * MARGIN, 2.0 * MARGIN));
                island(ui, cx, rect, &five, focused, &mut bar);
            });
            eprintln!("{}", path.display());
        }
    }
}

/// A stand-in plugin with a branch item (popover), a menu item and a plain
/// right-side item, so the status bar shows each kind of segment.
struct StatusDemo;

impl boo_plugin::Plugin for StatusDemo {
    fn manifest(&self) -> boo_plugin::Manifest {
        boo_plugin::Manifest::new("status-demo", "Status Demo", "circle")
    }

    fn status(&mut self, _cx: &mut boo_plugin::PluginContext) -> Vec<boo_plugin::StatusItem> {
        use boo_plugin::style::Icon;
        use boo_plugin::{MenuItem, StatusItem, Tone};
        vec![
            StatusItem::new(format!("feature/status-bar {}2 {}1, 3 changed", Icon::ArrowUp, Icon::ArrowDown))
                .icon(Icon::GitBranch)
                .tone(Tone::Warning)
                .order(15)
                .popover("branches")
                .tooltip("Click to switch branches"),
            StatusItem::new("node 22").icon(Icon::SquareTerminal).right().order(40),
            StatusItem::new("UTF-8").right().order(50).menu(vec![MenuItem::action("UTF-8", "x")]),
        ]
    }
}

#[test]
#[ignore = "renders with wgpu; run with --ignored"]
fn status_bar_snapshots() {
    use super::status_bar::StatusBar;
    use super::Part;
    use crate::plugin_host::{PluginHost, STATUS_BAR_HEIGHT};

    let home = std::env::var("HOME").unwrap_or_default();
    let deep = format!("{home}/dev/projects/boo/rust/crates/boo-gui/src/chrome/islands");
    let model = snapshot::model();
    // Wide with a short path, narrow with the path cut in the middle, and the
    // pointer over the folder segment.
    let cases = [
        ("statusbar-1-wide", 760.0, format!("{home}/dev/boo"), "", None),
        ("statusbar-2-narrow", 420.0, deep.clone(), "cargo", None),
        ("statusbar-3-hover", 760.0, deep.clone(), "", Some(pos2(MARGIN + 60.0, MARGIN + STATUS_BAR_HEIGHT / 2.0))),
        // Compact path, 12-hour clock, no separators.
        ("statusbar-4-styles", 760.0, deep, "cargo", None),
    ];
    for (name, width, cwd, process, pointer) in cases {
        let styled = name == "statusbar-4-styles";
        snapshot::core().write_settings(|s| {
            use boo_core::settings::{StatusBarClockFormat, StatusBarPathStyle};
            s.set_status_bar_path_style(if styled {
                StatusBarPathStyle::Compact
            } else {
                StatusBarPathStyle::Abbreviated
            });
            s.set_status_bar_clock_format(if styled {
                StatusBarClockFormat::TwelveHour
            } else {
                StatusBarClockFormat::HoursMinutes
            });
            s.set_status_bar_separators(!styled);
        });
        for (theme, suffix) in THEMES {
            let size = vec2(width + 2.0 * MARGIN, STATUS_BAR_HEIGHT + 2.0 * MARGIN);
            let shot = Shot { name: &format!("{name}-{suffix}"), theme, size, pointer };
            let mut registry = boo_plugin::Registry::new();
            registry.add_plugin(StatusDemo);
            let mut plugins = PluginHost::new(registry);
            let terminal = boo_plugin::TerminalContext {
                cwd: cwd.clone(),
                local_cwd: cwd.clone(),
                process: process.to_string(),
                ..Default::default()
            };
            let plugin_theme = snapshot::theme(theme).0.plugin.clone();
            let mut primed = false;
            let mut bar = StatusBar::default();
            let path = shot.render(&model, |ui, cx| {
                if !primed {
                    plugins.prime(terminal.clone(), plugin_theme.clone(), cx.core, ui.ctx());
                    primed = true;
                }
                let rect = egui::Rect::from_min_size(pos2(MARGIN, MARGIN), vec2(width, STATUS_BAR_HEIGHT));
                ui.painter().rect_filled(rect, 6.0, cx.tokens.pane);
                let _ = bar.show(ui, rect, cx, &mut plugins);
            });
            eprintln!("{}", path.display());
        }
    }
}

/// A browser tab's favicon in the vertical bar, in place of the globe.
#[cfg(feature = "vertical-tabs")]
#[test]
#[ignore = "renders with wgpu; run with --ignored"]
fn vertical_tab_bar_favicon_snapshots() {
    use super::vertical_tab_bar::VerticalTabBar;
    let tabs = pane(&["zsh", "https://example.com", "https://docs.rs"], 1);
    let model = snapshot::model();
    for (theme, suffix) in THEMES {
        let size = vec2(420.0 + 2.0 * MARGIN, 160.0 + 2.0 * MARGIN);
        let shot = Shot { name: &format!("vertical-favicon-{suffix}"), theme, size, pointer: None };
        let mut bar = VerticalTabBar::default();
        let path = shot.render(&model, |ui, cx| {
            if boo_plugin::favicon::get(tabs.tabs()[1].id).is_none() {
                // A two-tone square stands in for the page's icon.
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [2, 2],
                    &[230, 80, 60, 255, 250, 190, 40, 255, 60, 160, 230, 255, 90, 200, 120, 255],
                );
                let icon = ui.ctx().load_texture("favicon-snapshot", image, egui::TextureOptions::NEAREST);
                boo_plugin::favicon::set(tabs.tabs()[1].id, Some(icon));
            }
            let rect = egui::Rect::from_min_size(pos2(MARGIN, MARGIN), size - vec2(2.0 * MARGIN, 2.0 * MARGIN));
            island(ui, cx, rect, &tabs, true, &mut bar);
        });
        boo_plugin::favicon::set(tabs.tabs()[1].id, None);
        eprintln!("{}", path.display());
    }
}

/// Tabs wrapped into rows (`tabOverflowMode` Wrap), and the vertical list on
/// the pane's right (`verticalTabSide` Right).
#[test]
#[ignore = "renders with wgpu; run with --ignored"]
fn wrapped_tab_bar_snapshots() {
    let many: Vec<String> = (1..=12).map(|i| format!("server {i}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let wrapped = pane(&many, 6);
    let model = snapshot::model();
    for (theme, suffix) in THEMES {
        let size = vec2(640.0 + 2.0 * MARGIN, 300.0 + 2.0 * MARGIN);
        let shot = Shot { name: &format!("tabbar-wrap-{suffix}"), theme, size, pointer: None };
        let mut bar = HorizontalTabBar::default();
        let path = shot.render(&model, |ui, cx| {
            let rect = egui::Rect::from_min_size(pos2(MARGIN, MARGIN), size - vec2(2.0 * MARGIN, 2.0 * MARGIN));
            let tokens = cx.tokens;
            paint_island(ui.painter(), rect, &island_style(tokens, true).fill_only());
            let (strip, _body) = bar.split_wrapped(ui, rect, &wrapped, cx);
            let _ = bar.show_wrapped(ui, strip, &wrapped, true, cx);
        });
        eprintln!("{}", path.display());
    }
    #[cfg(feature = "vertical-tabs")]
    {
        use super::vertical_tab_bar::VerticalTabBar;
        let five = pane(&FIVE, 1);
        for (theme, suffix) in THEMES {
            let size = vec2(420.0 + 2.0 * MARGIN, 220.0 + 2.0 * MARGIN);
            let shot = Shot { name: &format!("vertical-right-{suffix}"), theme, size, pointer: None };
            let mut bar = VerticalTabBar { right: true, ..Default::default() };
            let path = shot.render(&model, |ui, cx| {
                let rect = egui::Rect::from_min_size(pos2(MARGIN, MARGIN), size - vec2(2.0 * MARGIN, 2.0 * MARGIN));
                island(ui, cx, rect, &five, true, &mut bar);
            });
            eprintln!("{}", path.display());
        }
    }
}

/// A parent agent with three helpers, its crew list opened from the badge.
#[test]
#[ignore = "renders with wgpu; run with --ignored"]
fn crew_pop_snapshots() {
    let mut crew = pane(&["zsh", "claude", "README.md"], 1);
    let parent = crew.tabs()[1].id;
    for _ in 0..3 {
        crew.add_helper("/tmp", parent).expect("helper");
    }
    let helpers = crew.helpers_of(1);
    let named = |index: usize, name: &str, state| AgentRow { name: name.into(), ..agent(&crew, index, state) };
    let agents = vec![
        named(1, "lead", State::Working),
        named(helpers[0], "reviewer", State::NeedsInput),
        named(helpers[1], "tests", State::Working),
        named(helpers[2], "docs", State::Done),
    ];
    let mut model = snapshot::model();
    model.agents = Arc::new(agents);
    for ((theme, suffix), open) in THEMES.into_iter().flat_map(|theme| [(theme, false), (theme, true)]) {
        let width = 640.0;
        let size = vec2(width + 2.0 * MARGIN, 220.0 + 2.0 * MARGIN);
        let name = format!("crew-pop-{}-{suffix}", if open { "open" } else { "closed" });
        let shot = Shot { name: &name, theme, size, pointer: None };
        let mut bar = HorizontalTabBar::default();
        let opened = std::cell::Cell::new(!open);
        let path = shot.render(&model, |ui, cx| {
            if !opened.replace(true) {
                super::tab_bar::toggle_crew(ui.ctx(), parent);
            }
            let rect = egui::Rect::from_min_size(pos2(MARGIN, MARGIN), size - vec2(2.0 * MARGIN, 2.0 * MARGIN));
            island(ui, cx, rect, &crew, true, &mut bar);
        });
        eprintln!("{}", path.display());
    }
}
