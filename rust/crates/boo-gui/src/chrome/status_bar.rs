//! The status bar along the bottom: the focused pane's folder and process,
//! the plugins' status items and the segments scripts set over IPC.
//!
//! Each segment is a small rounded chip, an icon and a caption, all one
//! height: bare at rest, filled on hover when it does something. The folder
//! opens a menu (copy, reveal, file tree, new tab); plugin items run a
//! command, open a menu, or open the plugin's own popover above them.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use boo_app::status::Segment as IpcSegment;
use boo_core::remote::RemoteSessionType;
use boo_core::settings::{StatusBarClockFormat, StatusBarPathStyle};
use boo_core::status_layout;
use boo_ipc::command::StatusBarPosition;
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::{paint_icon, Icon, IconSize, Motion, Radius, Size, Space, Type};
use boo_plugin::{StatusItem, StatusSide, Theme, Tone};
use eframe::egui::{self, pos2, vec2, Color32, CursorIcon, Frame, Sense, Stroke};

use super::{ChromeAction, Cx, Keyboard, Part, Slot};
use crate::keys::Action;
use crate::plugin_host::{PluginHost, STATUS_BAR_HEIGHT};
use crate::port_scan::{self, PortServer};

/// A segment's chip.
const CHIP_HEIGHT: f32 = Size::CONTROL_SM - Space::XS;
/// Space inside a chip, either side.
const CHIP_PAD: f32 = Space::SM;
/// Space between chips.
const CHIP_GAP: f32 = Space::XXS;
/// Space between the bar's ends and the first chip.
const EDGE: f32 = Space::SM;
/// The folder's text never gets narrower than this (unless it is shorter).
const MIN_PATH: f32 = 120.0;
/// Other left chips (the branch) shrink to this before the folder does.
const MIN_OTHER: f32 = 56.0;
/// Where the folder and the process sort among plugin items (Swift's
/// segment order: branch 10, path 20, process 30).
const PATH_ORDER: i32 = 20;
const PROCESS_ORDER: i32 = 30;
/// The clock and the pane count on the right (Swift: time 38, pane info 40).
const TIME_ORDER: i32 = 38;
const PANE_INFO_ORDER: i32 = 40;
/// Shells and connections: a prompt, not a process worth showing.
const QUIET: &[&str] = &[
    "zsh", "bash", "fish", "sh", "nu", "dash", "tcsh", "ksh", "login", "ssh", "mosh", "et", "telnet", "docker",
    "kubectl", "podman",
];
/// The connection chip leads the left side, the ports chip sits on the right
/// above the clock and the pane count (Swift: environment 0, ports 55).
const ENVIRONMENT_ORDER: i32 = 0;
const PORTS_ORDER: i32 = 55;

/// The status bar. It remembers which popover is open, so the keyboard
/// goes to its search field.
#[derive(Clone, Copy, Debug, Default)]
pub struct StatusBar {
    popover: Option<egui::Id>,
}

/// What clicking a segment does.
#[derive(Clone, Debug, PartialEq)]
enum Click {
    None,
    /// The folder menu.
    Folder,
    Command(String),
    Menu(Vec<boo_plugin::MenuItem>),
    /// The ports menu: open, copy or stop each listening server.
    Ports(Vec<PortServer>),
    Popover {
        plugin: String,
        key: String,
    },
}

/// One chip, before layout.
#[derive(Clone, Debug)]
struct Segment {
    key: String,
    icon: Option<Icon>,
    text: String,
    tooltip: String,
    color: Color32,
    side: StatusSide,
    order: i32,
    click: Click,
}

/// The ports menu's choices.
#[derive(Clone, Debug, PartialEq)]
enum PortAction {
    Open(PortServer),
    Copy(PortServer),
    Stop(PortServer),
}

/// The folder menu's choices.
#[derive(Clone, Debug, PartialEq)]
enum FolderAction {
    Copy,
    Reveal,
    FileTree,
    NewTab,
}

