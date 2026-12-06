//! Go to Anything: one picker for the window's workspaces, agents, tabs,
//! commands and the files of the active folder. Cmd+P (Ctrl+Shift+G off
//! macOS) opens it with a search field; an empty query lists workspaces
//! (most recently used first), agents (those needing attention first), the
//! files recently opened here, then tabs, recently closed tabs and
//! workspaces, commands and every file under the folder (listed off the UI
//! thread, without git-ignored ones). Typing ranks
//! across all of them; a leading `>` (commands), `@` (agents), `#` (tabs) or
//! `/` (files) narrows to one kind. Ctrl+Tab opens it without a search field
//! and with workspaces only: it steps through them while Ctrl is held and
//! shows the selected one when Ctrl is released.
//!
//! Plugin commands are not listed: the plugin host keeps its command list
//! private, so only the app's own commands are.

use std::path::PathBuf;
use std::time::Duration;

use boo_core::agents::State;
use boo_core::closed::{self, ClosedKind};
use boo_core::content::ContentType;
use boo_core::Id;
use boo_plugin::picker::walk::{self, Listing};
use boo_plugin::picker::{self, Event, Hint, Item, Picker};
use boo_plugin::poll::{self, Task};
use boo_plugin::style::{Icon, Size};
use boo_plugin::{files, Command, Shortcut};
use eframe::egui::{self, Color32};

use super::agent_status::Status;
use super::{workspace_menu, workspace_row, ChromeAction, Cx, Keyboard, Part, Slot};
use crate::keys::Action;
use crate::workspaces::{rows_for, AgentRow, WorkspaceInfo};

/// How often a cycling switcher looks at Ctrl when no event wakes it.
const CTRL_POLL: Duration = Duration::from_millis(50);
/// The most files listed from a folder.
const FILE_LIMIT: usize = 20_000;
/// How long a folder listing may take before it stops.
const FILE_BUDGET: Duration = Duration::from_secs(2);
/// Files remembered as recently opened.
const RECENT_FILES: usize = 20;
/// Lifts recently opened files over equal matches.
const RECENT_BOOST: i32 = 4;
const WORKSPACES: &str = "Workspaces";
const ATTENTION: &str = "Needs Attention";
const RECENT_WORKSPACES_SECTION: &str = "Recent";
const OTHER_WORKSPACES: &str = "Other Workspaces";
/// Workspaces the search list shows under Recent.
const RECENT_WORKSPACES: usize = 5;
const RECENT_SECTION: &str = "Recently Opened";
const FILES: &str = "Files";
const AGENTS: &str = "Agents";
const TABS: &str = "Tabs";
const COMMANDS: &str = "Commands";
const CLOSED: &str = "Recently Closed";
/// Lifts agents that wait for the user over other equal matches.
const ATTENTION_BOOST: i32 = 8;
/// The query prefixes that narrow the list to one kind. Each kind's items
/// carry their prefix in their keywords, so the picker's own matcher does
/// the filtering.
const COMMAND_PREFIX: char = '>';
const AGENT_PREFIX: char = '@';
const TAB_PREFIX: char = '#';
const FILE_PREFIX: char = '/';

/// Keywords that make an item match its kind's query prefix.
fn prefixed(prefix: char, text: &str) -> String {
    format!("{prefix} {text}")
}

/// Workspace ids, most recently shown first. Pure: the part touches the shown
/// workspace each frame.
#[derive(Debug, Default)]
pub struct Mru {
    recent: Vec<Id>,
}

impl Mru {
    /// Puts `id` first; `true` when the order changed.
    pub fn touch(&mut self, id: Id) -> bool {
        if self.recent.first() == Some(&id) {
            return false;
        }
        self.recent.retain(|seen| *seen != id);
        self.recent.insert(0, id);
        true
    }

    /// The workspace shown before the current one, if it is still there.
    pub fn previous(&self) -> Option<Id> {
        self.recent.get(1).copied()
    }

