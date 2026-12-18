use super::*;

/// The workspaces of the search list in sections, each `(section, index)`,
/// every one once: Needs attention (input or an error, not the active one),
/// Recent (the first [`RECENT_WORKSPACES`] of `order`), one section per
/// group, then the rest. Inside a section the order is `order` (most
/// recently shown first). With nothing to sort, all go under Workspaces.
pub fn workspace_sections(
    order: &[usize],
    statuses: &[Status],
    active: Option<usize>,
    group_of: &[Option<usize>],
    groups: &[&str],
) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::with_capacity(order.len());
    let taken = |out: &Vec<(String, usize)>, index: usize| out.iter().any(|(_, i)| *i == index);
    for &index in order {
        let asks = statuses.get(index).is_some_and(|s| s.attention());
        if asks && Some(index) != active {
            out.push((ATTENTION.into(), index));
        }
    }
    for &index in order {
        if out.iter().filter(|(s, _)| s == RECENT_WORKSPACES_SECTION).count() == RECENT_WORKSPACES {
            break;
        }
        if !taken(&out, index) {
            out.push((RECENT_WORKSPACES_SECTION.into(), index));
        }
    }
    for (group, name) in groups.iter().enumerate() {
        for &index in order {
            if group_of.get(index).copied().flatten() == Some(group) && !taken(&out, index) {
                out.push(((*name).to_string(), index));
            }
        }
    }
    let rest: Vec<usize> = order.iter().copied().filter(|&index| !taken(&out, index)).collect();
    let title = if out.is_empty() { WORKSPACES } else { OTHER_WORKSPACES };
    out.extend(rest.into_iter().map(|index| (title.to_string(), index)));
    out
}

/// The agents of a workspace in one word: the state that most wants a look
/// (needs input, then errors, then working, then done) and how many are in it.
pub fn agent_summary(rows: &[AgentRow]) -> Option<(State, usize)> {
    let urgency = |state: State| match state {
        State::NeedsInput => 0,
        State::Error => 1,
        State::Working => 2,
        State::Done => 3,
    };
    let state = rows.iter().map(|row| row.state).min_by_key(|state| urgency(*state))?;
    Some((state, rows.iter().filter(|row| row.state == state).count()))
}

pub(super) fn agent_label(state: State, count: usize) -> String {
    let word = match state {
        State::NeedsInput => "needs input",
        State::Error => "error",
        State::Working => "working",
        State::Done => "done",
    };
    if count > 1 {
        format!("{count} {word}")
    } else {
        word.to_string()
    }
}

/// A file's icon by its extension.
pub fn file_icon(name: &str) -> Icon {
    let ext = name.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "bmp" | "tiff" | "heic" => Icon::FileImage,
        "md" | "markdown" | "txt" | "rst" | "pdf" | "log" => Icon::FileText,
        "rs" | "swift" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "py" | "go" | "c" | "h" | "cc" | "cpp" | "hpp" | "m"
        | "zig" | "java" | "kt" | "rb" | "php" | "sh" | "bash" | "zsh" | "fish" | "lua" | "json" | "toml" | "yaml"
        | "yml" | "html" | "css" | "scss" | "vue" | "svelte" | "sql" | "xml" => Icon::FileCode,
        _ => Icon::File,
    }
}