impl Part for StatusBar {
    fn id(&self) -> &'static str {
        "status-bar"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Bottom
    }

    fn extent(&self, _cx: &Cx) -> f32 {
        STATUS_BAR_HEIGHT
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        if self.popover.is_some() {
            Keyboard::Field
        } else {
            Keyboard::None
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, rect: egui::Rect, cx: &Cx, plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let ctx = ui.ctx().clone();
        let theme = plugins.theme().clone();
        let terminal = plugins.terminal().clone();
        let items = plugins.status_items(cx.core, &ctx);
        let external: Vec<IpcSegment> =
            cx.core.handler().with_state(|state| state.status.segments().cloned().collect());
        let home = std::env::var("HOME").unwrap_or_default();

        let mut segments = Vec::new();
        // Settings › Status Bar: which built-in segments show, and how.
        let look = cx.core.read_settings(Look::from_settings);
        let path = if terminal.is_remote() { terminal.cwd.clone() } else { display_path(&terminal.cwd, &home) };
        let path = styled_path(&path, look.path_style);
        // The explorer's `showPath` decides the path, as in Swift.
        if !path.is_empty() && !look.path_hidden {
            let remote = terminal.is_remote();
            segments.push(Segment {
                key: "path".into(),
                icon: Some(if remote { Icon::Globe } else { Icon::Folder }),
                text: path,
                tooltip: terminal.cwd.clone(),
                color: theme.text_secondary,
                side: StatusSide::Left,
                order: PATH_ORDER,
                click: Click::Folder,
            });
        }
        if let Some(process) = shown_process(&terminal.process) {
            segments.push(Segment {
                key: "process".into(),
                icon: Some(Icon::SquareTerminal),
                text: process.to_string(),
                tooltip: format!("Running {process}"),
                color: theme.text_tertiary,
                side: StatusSide::Left,
                order: PROCESS_ORDER,
                click: Click::None,
            });
        }
        if let Some(format) = look.clock {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
            let unix = now.as_secs() as i64;
            let local = unix + boo_app::recording::local_utc_offset(unix);
            segments.push(Segment {
                key: "time".into(),
                icon: None,
                text: clock_text(format, local),
                tooltip: String::new(),
                color: theme.text_secondary,
                side: StatusSide::Right,
                order: TIME_ORDER,
                click: Click::None,
            });
            ctx.request_repaint_after(until_tick(format, now.subsec_millis(), local));
        }
        if look.pane_info {
            let panes = cx.model.ws.panes();
            let tabs = panes.get(&cx.model.ws.active_pane_id()).map_or(1, |pane| pane.tabs().len());
            segments.push(Segment {
                key: "pane-info".into(),
                icon: None,
                text: pane_info_text(panes.len(), tabs),
                tooltip: String::new(),
                color: theme.text_tertiary,
                side: StatusSide::Right,
                order: PANE_INFO_ORDER,
                click: Click::None,
            });
        }
        // The connection of a remote session or container, first on the left.
        if look.connection {
            if let Some(remote) = &terminal.remote {
                segments.push(connection_segment(remote, &theme));
            }
        }
        // Listening ports of the workspace's terminals. The scan runs on its
        // own thread, only while this setting is on.
        if look.ports {
            let roots = terminal_shell_pids(cx);
            let servers = port_scan::monitor().request(roots, &ctx);
            if !servers.is_empty() {
                segments.push(Segment {
                    key: "ports".into(),
                    icon: None,
                    text: port_scan::label(&servers),
                    tooltip: "Listening ports".into(),
                    color: theme.text_secondary,
                    side: StatusSide::Right,
                    order: PORTS_ORDER,
                    click: Click::Ports(servers),
                });
            }
        }
        plugins.set_status_items(live_keys(&items));
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for item in items {
            let count = counts.entry(item.plugin.clone()).or_insert(0);
            segments.push(plugin_segment(*count, item, &theme));
            *count += 1;
        }
        segments.extend(external_segments(external, &theme));
        let segments = arranged(segments, &look.left_order, &look.right_order);

        let mut actions = Vec::new();
        let mut open = None;
        let mid = rect.center().y;
        let painter = ui.painter().clone();
        let font = Type::Caption.font();
        let galleys: Vec<_> =
            segments.iter().map(|s| painter.layout_no_wrap(s.text.clone(), font.clone(), s.color)).collect();
        let width = |s: &Segment, text: f32| {
            let icon =
                if s.icon.is_some() { IconSize::INLINE + if s.text.is_empty() { 0.0 } else { Space::XS } } else { 0.0 };
            CHIP_PAD * 2.0 + icon + text
        };

        // Each left chip's floor: the folder keeps MIN_PATH of text, the
        // others MIN_OTHER (or all of a shorter text).
        let lefts: Vec<usize> =
            segments.iter().enumerate().filter(|(_, s)| s.side == StatusSide::Left).map(|(i, _)| i).collect();
        let natural: Vec<f32> = lefts.iter().map(|&i| galleys[i].size().x).collect();
        let path = lefts.iter().position(|&i| segments[i].click == Click::Folder);
        // With separators on, a thin line sits in a wider gap between left chips.
        let left_gap = if look.separators { CHIP_GAP + 2.0 * Space::XS } else { CHIP_GAP };
        let chrome: f32 = lefts.iter().map(|&i| width(&segments[i], 0.0) + left_gap).sum();
        let floor: f32 = natural
            .iter()
            .enumerate()
            .map(|(at, text)| text.min(if Some(at) == path { MIN_PATH } else { MIN_OTHER }))
            .sum::<f32>()
            + chrome;

        // Right side first, right to left in reverse order, so the lowest
        // order sits nearest the middle as on the left. It never takes the
        // left side's floor.
        let mut right = rect.right() - EDGE;
        let mut placed: Vec<(usize, egui::Rect)> = Vec::new();
        for (index, segment) in segments.iter().enumerate().rev().filter(|(_, s)| s.side == StatusSide::Right) {
            let w = width(segment, galleys[index].size().x);
            if right - w < rect.left() + EDGE + floor {
                break;
            }
            placed.push((index, egui::Rect::from_center_size(pos2(right - w / 2.0, mid), vec2(w, CHIP_HEIGHT))));
            right -= w + CHIP_GAP;
        }
        // Left side: short of room, the other chips (the branch) give way
        // first, then the folder shortens in the middle.
        let room = right - (rect.left() + EDGE) - chrome - Space::SM;
        let texts = fit_left(&natural, path, room);
        let mut left = rect.left() + EDGE;
        let mut shown: Vec<Option<String>> = vec![None; segments.len()];
        for (at, &index) in lefts.iter().enumerate() {
            let segment = &segments[index];
            let mut text = texts[at];
            if text < natural[at] - 0.5 {
                let fitted = if Some(at) == path {
                    fit_middle(&painter, &segment.text, &font, text)
                } else {
                    fit_end(&painter, &segment.text, &font, text)
                };
                text = painter.layout_no_wrap(fitted.clone(), font.clone(), segment.color).size().x;
                shown[index] = Some(fitted);
            }
            let w = width(segment, text);
            if left + w > right {
                break;
            }
            if at > 0 && look.separators {
                let x = left - left_gap / 2.0;
                let half = CHIP_HEIGHT * 0.3;
                painter.line_segment([pos2(x, mid - half), pos2(x, mid + half)], Stroke::new(1.0, theme.separator));
            }
            placed.push((index, egui::Rect::from_center_size(pos2(left + w / 2.0, mid), vec2(w, CHIP_HEIGHT))));
            left += w + left_gap;
        }

        for (index, chip) in placed {
            let segment = &segments[index];
            let id = egui::Id::unique(("status-segment", &segment.key));
            let clickable = segment.click != Click::None;
            let sense = if clickable { Sense::click() } else { Sense::hover() };
            let mut response = ui.interact(chip, id, sense);
            let popup_id = id.with("popover");
            let popover_open = egui::Popup::is_id_open(&ctx, popup_id);
            let hover = ctx.animate_bool_with_time(
                id,
                clickable && (response.hovered() || popover_open),
                Motion::secs(&ctx, Motion::HOVER),
            );
            if hover > 0.0 {
                painter.rect_filled(chip, Radius::SM, theme.hover_fill.gamma_multiply(hover));
            }
            let color = if clickable && (response.hovered() || popover_open) {
                lift(segment.color, &theme)
            } else {
                segment.color
            };
            let mut x = chip.left() + CHIP_PAD;
            if let Some(icon) = segment.icon {
                paint_icon(&painter, pos2(x + IconSize::INLINE / 2.0, mid), icon, IconSize::INLINE, color);
                x += IconSize::INLINE + Space::XS;
            }
            if !segment.text.is_empty() {
                let text = shown[index].clone().unwrap_or_else(|| segment.text.clone());
                let galley = painter.layout_no_wrap(text, font.clone(), color);
                let top = super::text::cap_top(&galley, Type::Caption.size(), mid);
                painter.with_clip_rect(chip).galley(pos2(x, top), galley, color);
            }
            if clickable {
                response = response.on_hover_cursor(CursorIcon::PointingHand);
            }
            if !segment.tooltip.is_empty() && !popover_open {
                response = response.on_hover_text(Type::Body.rich(&segment.tooltip));
            }
            match &segment.click {
                Click::None => {}
                Click::Folder => {
                    if response.clicked() {
                        folder_menu(!terminal.is_remote()).show_for(&ctx, id, &response);
                    }
                    if let Some(action) = ActionMenu::<FolderAction>::take(&ctx, id) {
                        actions.extend(folder_action(action, &terminal.cwd, cx, &ctx, plugins));
                    }
                }
                Click::Command(command) => {
                    if response.clicked() && plugins.run_status_command(command, cx.core, &ctx) {
                        actions.push(ChromeAction::Refresh);
                    }
                }
                Click::Menu(items) => {
                    if response.clicked() {
                        plugin_menu(items).show_for(&ctx, id, &response);
                    }
                    if let Some(command) = ActionMenu::<String>::take(&ctx, id) {
                        if plugins.run_status_command(&command, cx.core, &ctx) {
                            actions.push(ChromeAction::Refresh);
                        }
                    }
                }
                Click::Ports(servers) => {
                    if response.clicked() {
                        ports_menu(servers).show_for(&ctx, id, &response);
                    }
                    if let Some(action) = ActionMenu::<PortAction>::take(&ctx, id) {
                        port_action(action, &ctx);
                    }
                }
                Click::Popover { plugin, key } => {
                    if response.clicked() {
                        egui::Popup::toggle_id(&ctx, popup_id);
                    }
                    let shown = egui::Popup::new(popup_id, ctx.clone(), chip, response.layer_id)
                        .open_memory(None)
                        .align(egui::RectAlign::TOP_START)
                        .align_alternatives(&[egui::RectAlign::TOP_END, egui::RectAlign::TOP])
                        .gap(Space::XS)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .frame(popover_frame(&theme, &ctx))
                        .show(|ui| plugins.status_popover(plugin, key, ui, cx.core));
                    if let Some(inner) = shown {
                        open = Some(popup_id);
                        if inner.inner {
                            actions.push(ChromeAction::Refresh);
                        }
                    }
                }
            }
        }
        // Keep a popover open after its item scrolled out of the bar? No:
        // an item that is not drawn closes its popover.
        if let Some(old) = self.popover.filter(|old| Some(*old) != open) {
            egui::Popup::close_id(&ctx, old);
        }
        self.popover = open;
        if plugins.take_refresh() {
            actions.push(ChromeAction::Refresh);
        }
        actions
    }
}