    /// Forgets workspaces that are gone.
    pub fn retain(&mut self, ids: &[Id]) {
        self.recent.retain(|id| ids.contains(id));
    }

    /// Indices into `ids`: recently shown first, the never shown after them
    /// in their own order.
    pub fn order(&self, ids: &[Id]) -> Vec<usize> {
        let mut out: Vec<usize> = self.recent.iter().filter_map(|id| ids.iter().position(|w| w == id)).collect();
        let unseen: Vec<usize> = (0..ids.len()).filter(|i| !out.contains(i)).collect();
        out.extend(unseen);
        out
    }
}

/// The `(from, to)` of a workspace reorder that moves the shown workspace one
/// place (`to` is an insertion index of the list before the move); `None` at
/// either end.
pub fn move_target(active: Option<usize>, count: usize, down: bool) -> Option<(usize, usize)> {
    let from = active.filter(|from| *from < count)?;
    if down {
        (from + 1 < count).then_some((from, from + 2))
    } else {
        from.checked_sub(1).map(|to| (from, to))
    }
}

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

fn agent_label(state: State, count: usize) -> String {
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
fn tilde(path: &str, home: Option<&str>) -> String {
    match home.filter(|h| !h.is_empty()).and_then(|h| path.strip_prefix(h)) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// What a picker item stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Workspace(Id),
    /// An absolute path.
    File(String),
    /// A tab of a workspace's pane, by its place.
    Tab {
        workspace: Id,
        pane: Id,
        index: usize,
    },
    /// An agent's tab.
    Agent(Id),
    /// An app command id.
    Command(String),
    /// A Recently Closed item, by its place (0 the newest) and when it
    /// closed, to find it again should the list have changed meanwhile.
    Closed {
        place: usize,
        closed_at: u64,
    },
}

/// One tab of the window, as listed.
#[derive(Clone, Debug, PartialEq)]
struct TabEntry {
    workspace: Id,
    workspace_name: String,
    pane: Id,
    /// Place of the pane among the workspace's panes, from 1; `None` when
    /// the workspace has one pane.
    pane_number: Option<usize>,
    /// "floating" or "minimised" for a pane outside the layout.
    hidden: Option<&'static str>,
    index: usize,
    title: String,
    kind: ContentType,
}

/// Every tab of every workspace of this window, workspaces in bar order,
/// panes in split order.
fn collect_tabs(cx: &Cx) -> Vec<TabEntry> {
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
fn tab_items(tabs: &[TabEntry]) -> Vec<(Target, Item)> {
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
fn agent_items(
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
fn closed_items(closed: &[(ClosedKind, String, u64)], now: u64) -> Vec<(Target, Item)> {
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

/// The command items, with their shortcuts as keycaps. The switcher's own
/// command is left out. Pure, for tests.
fn command_items(commands: &[Command], mac: bool) -> Vec<(Target, Item)> {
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
fn file_items(listing: Option<&Listing>, recent: &[String], home: Option<&str>) -> Vec<(Target, Item)> {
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
fn remember(recent: &mut Vec<String>, path: &str) {
    recent.retain(|p| p != path);
    recent.insert(0, path.to_string());
    recent.truncate(RECENT_FILES);
}

/// Opens a file in its viewer tab, an editor for text, or the system's app.
fn open_file(cx: &Cx, path: &str, external: bool) {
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

fn previous_id() -> egui::Id {
    egui::Id::unique("boo.quick_switcher.previous")
}

/// The workspace shown before the current one (Cmd+0 goes back to it), as
/// the quick switcher saw it last frame.
pub fn previous_workspace(ctx: &egui::Context) -> Option<Id> {
    ctx.data(|d| d.get_temp::<Option<Id>>(previous_id())).flatten()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Cmd+P: a search field over workspaces and files.
    Search,
    /// Ctrl+Tab: workspaces only; releasing Ctrl shows the selected one.
    Cycle,
}

/// The quick switcher part (an overlay).
pub struct QuickSwitcher {
    mru: Mru,
    mode: Option<Mode>,
    picker: Picker,
    /// What each picker item stands for, in the picker's item order.
    targets: Vec<Target>,
    /// Rebuild the items before the next frame.
    dirty: bool,
    /// Select this place on the next rebuild (the previous workspace).
    start: Option<usize>,
    /// Closed without a context: let the picker go next frame.
    release: bool,
    /// The folder of the last listing asked for.
    root: Option<PathBuf>,
    listing: Option<Listing>,
    load: Option<Task<Listing>>,
    /// Files opened from here, most recent first (absolute paths).
    recent: Vec<String>,
    home: Option<String>,
    /// App and plugin commands, as the plugin host lists them.
    commands: Vec<Command>,
}

impl Default for QuickSwitcher {
    fn default() -> Self {
        Self {
            mru: Mru::default(),
            mode: None,
            picker: Picker::new("quick_switcher"),
            targets: Vec::new(),
            dirty: false,
            start: None,
            release: false,
            root: None,
            listing: None,
            load: None,
            recent: Vec::new(),
            home: std::env::var("HOME").ok(),
            commands: Vec::new(),
        }
    }
}

impl QuickSwitcher {
    fn ids(cx: &Cx) -> Vec<Id> {
        cx.model.workspaces.iter().map(|ws| ws.id).collect()
    }

    /// Opens with the previous workspace selected, so Return (or releasing
    /// Ctrl) goes back; Ctrl+Shift+Tab starts at the oldest.
    fn start(&mut self, mode: Mode, back: bool, cx: &Cx) {
        let count = cx.model.workspaces.len();
        self.mode = Some(mode);
        self.start = Some(if back { count.saturating_sub(1) } else { usize::from(count > 1) });
        self.dirty = true;
        self.release = false;
        self.picker.open();
        self.picker.search = mode == Mode::Search;
        self.picker.preview = None;
        if mode == Mode::Search {
            self.picker.placeholder = "Go to anything\u{2026}".into();
            self.picker.width = 24.0 * Size::ROW;
            self.picker.hints = vec![
                Hint::new("\u{21B5}", "Open"),
                Hint::new(
                    format!("{COMMAND_PREFIX} {AGENT_PREFIX} {TAB_PREFIX} {FILE_PREFIX}"),
                    "Commands Agents Tabs Files",
                ),
                Hint::new(picker::alt_enter_label(cx.model.mac), "Open Externally"),
                Hint::new("Esc", "Close"),
            ];
            let root = PathBuf::from(cx.model.next_cwd());
            let same = self.root.as_deref() == Some(root.as_path());
            if !same {
                self.listing = None;
            }
            // List again on every open: files come and go.
            self.root = Some(root);
            self.load = None;
        } else {
            self.picker.width = 20.0 * Size::ROW;
            self.picker.hints = Vec::new();
            self.picker.status = "Release Ctrl to switch".into();
        }
    }

    fn close(&mut self) {
        self.mode = None;
        self.release = true;
    }

    fn status(&self) -> String {
        let root = self.root.as_deref().map(|r| tilde(&r.to_string_lossy(), self.home.as_deref())).unwrap_or_default();
        match &self.listing {
            None if self.load.as_ref().is_some_and(Task::running) => format!("Listing {root}\u{2026}"),
            None => root,
            Some(l) => {
                let more = if l.truncated { "+" } else { "" };
                let s = if l.files.len() == 1 { "" } else { "s" };
                format!("{}{more} file{s} in {root}", l.files.len())
            }
        }
    }

    /// The items for the model as it is now.
    fn rebuild(&mut self, ctx: &egui::Context, cx: &Cx) {
        let t = cx.tokens;
        let workspaces = &cx.model.workspaces;
        let ids = Self::ids(cx);
        let order = self.mru.order(&ids);
        let placed = if self.mode == Some(Mode::Search) {
            let statuses = Status::each(workspaces, &cx.model.agents);
            let groups = cx.core.read_settings(|settings| settings.workspace_groups());
            let group_of = workspace_menu::group_of_each(workspaces, &groups);
            let names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
            workspace_sections(&order, &statuses, cx.model.active, &group_of, &names)
        } else {
            order.iter().map(|&index| (WORKSPACES.to_string(), index)).collect()
        };
        // The place to select, as an item: the workspace at that MRU place.
        if let Some(start) = self.start.as_mut() {
            let want = order.get(*start).copied();
            *start = placed.iter().position(|(_, index)| Some(*index) == want).unwrap_or(0);
        }
        let mut targets = Vec::new();
        let mut items = Vec::new();
        for (section, index) in placed {
            let ws = &workspaces[index];
            let color = ws.color.map_or(t.neutral, |[r, g, b]| Color32::from_rgb(r, g, b));
            let mut item = Item::new(format!("w:{index}"), ws.name.clone()).dot(color).section(section);
            if let Some(branch) = &ws.branch {
                item = item.subtitle(branch.clone()).keywords(branch.clone());
            }
            if let Some((state, n)) = agent_summary(&rows_for(ws, &cx.model.agents)) {
                item = item.detail(agent_label(state, n)).detail_tint(t.agent_state(state));
            }
            let label = workspace_row::strip_digit(ctx, workspaces, index)
                .and_then(|d| super::key_hints::action_label(Action::SwitchWorkspace(d), cx.model.mac));
            if let Some(label) = label {
                item = item.shortcut(&label);
            }
            targets.push(Target::Workspace(ws.id));
            items.push(item);
        }
        if self.mode == Some(Mode::Search) {
            // Section order is the empty query's order: files last, as
            // there are thousands of them.
            let (recent, listed): (Vec<_>, Vec<_>) =
                file_items(self.listing.as_ref(), &self.recent, self.home.as_deref())
                    .into_iter()
                    .partition(|(_, item)| item.section == RECENT_SECTION);
            let agents = agent_items(&cx.model.agents, &cx.model.workspaces, |state| t.agent_state(state));
            let tabs = tab_items(&collect_tabs(cx));
            let closed = closed_items(&cx.core.recently_closed(), closed::now());
            let commands = command_items(&self.commands, cx.model.mac);
            for (target, item) in
                agents.into_iter().chain(recent).chain(tabs).chain(closed).chain(commands).chain(listed)
            {
                targets.push(target);
                items.push(item);
            }
            self.picker.empty = if self.load.as_ref().is_some_and(Task::running) {
                "Listing files\u{2026}".into()
            } else {
                "Nothing matches".into()
            };
            self.picker.status = self.status();
        }
        self.targets = targets;
        self.picker.set_items(items);
    }

    /// Closes and acts on the item at `item`.
    fn pick(&mut self, item: usize, alt: bool, cx: &Cx) -> Vec<ChromeAction> {
        self.close();
        match self.targets.get(item) {
            Some(Target::Workspace(id)) => match cx.model.workspaces.iter().position(|ws| ws.id == *id) {
                Some(index) if Some(index) != cx.model.active => vec![ChromeAction::Switch(index)],
                _ => Vec::new(),
            },
            Some(Target::File(path)) => {
                let path = path.clone();
                open_file(cx, &path, alt);
                remember(&mut self.recent, &path);
                vec![ChromeAction::Refresh]
            }
            Some(Target::Tab { workspace, pane, index }) => {
                let (workspace, pane, index) = (*workspace, *pane, *index);
                let mut out = Vec::new();
                match cx.model.workspaces.iter().position(|ws| ws.id == workspace) {
                    Some(at) if Some(at) != cx.model.active => out.push(ChromeAction::Switch(at)),
                    Some(_) => {}
                    None => return out,
                }
                out.push(ChromeAction::SelectTab { pane, index });
                out
            }
            Some(Target::Agent(tab)) => vec![ChromeAction::JumpTo(*tab)],
            Some(Target::Command(id)) => vec![ChromeAction::Command(id.clone())],
            Some(Target::Closed { place, closed_at }) => {
                // Reopen it where it is now: items before it may have expired.
                let closed = cx.core.recently_closed();
                let at = match closed.get(*place) {
                    Some((_, _, at)) if at == closed_at => Some(*place),
                    _ => closed.iter().position(|(_, _, at)| at == closed_at),
                };
                match at {
                    Some(at) if cx.core.reopen_closed(at) => vec![ChromeAction::Refresh],
                    _ => Vec::new(),
                }
            }
            None => Vec::new(),
        }
    }
}

impl Part for QuickSwitcher {
    fn id(&self) -> &'static str {
        "quick_switcher"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn prepare(&mut self, ctx: &egui::Context, cx: &Cx) -> Vec<ChromeAction> {
        if let Some(ws) = cx.model.active.and_then(|i| cx.model.workspaces.get(i)) {
            if self.mru.touch(ws.id) {
                self.mru.retain(&Self::ids(cx));
            }
        }
        let previous = self.mru.previous();
        ctx.data_mut(|d| d.insert_temp(previous_id(), previous));
        if std::mem::take(&mut self.release) {
            self.picker.closed(ctx);
        }
        match self.mode {
            Some(Mode::Search) => {
                if let Some(listing) = self.load.as_mut().and_then(Task::take) {
                    self.listing = Some(listing);
                    self.load = None;
                    self.dirty = true;
                }
                if self.load.is_none() && self.listing.as_ref().map(|l| &l.root) != self.root.as_ref() {
                    if let Some(root) = self.root.clone() {
                        self.load = Some(Task::spawn(Some(poll::waker(ctx)), move || {
                            walk::list(&root, FILE_LIMIT, FILE_BUDGET)
                        }));
                    }
                }
                Vec::new()
            }
            Some(Mode::Cycle) => {
                let (ctrl, focused) = ctx.input(|i| (i.modifiers.ctrl, i.focused));
                if !focused {
                    self.close();
                    return Vec::new();
                }
                if ctrl {
                    // A released Ctrl may come without a repaint of its own.
                    ctx.request_repaint_after(CTRL_POLL);
                    return Vec::new();
                }
                let picked = self.picker.selected_index();
                self.picker.closed(ctx);
                match picked {
                    Some(item) => self.pick(item, false, cx),
                    None => {
                        self.close();
                        Vec::new()
                    }
                }
            }
            None => Vec::new(),
        }
    }

    fn on_action(&mut self, action: Action, cx: &Cx) -> bool {
        match action {
            Action::QuickSwitcher => {
                if self.mode == Some(Mode::Search) {
                    self.close();
                } else {
                    self.start(Mode::Search, false, cx);
                }
                true
            }
            Action::CycleWorkspaces { back } => {
                match self.mode {
                    Some(_) => self.picker.move_by(if back { -1 } else { 1 }, true),
                    None if cx.model.workspaces.len() > 1 => self.start(Mode::Cycle, back, cx),
                    None => {}
                }
                true
            }
            _ => false,
        }
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        // Field, not Exclusive: Ctrl+Tab and Cmd+P must still reach `on_action`.
        if self.mode.is_some() {
            Keyboard::Field
        } else {
            Keyboard::None
        }
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        _rect: egui::Rect,
        cx: &Cx,
        plugins: &mut crate::plugin_host::PluginHost,
    ) -> Vec<ChromeAction> {
        if self.mode.is_none() {
            return Vec::new();
        }
        if std::mem::take(&mut self.dirty) {
            self.commands = plugins.command_list().to_vec();
            self.rebuild(ui.ctx(), cx);
            if let Some(start) = self.start.take() {
                self.picker.select(start);
            }
        }
        match self.picker.show(ui.ctx()) {
            Some(Event::Pick { item, alt }) => self.pick(item, alt, cx),
            Some(Event::Close) => {
                self.close();
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(n: u64) -> Vec<Id> {
        (0..n).map(|_| Id::new()).collect()
    }

    #[test]
    fn mru_puts_the_last_shown_first_and_the_unseen_last() {
        let ws = ids(4);
        let mut mru = Mru::default();
        assert_eq!(mru.order(&ws), vec![0, 1, 2, 3]);
        assert!(mru.touch(ws[2]));
        assert!(!mru.touch(ws[2]));
        mru.touch(ws[0]);
        assert_eq!(mru.order(&ws), vec![0, 2, 1, 3]);
        mru.touch(ws[2]);
        assert_eq!(mru.order(&ws), vec![2, 0, 1, 3]);
    }

    #[test]
    fn mru_follows_moves_and_forgets_closed_workspaces() {
        let ws = ids(3);
        let mut mru = Mru::default();
        mru.touch(ws[0]);
        mru.touch(ws[1]);
        // Reordered: ids keep their recency at their new places.
        let moved = vec![ws[1], ws[2], ws[0]];
        assert_eq!(mru.order(&moved), vec![0, 2, 1]);
        // Closed: gone from the order.
        let left = vec![ws[0], ws[2]];
        assert_eq!(mru.order(&left), vec![0, 1]);
        mru.retain(&left);
        assert_eq!(mru.recent, vec![ws[0]]);
        assert_eq!(mru.previous(), None);
        mru.touch(ws[2]);
        assert_eq!(mru.previous(), Some(ws[0]));
    }

    #[test]
    fn move_target_inserts_one_place_over() {
        assert_eq!(move_target(Some(1), 3, true), Some((1, 3)));
        assert_eq!(move_target(Some(1), 3, false), Some((1, 0)));
        assert_eq!(move_target(Some(2), 3, true), None);
        assert_eq!(move_target(Some(0), 3, false), None);
        assert_eq!(move_target(None, 3, true), None);
        assert_eq!(move_target(Some(5), 3, false), None);
    }

    #[test]
    fn search_sections_put_attention_then_recent_then_groups_then_the_rest() {
        use Status::*;
        // MRU: 3, 0, 6, 1, 2, 4, 5, 7, 8. 3 is active and waits (stays in
        // Recent); 5 errs; 7 and 8 are in group "api".
        let order = [3, 0, 6, 1, 2, 4, 5, 7, 8];
        let statuses = [Idle, Running, Done, NeedsInput, Idle, Error, Idle, Idle, Idle];
        let mut group_of = vec![None; 9];
        group_of[7] = Some(0);
        group_of[8] = Some(0);
        group_of[0] = Some(0);
        let got = workspace_sections(&order, &statuses, Some(3), &group_of, &["api"]);
        let want: Vec<(String, usize)> = [
            (ATTENTION, 5),
            (RECENT_WORKSPACES_SECTION, 3),
            (RECENT_WORKSPACES_SECTION, 0),
            (RECENT_WORKSPACES_SECTION, 6),
            (RECENT_WORKSPACES_SECTION, 1),
            (RECENT_WORKSPACES_SECTION, 2),
            ("api", 7),
            ("api", 8),
            (OTHER_WORKSPACES, 4),
        ]
        .into_iter()
        .map(|(s, i)| (s.to_string(), i))
        .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn few_workspaces_are_all_recent() {
        let got = workspace_sections(&[1, 0], &[Status::Idle; 2], Some(1), &[None, None], &[]);
        let sections: Vec<&str> = got.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(sections, [RECENT_WORKSPACES_SECTION; 2]);
    }

    #[test]
    fn agent_summary_takes_the_most_urgent_state() {
        let row = |state| AgentRow {
            tab: Id::new(),
            handle: String::new(),
            name: String::new(),
            state,
            attention: false,
            detail: String::new(),
        };
        assert_eq!(agent_summary(&[]), None);
        let rows = [row(State::Working), row(State::Done), row(State::Working)];
        assert_eq!(agent_summary(&rows), Some((State::Working, 2)));
        let rows = [row(State::Working), row(State::NeedsInput)];
        assert_eq!(agent_summary(&rows), Some((State::NeedsInput, 1)));
        assert_eq!(agent_label(State::Working, 2), "2 working");
        assert_eq!(agent_label(State::NeedsInput, 1), "needs input");
    }

    fn listing() -> Listing {
        Listing {
            root: PathBuf::from("/src/boo"),
            files: vec!["Cargo.toml".into(), "README.md".into(), "src/main.rs".into(), "src/app/view.rs".into()],
            truncated: false,
        }
    }

    #[test]
    fn recent_files_lead_and_are_not_listed_twice() {
        let recent = vec!["/src/boo/src/main.rs".to_string(), "/elsewhere/notes.md".to_string()];
        let items = file_items(Some(&listing()), &recent, Some("/home/me"));
        let titles: Vec<&str> = items.iter().map(|(_, i)| i.title.as_str()).collect();
        assert_eq!(titles, ["main.rs", "notes.md", "Cargo.toml", "README.md", "view.rs"]);
        assert_eq!(items[0].1.section, RECENT_SECTION);
        // Under the root: the folder relative to it; elsewhere the full one.
        assert_eq!(items[0].1.subtitle, "src");
        assert_eq!(items[1].1.subtitle, "/elsewhere");
        assert_eq!(items[4].1.subtitle, "src/app");
        assert_eq!(items[2].0, Target::File("/src/boo/Cargo.toml".into()));
    }

    #[test]
    fn file_queries_match_name_and_folder() {
        let items: Vec<Item> = file_items(Some(&listing()), &[], None).into_iter().map(|(_, i)| i).collect();
        let hits = picker::filter(&items, "appview", None);
        assert_eq!(hits.len(), 1);
        assert_eq!(items[hits[0].item].title, "view.rs");
        let hits = picker::filter(&items, "main", None);
        assert_eq!(items[hits[0].item].title, "main.rs");
    }

    #[test]
    fn recent_files_win_equal_matches() {
        let recent = vec!["/src/boo/src/app/view.rs".to_string()];
        let mut l = listing();
        l.files.push("lib/view.rs".into());
        let items: Vec<Item> = file_items(Some(&l), &recent, None).into_iter().map(|(_, i)| i).collect();
        let hits = picker::filter(&items, "view", None);
        assert_eq!(items[hits[0].item].subtitle, "src/app");
    }

    #[test]
    fn remember_moves_to_front_and_caps() {
        let mut recent = Vec::new();
        for i in 0..RECENT_FILES + 5 {
            remember(&mut recent, &format!("/f{i}"));
        }
        remember(&mut recent, "/f10");
        assert_eq!(recent.len(), RECENT_FILES);
        assert_eq!(recent[0], "/f10");
        assert_eq!(recent.iter().filter(|p| *p == "/f10").count(), 1);
    }

    #[test]
    fn icons_follow_extensions() {
        assert_eq!(file_icon("main.RS"), Icon::FileCode);
        assert_eq!(file_icon("shot.png"), Icon::FileImage);
        assert_eq!(file_icon("README.md"), Icon::FileText);
        assert_eq!(file_icon("Makefile"), Icon::File);
    }

    #[test]
    fn tilde_shortens_home_only() {
        assert_eq!(tilde("/home/me/src", Some("/home/me")), "~/src");
        assert_eq!(tilde("/home/meow", Some("/home/me")), "/home/meow");
        assert_eq!(tilde("/x", None), "/x");
    }

    fn tab(ws: &str, title: &str, pane_number: Option<usize>) -> TabEntry {
        TabEntry {
            workspace: Id::new(),
            workspace_name: ws.into(),
            pane: Id::new(),
            pane_number,
            hidden: None,
            index: 0,
            title: title.into(),
            kind: ContentType::Terminal,
        }
    }

    fn agent(name: &str, handle: &str, state: State, attention: bool) -> AgentRow {
        AgentRow { tab: Id::new(), handle: handle.into(), name: name.into(), state, attention, detail: String::new() }
    }

    fn items_of(rows: Vec<(Target, Item)>) -> Vec<Item> {
        rows.into_iter().map(|(_, item)| item).collect()
    }

    fn titles(items: &[Item], query: &str) -> Vec<String> {
        picker::filter(items, query, None).iter().map(|hit| items[hit.item].title.clone()).collect()
    }

    #[test]
    fn tabs_show_their_workspace_and_pane() {
        let rows = tab_items(&[tab("boo", "zsh", None), tab("boo", "tests", Some(2))]);
        assert_eq!(rows[0].1.subtitle, "boo");
        assert_eq!(rows[1].1.subtitle, "boo \u{00B7} pane 2");
        assert_eq!(rows[1].1.section, TABS);
    }

    #[test]
    fn agents_needing_attention_lead() {
        let ws = WorkspaceInfo {
            id: Id::new(),
            name: "boo".into(),
            color: None,
            pinned: false,
            branch: None,
            panes: 1,
            tabs: Vec::new(),
            folder: String::new(),
        };
        let agents = [agent("calm", "t1", State::Working, false), agent("stuck", "t2", State::NeedsInput, true)];
        let rows = agent_items(&agents, &[ws], |_| Color32::WHITE);
        assert_eq!(rows[0].1.title, "stuck");
        assert_eq!(rows[0].1.detail, "needs input");
        assert_eq!(rows[0].0, Target::Agent(agents[1].tab));
    }

    #[test]
    fn commands_carry_menu_and_shortcut() {
        let commands = [
            Command::new("app.new_tab", "New Tab").menu("File").shortcut("Ctrl+T"),
            Command::new("app.quick_switcher", "Go to Anything..."),
        ];
        let rows = command_items(&commands, false);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1.subtitle, "File");
        assert_eq!(rows[0].1.keys, ["Ctrl", "T"]);
        assert_eq!(rows[0].0, Target::Command("app.new_tab".into()));
    }

    #[test]
    fn prefixes_narrow_to_one_kind() {
        let mut rows = tab_items(&[tab("boo", "build", None)]);
        rows.extend(agent_items(&[agent("builder", "t1", State::Working, false)], &[], |_| Color32::WHITE));
        rows.extend(command_items(&[Command::new("app.build", "Build").menu("Run")], false));
        rows.extend(file_items(Some(&listing()), &[], None));
        let items = items_of(rows);
        // Nothing but its own kind matches a prefix.
        assert_eq!(titles(&items, "#"), ["build"]);
        assert_eq!(titles(&items, "@"), ["builder"]);
        assert_eq!(titles(&items, ">"), ["Build"]);
        assert_eq!(titles(&items, "#bu"), ["build"]);
        assert_eq!(titles(&items, "@bu"), ["builder"]);
        assert_eq!(titles(&items, ">bu"), ["Build"]);
        assert_eq!(titles(&items, "/main"), ["main.rs"]);
        assert_eq!(titles(&items, "/Cargo"), ["Cargo.toml"]);
        // Without a prefix the kinds mix.
        assert!(titles(&items, "bu").len() >= 3);
    }

    #[test]
    fn closed_items_reopen_by_place_under_the_tab_prefix() {
        let closed = [
            (ClosedKind::Tab(ContentType::Browser), "docs".to_string(), 1_000),
            (ClosedKind::Workspace, "api".to_string(), 700),
        ];
        let items = closed_items(&closed, 1_000 + 240);
        assert_eq!(items.len(), 2);
        assert!(matches!(items[1].0, Target::Closed { place: 1, closed_at: 700 }));
        assert_eq!(items[0].1.subtitle, "Tab \u{00B7} closed 4 min ago");
        assert_eq!(items[1].1.section, CLOSED);
        assert!(items.iter().all(|(_, item)| item.keywords.starts_with(TAB_PREFIX)));
    }
}