/// `path` with the home folder as `~`.
pub(super) fn tilde(path: &str, home: Option<&str>) -> String {
    match home.filter(|h| !h.is_empty()).and_then(|h| path.strip_prefix(h)) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// Every tab of every workspace of this window, workspaces in bar order,
/// panes in split order.
pub(super) fn collect_tabs(cx: &Cx) -> Vec<TabEntry> {
    cx.core.handler().with_state(|state| {
        let mut out = Vec::new();
        for info in &cx.model.workspaces {
            let Some(ws) = state.windows.iter().flat_map(|w| w.workspaces.iter()).find(|w| w.id == info.id) else {
                continue;
            };
            let leaves = ws.split_tree().leaf_ids();
            // Tiled panes first, then floating and minimised ones. Choosing a
            // minimised pane's tab restores it (`select_tab`).
            let hidden_panes = ws.out_of_layout_ids();
            for (place, pane_id) in leaves.iter().chain(&hidden_panes).enumerate() {
                let hidden = if place < leaves.len() {
                    None
                } else if ws.is_floating(*pane_id) {
                    Some("floating")
                } else {
                    Some("minimised")
                };
                let Some(pane) = ws.pane(*pane_id) else { continue };
                for (index, tab) in pane.tabs().iter().enumerate() {
                    let title = match tab.title() {
                        "" => boo_core::path::last_path_component(tab.working_directory()).to_string(),
                        title => title.to_string(),
                    };
                    out.push(TabEntry {
                        workspace: info.id,
                        workspace_name: info.name.clone(),
                        pane: *pane_id,
                        pane_number: (hidden.is_none() && leaves.len() > 1).then_some(place + 1),
                        hidden,
                        index,
                        title: if title.is_empty() { "Tab".into() } else { title },
                        kind: tab.state.content_type,
                    });
                }
            }
        }
        out
    })
}

fn tab_icon(kind: ContentType) -> Icon {
    match kind {
        ContentType::Terminal => Icon::SquareTerminal,
        ContentType::Browser => Icon::Globe,
        ContentType::Editor => Icon::FileCode,
        ContentType::ImageViewer => Icon::FileImage,
        ContentType::PdfViewer | ContentType::MarkdownPreview => Icon::FileText,
        ContentType::CastPlayer | ContentType::VideoPlayer => Icon::Film,
        ContentType::PluginView => Icon::Puzzle,
    }
}

/// The tab items. Pure, for tests.
pub(super) fn tab_items(tabs: &[TabEntry]) -> Vec<(Target, Item)> {
    tabs.iter()
        .map(|tab| {
            let place = match (tab.pane_number, tab.hidden) {
                (_, Some(state)) => format!(" \u{00B7} {state} pane"),
                (Some(n), None) => format!(" \u{00B7} pane {n}"),
                (None, None) => String::new(),
            };
            let subtitle = format!("{}{place}", tab.workspace_name);
            let item = Item::new(format!("t:{}:{}", tab.pane, tab.index), tab.title.clone())
                .subtitle(subtitle.clone())
                .keywords(prefixed(TAB_PREFIX, &format!("{} {subtitle}", tab.title)))
                .icon(tab_icon(tab.kind))
                .section(TABS);
            (Target::Tab { workspace: tab.workspace, pane: tab.pane, index: tab.index }, item)
        })
        .collect()
}

/// The agent items, those waiting for the user first. `tint` colors a state.
/// Pure, for tests.
pub(super) fn agent_items(
    agents: &[AgentRow],
    workspaces: &[WorkspaceInfo],
    tint: impl Fn(State) -> Color32,
) -> Vec<(Target, Item)> {
    let mut rows: Vec<&AgentRow> = agents.iter().collect();
    rows.sort_by_key(|row| !row.attention);
    rows.into_iter()
        .map(|row| {
            let workspace = workspaces.iter().find(|ws| ws.tabs.contains(&row.tab)).map(|ws| ws.name.as_str());
            let title = if row.name.is_empty() { row.handle.clone() } else { row.name.clone() };
            let subtitle = match workspace {
                Some(name) => format!("{} \u{00B7} {name}", row.handle),
                None => row.handle.clone(),
            };
            let mut item = Item::new(format!("a:{}", row.tab), title.clone())
                .subtitle(subtitle.clone())
                .keywords(prefixed(AGENT_PREFIX, &format!("{title} {subtitle} {}", row.detail)))
                .icon(Icon::Bot)
                .detail(agent_label(row.state, 1))
                .detail_tint(tint(row.state))
                .section(AGENTS);
            if row.attention {
                item = item.boost(ATTENTION_BOOST);
            }
            (Target::Agent(row.tab), item)
        })
        .collect()
}

/// The Recently Closed items, newest first, under the tab prefix. Pure,
/// for tests.
pub(super) fn closed_items(closed: &[(ClosedKind, String, u64)], now: u64) -> Vec<(Target, Item)> {
    closed
        .iter()
        .enumerate()
        .map(|(place, (kind, name, closed_at))| {
            let (what, icon) = match kind {
                ClosedKind::Tab(content) => ("Tab", tab_icon(*content)),
                ClosedKind::Pane(_) => ("Pane", Icon::Columns2),
                ClosedKind::Workspace => ("Workspace", Icon::LayoutGrid),
            };
            let subtitle = format!("{what} \u{00B7} closed {}", closed::age_label(*closed_at, now));
            let item = Item::new(format!("x:{place}:{closed_at}"), name.clone())
                .subtitle(subtitle)
                .keywords(prefixed(TAB_PREFIX, &format!("{name} closed reopen {what}")))
                .icon(icon)
                .section(CLOSED);
            (Target::Closed { place, closed_at: *closed_at }, item)
        })
        .collect()
}

/// The Open Recent workspaces, newest first: (name, folder, when it
/// closed). Pure, for tests.
pub(super) fn recent_items(recent: &[(String, String, u64)], now: u64) -> Vec<(Target, Item)> {
    recent
        .iter()
        .map(|(name, folder, closed_at)| {
            let subtitle = format!("{folder} \u{00B7} closed {}", closed::age_label(*closed_at, now));
            let item = Item::new(format!("r:{folder}"), name.clone())
                .subtitle(subtitle)
                .keywords(format!("{folder} recent open workspace"))
                .icon(Icon::FolderOpen)
                .section(OPEN_RECENT);
            (Target::Recent(folder.clone()), item)
        })
        .collect()
}

/// The command items, with their shortcuts as keycaps. The switcher's own
/// command is left out. Pure, for tests.
pub(super) fn command_items(commands: &[Command], mac: bool) -> Vec<(Target, Item)> {
    commands
        .iter()
        .filter(|command| command.id != "app.quick_switcher")
        .map(|command| {
            let menu = command.menu.clone().unwrap_or_default();
            let mut item = Item::new(format!("c:{}", command.id), command.title.clone())
                .subtitle(menu.clone())
                .keywords(prefixed(COMMAND_PREFIX, &format!("{} {menu}", command.title)))
                .icon(Icon::Command)
                .disabled(!command.enabled)
                .section(COMMANDS);
            let label = command.shortcut.as_deref().and_then(Shortcut::parse).map(|s| s.label(mac));
            if let Some(label) = label {
                item = item.shortcut(&label);
            }
            (Target::Command(command.id.clone()), item)
        })
        .collect()
}

/// The file items: the recently opened ones first, then the listing's
/// files not among them. Pure, for tests.
pub(super) fn file_items(listing: Option<&Listing>, recent: &[String], home: Option<&str>) -> Vec<(Target, Item)> {
    let mut out = Vec::new();
    let root = listing.map(|l| l.root.to_string_lossy().into_owned());
    let relative = |path: &str| -> Option<String> {
        let root = root.as_deref()?;
        path.strip_prefix(root)?.strip_prefix('/').map(str::to_string)
    };
    for (rank, path) in recent.iter().enumerate() {
        let (dir, name) = walk::split(path);
        let folder = match relative(path) {
            Some(rel) => walk::split(&rel).0.to_string(),
            None => tilde(dir, home),
        };
        let item = Item::new(format!("f:{path}"), name)
            .subtitle(folder)
            .match_subtitle()
            .keywords(prefixed(FILE_PREFIX, path))
            .icon(file_icon(name))
            .section(RECENT_SECTION)
            .boost(RECENT_BOOST + (RECENT_FILES - rank.min(RECENT_FILES)) as i32 / 4);
        out.push((Target::File(path.clone()), item));
    }
    if let (Some(listing), Some(root)) = (listing, root.as_deref()) {
        out.reserve(listing.files.len());
        for rel in &listing.files {
            let path = format!("{}/{rel}", root.trim_end_matches('/'));
            if recent.contains(&path) {
                continue;
            }
            let (dir, name) = walk::split(rel);
            let item = Item::new(format!("f:{path}"), name)
                .subtitle(dir)
                .match_subtitle()
                .keywords(prefixed(FILE_PREFIX, rel))
                .icon(file_icon(name))
                .section(FILES);
            out.push((Target::File(path), item));
        }
    }
    out
}

/// Remembers `path` as the most recently opened file.
pub(super) fn remember(recent: &mut Vec<String>, path: &str) {
    recent.retain(|p| p != path);
    recent.insert(0, path.to_string());
    recent.truncate(RECENT_FILES);
}

/// Opens a file in its viewer tab, an editor for text, or the system's app.
pub(super) fn open_file(cx: &Cx, path: &str, external: bool) {
    if !external {
        if let Some(kind) = files::content_type_for(path) {
            if cx.core.open_tab(kind, path).is_some() {
                return;
            }
        } else if files::looks_like_text(path) && cx.core.open_tab(ContentType::Editor, path).is_some() {
            return;
        }
    }
    // Nothing to show a failure in once the picker closed.
    let _ = crate::content_view::open_externally(path);
}

pub(super) fn previous_id() -> egui::Id {
    egui::Id::unique("boo.quick_switcher.previous")
}

/// The workspace shown before the current one (Cmd+0 goes back to it), as
/// the quick switcher saw it last frame.
pub fn previous_workspace(ctx: &egui::Context) -> Option<Id> {
    ctx.data(|d| d.get_temp::<Option<Id>>(previous_id())).flatten()
}