/// The segments in the order the bar draws them: the built-in order (by
/// `order`; the right side reversed so the lowest order sits nearest the
/// right edge, as in Swift) with the saved layout merged in. Left chips run
/// left to right, right chips left to right up to the edge.
fn arranged(segments: Vec<Segment>, left_order: &[String], right_order: &[String]) -> Vec<Segment> {
    let side = |side: StatusSide| {
        let mut list: Vec<&Segment> = segments.iter().filter(|s| s.side == side).collect();
        list.sort_by_key(|s| s.order);
        list.into_iter().map(|s| s.key.clone()).collect::<Vec<String>>()
    };
    let mut right = side(StatusSide::Right);
    right.reverse();
    let defaults = status_layout::Arrangement { left: side(StatusSide::Left), right };
    let arrangement = status_layout::arrange(&defaults, left_order, right_order);
    let mut by_key: std::collections::HashMap<String, Segment> =
        segments.into_iter().map(|s| (s.key.clone(), s)).collect();
    let mut out = Vec::new();
    for (ids, side) in [(arrangement.left, StatusSide::Left), (arrangement.right, StatusSide::Right)] {
        for id in ids {
            if let Some(mut segment) = by_key.remove(&id) {
                segment.side = side;
                out.push(segment);
            }
        }
    }
    out
}

