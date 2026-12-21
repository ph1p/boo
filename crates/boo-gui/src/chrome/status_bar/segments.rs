use super::*;

/// The servers with the terminal each one was started in.
pub(super) fn listening(servers: Vec<PortServer>, shells: &[TerminalShell]) -> Vec<Listening> {
    servers
        .into_iter()
        .filter_map(|server| {
            let shell = shells.iter().find(|shell| shell.pid == server.shell)?.clone();
            Some(Listening { server, shell })
        })
        .collect()
}

/// The connection chip: a coloured dot and `ssh: host` or `docker: web`.
/// The words carry the meaning too, so colour is never the only signal.
pub(super) fn connection_segment(remote: &RemoteSessionType, theme: &Theme) -> Segment {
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

/// The ports menu: for each server a header with its workspace, then show,
/// open, copy and stop.
pub(super) fn ports_menu(servers: &[Listening]) -> ActionMenu<PortAction> {
    let mut menu = ActionMenu::new();
    for (index, Listening { server, shell }) in servers.iter().enumerate() {
        if index > 0 {
            menu.separator();
        }
        let title = format!("localhost:{}  {}  \u{00B7}  {}", server.port, server.process, shell.workspace);
        menu.add(MenuItem::new(format!("label-{index}"), title).enabled(false), PortAction::Open(server.clone()));
        menu.add(
            MenuItem::new(format!("show-{index}"), "Go to Pane").icon(Icon::SquareTerminal),
            PortAction::Show(shell.tab),
        );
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

pub(super) fn port_action(action: PortAction, ctx: &egui::Context) -> Option<ChromeAction> {
    match action {
        PortAction::Show(tab) => return Some(ChromeAction::ShowTab(tab)),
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
    None
}

/// The frame of popovers: the menus' floating surface.
pub(in crate::chrome) fn popover_frame(theme: &Theme, ctx: &egui::Context) -> Frame {
    Frame::new()
        .fill(theme.floating)
        .stroke(Stroke::new(1.0, theme.border))
        .corner_radius(Radius::corners(Radius::ISLAND))
        .shadow(ctx.global_style().visuals.popup_shadow)
        .inner_margin(Space::margin(Space::XS))
}

/// A segment's color one step stronger, for hover.
pub(super) fn lift(color: Color32, theme: &Theme) -> Color32 {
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

/// The layout key of a plugin item: `plugin/<plugin>/<id>`, or its position
/// among the plugin's items when it has no id.
pub(super) fn plugin_key(item: &StatusItem, index: usize) -> String {
    match item.id.as_str() {
        "" => format!("plugin/{}/{index}", item.plugin),
        id => format!("plugin/{}/{id}", item.plugin),
    }
}

/// A shown segment as Settings lists it, named `name`, with its order.
pub(super) fn entry(segment: &Segment, name: String) -> (StatusEntry, i32) {
    let entry =
        StatusEntry { key: segment.key.clone(), name, icon: segment.icon, left: segment.side == StatusSide::Left };
    (entry, segment.order)
}

/// Takes an icon glyph that leads `text` (as in `format!("{} 3", Icon::Bug)`)
/// out into the chip's icon slot: inline, the font draws it on the text's
/// baseline, higher than the chip centres its icons.
fn split_icon(text: String) -> (Option<Icon>, String) {
    let mut chars = text.chars();
    let Some(icon) = chars.next().and_then(|c| Icon::ALL.iter().copied().find(|icon| icon.char() == c)) else {
        return (None, text);
    };
    (Some(icon), chars.as_str().trim_start().to_string())
}

pub(super) fn plugin_segment(index: usize, item: StatusItem, theme: &Theme) -> Segment {
    let key = plugin_key(&item, index);
    let click = if let Some(key) = item.popover {
        Click::Popover { plugin: item.plugin.clone(), key }
    } else if !item.menu.is_empty() {
        Click::Menu(item.menu)
    } else if let Some(command) = item.command {
        Click::Command(command)
    } else {
        Click::None
    };
    let (icon, text) = match item.icon {
        Some(icon) => (Some(icon), item.text),
        None => split_icon(item.text),
    };
    Segment {
        key,
        icon,
        text,
        tooltip: item.tooltip,
        color: tone_color(theme, item.tone),
        side: item.side,
        order: item.order,
        click,
    }
}

/// The segments scripts set with `statusbar.set`, highest priority first
/// (nearest the middle), after the plugins' items.
pub(super) fn external_segments(mut segments: Vec<IpcSegment>, theme: &Theme) -> Vec<Segment> {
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
pub(super) fn folder_menu(local: bool) -> ActionMenu<FolderAction> {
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

pub(super) fn folder_action(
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
pub(super) fn plugin_menu(items: &[boo_plugin::MenuItem]) -> ActionMenu<String> {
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