/// The shell pids of the active workspace's terminal tabs.
fn terminal_shell_pids(cx: &Cx) -> Vec<i32> {
    let mut pids: Vec<i32> = cx
        .model
        .ws
        .panes()
        .values()
        .flat_map(|pane| pane.tabs())
        .filter(|tab| tab.state.content_type == boo_core::content::ContentType::Terminal)
        .map(|tab| tab.state.shell_pid)
        .filter(|pid| *pid > 0)
        .collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// The connection chip: a coloured dot and `ssh: host` or `docker: web`.
/// The words carry the meaning too, so colour is never the only signal.
fn connection_segment(remote: &RemoteSessionType, theme: &Theme) -> Segment {
    let (kind, color) = match remote {
        RemoteSessionType::Ssh { .. } => ("ssh", theme.info),
        RemoteSessionType::Mosh { .. } => ("mosh", theme.info),
        RemoteSessionType::Container { tool, .. } => (tool.label(), theme.accent),
    };
    let name = remote.display_name();
    Segment {
        key: "environment".into(),
        icon: None,
        text: format!("\u{25CF} {kind}: {name}"),
        tooltip: String::new(),
        color,
        side: StatusSide::Left,
        order: ENVIRONMENT_ORDER,
        click: Click::None,
    }
}

/// The ports menu: for each server a header, then open, copy and stop.
fn ports_menu(servers: &[PortServer]) -> ActionMenu<PortAction> {
    let mut menu = ActionMenu::new();
    for (index, server) in servers.iter().enumerate() {
        if index > 0 {
            menu.separator();
        }
        let title = format!("localhost:{}  {}", server.port, server.process);
        menu.add(MenuItem::new(format!("label-{index}"), title).enabled(false), PortAction::Open(server.clone()));
        menu.add(
            MenuItem::new(format!("open-{index}"), "Open in Browser").icon(Icon::ExternalLink),
            PortAction::Open(server.clone()),
        );
        menu.add(MenuItem::new(format!("copy-{index}"), "Copy URL").icon(Icon::Copy), PortAction::Copy(server.clone()));
        menu.add(
            MenuItem::new(format!("stop-{index}"), "Stop").icon(Icon::CircleStop),
            PortAction::Stop(server.clone()),
        );
    }
    menu
}

fn port_action(action: PortAction, ctx: &egui::Context) {
    match action {
        PortAction::Open(server) => {
            let _ = crate::content_view::open_externally(&server.url());
        }
        PortAction::Copy(server) => ctx.copy_text(server.url()),
        PortAction::Stop(server) => {
            let monitor = port_scan::monitor();
            // The check scans, so keep it off the UI thread.
            let roots = monitor.roots();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                port_scan::stop(&server, &roots);
                ctx.request_repaint();
            });
        }
    }
}

/// The frame of popovers: the menus' floating surface.
fn popover_frame(theme: &Theme, ctx: &egui::Context) -> Frame {
    Frame::new()
        .fill(theme.floating)
        .stroke(Stroke::new(1.0, theme.border))
        .corner_radius(Radius::corners(Radius::ISLAND))
        .shadow(ctx.global_style().visuals.popup_shadow)
        .inner_margin(Space::margin(Space::XS))
}

/// A segment's color one step stronger, for hover.
fn lift(color: Color32, theme: &Theme) -> Color32 {
    if color == theme.text_secondary || color == theme.text_tertiary {
        theme.text
    } else {
        color
    }
}

/// Text color of a status item's tone.
fn tone_color(theme: &Theme, tone: Tone) -> Color32 {
    match tone {
        Tone::Normal => theme.text_secondary,
        Tone::Accent => theme.accent,
        Tone::Warning => theme.warning,
        Tone::Error => theme.error,
        Tone::Success => theme.success,
    }
}

/// The bar key, display name and default side of each plugin item, keyed as
/// [`plugin_segment`] does.
pub fn live_keys(items: &[StatusItem]) -> Vec<(String, String, bool)> {
    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    items
        .iter()
        .map(|item| {
            let count = counts.entry(item.plugin.as_str()).or_insert(0);
            let key = format!("plugin/{}/{count}", item.plugin);
            *count += 1;
            let name = format!("{} {}", item.plugin, item.text).trim().to_string();
            (key, name, item.side == StatusSide::Left)
        })
        .collect()
}

fn plugin_segment(index: usize, item: StatusItem, theme: &Theme) -> Segment {
    let click = if let Some(key) = item.popover {
        Click::Popover { plugin: item.plugin.clone(), key }
    } else if !item.menu.is_empty() {
        Click::Menu(item.menu)
    } else if let Some(command) = item.command {
        Click::Command(command)
    } else {
        Click::None
    };
    Segment {
        key: format!("plugin/{}/{index}", item.plugin),
        icon: item.icon,
        text: item.text,
        tooltip: item.tooltip,
        color: tone_color(theme, item.tone),
        side: item.side,
        order: item.order,
        click,
    }
}

/// The segments scripts set with `statusbar.set`, highest priority first
/// (nearest the middle), after the plugins' items.
fn external_segments(mut segments: Vec<IpcSegment>, theme: &Theme) -> Vec<Segment> {
    segments.sort_by(|a, b| b.priority.cmp(&a.priority).then(a.id.cmp(&b.id)));
    segments
        .into_iter()
        .enumerate()
        .map(|(index, s)| {
            let side = match s.position {
                StatusBarPosition::Left => StatusSide::Left,
                StatusBarPosition::Right => StatusSide::Right,
            };
            Segment {
                key: format!("ipc/{}", s.id),
                icon: s.icon.as_deref().map(|name| Icon::from_lucide(name).unwrap_or_else(|| Icon::from_symbol(name))),
                text: s.text,
                tooltip: String::new(),
                color: s.tint.as_deref().and_then(|tint| tint_color(tint, theme)).unwrap_or(theme.text_secondary),
                side,
                // Left runs by ascending order; the right side is laid out
                // reversed, so a higher order puts a higher priority nearer
                // the middle.
                order: if side == StatusSide::Left { 1000 + index as i32 } else { 2000 - index as i32 },
                click: Click::None,
            }
        })
        .collect()
}

/// A script's tint: a color name or `#rrggbb`.
fn tint_color(tint: &str, theme: &Theme) -> Option<Color32> {
    match tint.to_ascii_lowercase().as_str() {
        "red" | "error" => Some(theme.error),
        "green" | "success" => Some(theme.success),
        "yellow" | "orange" | "warning" => Some(theme.warning),
        "blue" | "info" => Some(theme.info),
        "accent" => Some(theme.accent),
        "muted" | "gray" | "grey" => Some(theme.text_tertiary),
        hex => Color32::from_hex(hex).ok(),
    }
}

/// The folder chip's menu. A remote folder can only be copied.
fn folder_menu(local: bool) -> ActionMenu<FolderAction> {
    let mut menu = ActionMenu::new();
    menu.add(MenuItem::new("copy", "Copy Path").icon(Icon::Copy), FolderAction::Copy);
    if local {
        menu.add(MenuItem::new("reveal", reveal_label()).icon(Icon::FolderOpen), FolderAction::Reveal);
        menu.add(MenuItem::new("tree", "Open in File Tree").icon(Icon::FolderTree), FolderAction::FileTree);
        menu.separator();
        menu.add(
            MenuItem::new("tab", "Open in New Tab").icon(Icon::SquareTerminal).shortcut("Primary+T"),
            FolderAction::NewTab,
        );
    }
    menu
}

fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Reveal in Finder"
    } else if cfg!(target_os = "windows") {
        "Show in Explorer"
    } else {
        "Open Containing Folder"
    }
}

/// The file tree plugin's panel; it follows the terminal's folder.
const FILE_TREE: &str = "file-tree-local";

fn folder_action(
    action: FolderAction,
    cwd: &str,
    cx: &Cx,
    ctx: &egui::Context,
    plugins: &mut PluginHost,
) -> Vec<ChromeAction> {
    match action {
        FolderAction::Copy => {
            ctx.copy_text(cwd.to_string());
            Vec::new()
        }
        FolderAction::Reveal => {
            let _ = crate::plugin_host::reveal(cwd);
            Vec::new()
        }
        FolderAction::FileTree => {
            plugins.select_panel(FILE_TREE);
            if cx.model.sidebar_visible {
                Vec::new()
            } else {
                vec![ChromeAction::Run(Action::ToggleSidebar)]
            }
        }
        FolderAction::NewTab => vec![ChromeAction::Run(Action::NewTab)],
    }
}

/// A plugin item's menu, shown natively.
fn plugin_menu(items: &[boo_plugin::MenuItem]) -> ActionMenu<String> {
    let mut menu = ActionMenu::new();
    for (index, item) in items.iter().enumerate() {
        match item {
            boo_plugin::MenuItem::Action { title, command, checked } => {
                let entry = MenuItem::new(format!("{index}"), title.clone());
                let entry = if *checked { entry.checked(true) } else { entry };
                menu.add(entry, command.clone());
            }
            boo_plugin::MenuItem::Label(text) => {
                menu.add(MenuItem::new(format!("{index}"), text.clone()).enabled(false), String::new());
            }
            boo_plugin::MenuItem::Separator => {
                menu.separator();
            }
        }
    }
    menu
}

/// The foreground process worth a segment: not a shell at its prompt, not
/// the connection of a remote session.
fn shown_process(process: &str) -> Option<&str> {
    let name = process.trim();
    let base = name.rsplit('/').next().unwrap_or(name).trim_start_matches('-');
    (!base.is_empty() && !QUIET.contains(&base)).then_some(base)
}

/// `cwd` with the home folder written `~`.
fn display_path(cwd: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return cwd.to_string();
    }
    if cwd == home {
        return "~".into();
    }
    match cwd.strip_prefix(home) {
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => cwd.to_string(),
    }
}

/// The Status Bar settings the bar's own segments follow.
struct Look {
    path_hidden: bool,
    path_style: StatusBarPathStyle,
    /// The clock's format, `None` when the clock is hidden.
    clock: Option<StatusBarClockFormat>,
    pane_info: bool,
    separators: bool,
    ports: bool,
    connection: bool,
    left_order: Vec<String>,
    right_order: Vec<String>,
}

impl Look {
    fn from_settings<S: boo_core::settings::SettingsStore>(s: &boo_core::settings::AppSettings<S>) -> Self {
        Self {
            path_hidden: s.is_status_bar_segment_hidden("path"),
            path_style: s.status_bar_path_style(),
            clock: (!s.is_status_bar_segment_hidden("time")).then(|| s.status_bar_clock_format()),
            pane_info: !s.is_status_bar_segment_hidden("pane-info"),
            separators: s.status_bar_separators(),
            ports: !s.is_status_bar_segment_hidden("ports"),
            connection: !s.is_status_bar_segment_hidden("environment"),
            left_order: s.status_bar_left_order(),
            right_order: s.status_bar_right_order(),
        }
    }
}

/// The folder as Settings › Status Bar › Path shows it: whole, its last
/// component, or fish-style with every component but the last cut to one
/// character (two after a dot, so `.config` stays readable).
fn styled_path(path: &str, style: StatusBarPathStyle) -> String {
    match style {
        StatusBarPathStyle::Abbreviated => path.to_string(),
        StatusBarPathStyle::LastComponent => {
            if path == "~" || path == "/" || path.is_empty() {
                return path.to_string();
            }
            path.trim_end_matches('/').rsplit('/').next().unwrap_or(path).to_string()
        }
        StatusBarPathStyle::Compact => {
            let mut parts: Vec<String> = path.split('/').map(str::to_string).collect();
            let last = parts.len().saturating_sub(1);
            for part in parts.iter_mut().take(last) {
                if part.is_empty() || part == "~" {
                    continue;
                }
                let keep = if part.starts_with('.') { 2 } else { 1 };
                *part = part.chars().take(keep).collect();
            }
            parts.join("/")
        }
    }
}

/// The clock at `local` (seconds since the epoch, in local time), in the
/// chosen format: `14:05`, `14:05:09`, `2:05 PM` or `Fri 30 14:05`.
fn clock_text(format: StatusBarClockFormat, local: i64) -> String {
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    let (hour, minute, second) = (secs / 3600, secs % 3600 / 60, secs % 60);
    match format {
        StatusBarClockFormat::HoursMinutes => format!("{hour:02}:{minute:02}"),
        StatusBarClockFormat::HoursMinutesSeconds => format!("{hour:02}:{minute:02}:{second:02}"),
        StatusBarClockFormat::TwelveHour => {
            let half = if hour < 12 { "AM" } else { "PM" };
            let twelve = if hour % 12 == 0 { 12 } else { hour % 12 };
            format!("{twelve}:{minute:02} {half}")
        }
        StatusBarClockFormat::DateTime => {
            // 1970-01-01 was a Thursday.
            const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
            let weekday = WEEKDAYS[days.rem_euclid(7) as usize];
            format!("{weekday} {} {hour:02}:{minute:02}", day_of_month(days))
        }
    }
}

/// The day of the month of `days` since 1970-01-01 (Howard Hinnant's
/// civil_from_days).
fn day_of_month(days: i64) -> i64 {
    let z = days + 719_468;
    let doe = z - z.div_euclid(146_097) * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    doy - (153 * mp + 2) / 5 + 1
}

/// How long until the clock shows something new: the next second, or the
/// next minute when it shows no seconds.
fn until_tick(format: StatusBarClockFormat, millis: u32, local: i64) -> Duration {
    let ms = if format.shows_seconds() {
        1000 - u64::from(millis)
    } else {
        (60 - local.rem_euclid(60) as u64) * 1000 - u64::from(millis)
    };
    Duration::from_millis(ms.max(1))
}

/// `2 panes • 3 tabs`, as Swift writes it; the tabs only past one.
fn pane_info_text(panes: usize, tabs: usize) -> String {
    let mut text = format!("{panes} pane{}", if panes == 1 { "" } else { "s" });
    if tabs > 1 {
        text.push_str(&format!(" \u{2022} {tabs} tabs"));
    }
    text
}

/// `text` cut to `keep` characters with `…` in the middle, keeping more of
/// the end (the folder you are in) than of the start.
fn truncate_middle(text: &str, keep: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= keep {
        return text.to_string();
    }
    if keep <= 1 {
        return "…".into();
    }
    let room = keep - 1;
    let head = room / 3;
    let tail = room - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// How wide each left chip's text may be in `room` points, from its
/// `natural` width: the chips other than the folder (`path`) shrink first,
/// evenly from the widest, to [`MIN_OTHER`]; then the folder, to
/// [`MIN_PATH`]. What still does not fit drops off the end.
fn fit_left(natural: &[f32], path: Option<usize>, room: f32) -> Vec<f32> {
    let mut texts = natural.to_vec();
    let excess = |texts: &[f32]| texts.iter().sum::<f32>() - room;
    if excess(&texts) <= 0.0 {
        return texts;
    }
    let others: Vec<usize> = (0..texts.len()).filter(|&at| Some(at) != path).collect();
    let widths: Vec<f32> = others.iter().map(|&at| texts[at]).collect();
    let target = (widths.iter().sum::<f32>() - excess(&texts)).max(0.0);
    let cap = super::tab_bar::shared_cap(&widths, target).max(MIN_OTHER);
    for &at in &others {
        texts[at] = texts[at].min(cap);
    }
    if let Some(at) = path {
        let over = excess(&texts);
        if over > 0.0 {
            texts[at] = (texts[at] - over).max(MIN_PATH.min(natural[at]));
        }
    }
    texts
}

/// The longest prefix of `text`, ending in an ellipsis, that fits `width`.
fn fit_end(painter: &egui::Painter, text: &str, font: &egui::FontId, width: f32) -> String {
    let measure = |s: &str| painter.layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE).size().x;
    let chars: Vec<char> = text.chars().collect();
    let cut = |keep: usize| -> String {
        let mut out: String = chars[..keep].iter().collect::<String>().trim_end().to_string();
        out.push('…');
        out
    };
    let (mut low, mut high) = (0, chars.len());
    while low < high {
        let mid = (low + high).div_ceil(2);
        if measure(&cut(mid)) <= width {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    if low == chars.len() {
        text.to_string()
    } else {
        cut(low)
    }
}

/// The longest middle-truncation of `text` that fits `width`.
fn fit_middle(painter: &egui::Painter, text: &str, font: &egui::FontId, width: f32) -> String {
    let measure = |s: &str| painter.layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE).size().x;
    let (mut low, mut high) = (1, text.chars().count());
    while low < high {
        let mid = (low + high).div_ceil(2);
        if measure(&truncate_middle(text, mid)) <= width {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    truncate_middle(text, low)
}

#[cfg(test)]
mod tests {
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
        let out = arranged(segments, &[], &[]);
        assert_eq!(keys(&out, StatusSide::Left), ["environment", "process"]);
        assert_eq!(keys(&out, StatusSide::Right), ["ports", "pane-info", "time"]);
    }

    #[test]
    fn a_saved_layout_moves_chips_across_sides() {
        let segments = vec![
            chip("path", StatusSide::Left, PATH_ORDER),
            chip("process", StatusSide::Left, PROCESS_ORDER),
            chip("time", StatusSide::Right, TIME_ORDER),
        ];
        let left = vec!["process".to_string()];
        let right = vec!["time".to_string(), "path".to_string()];
        let out = arranged(segments, &left, &right);
        assert_eq!(keys(&out, StatusSide::Left), ["process"]);
        assert_eq!(keys(&out, StatusSide::Right), ["time", "path"]);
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
}
