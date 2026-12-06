//! A pane's tabs and the groups they form.
//!
//! A group is a contiguous run of tabs in one pane. A crew is a group made of
//! an agent's tab (first) and the helpers it started: only helpers join it,
//! and it dissolves once the parent or the last helper leaves.

use crate::content::{ContentState, ContentType, PluginViewContentState};
use crate::path;
use crate::remote::RemoteSessionType;
use crate::Id;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::{Duration, SystemTime};

/// Colors for workspaces and tab groups; raw names are Swift's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkspaceColor {
    None,
    Blue,
    Purple,
    Green,
    Orange,
    Red,
    Yellow,
    Pink,
}

impl WorkspaceColor {
    pub const ALL: [WorkspaceColor; 8] =
        [Self::None, Self::Blue, Self::Purple, Self::Green, Self::Orange, Self::Red, Self::Yellow, Self::Pink];

    /// Every color but `None`, in order.
    pub const PALETTE: [WorkspaceColor; 7] =
        [Self::Blue, Self::Purple, Self::Green, Self::Orange, Self::Red, Self::Yellow, Self::Pink];

    pub fn raw(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Green => "green",
            Self::Orange => "orange",
            Self::Red => "red",
            Self::Yellow => "yellow",
            Self::Pink => "pink",
        }
    }

    pub fn from_raw(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|color| color.raw() == raw)
    }

    /// The preset as RGB, 0–255.
    pub fn rgb(self) -> Option<(u8, u8, u8)> {
        match self {
            Self::None => None,
            Self::Blue => Some((77, 143, 232)),
            Self::Purple => Some((139, 92, 246)),
            Self::Green => Some((52, 199, 89)),
            Self::Orange => Some((255, 159, 10)),
            Self::Red => Some((255, 69, 58)),
            Self::Yellow => Some((255, 214, 10)),
            Self::Pink => Some((255, 55, 95)),
        }
    }

    pub fn label(self) -> String {
        let raw = self.raw();
        raw[..1].to_uppercase() + &raw[1..]
    }

    /// A color that stays the same for a project across launches and
    /// machines: FNV-1a of its git root, or of the folder itself.
    pub fn auto_for_folder(folder: &str, home: &str) -> Self {
        let key = git_root(folder, home).unwrap_or_else(|| path::standardizing(&path::expanding_tilde(folder, home)));
        Self::auto_for_key(&key)
    }

    fn auto_for_key(key: &str) -> Self {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in key.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100_0000_01b3);
        }
        Self::PALETTE[(hash % Self::PALETTE.len() as u64) as usize]
    }
}

/// Nearest folder at or above `folder` holding `.git` (a directory, or a
/// file in worktrees and submodules).
pub fn git_root(folder: &str, home: &str) -> Option<String> {
    let mut dir = path::standardizing(&path::expanding_tilde(folder, home));
    while !dir.is_empty() {
        if std::path::Path::new(&path::appending_path_component(&dir, ".git")).exists() {
            return Some(dir);
        }
        let parent = path::deleting_last_path_component(&dir);
        if parent == dir {
            break;
        }
        dir = parent;
    }
    None
}

/// Why a tab's profile is in effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileSource {
    /// Picked by hand for the tab.
    Manual,
    /// The rule with this id matched.
    Rule(String),
    WorkspaceDefault,
    GlobalDefault,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressState {
    Normal,
    Error,
    Indeterminate,
    Paused,
}

/// One OSC 9;4 report as the terminal delivers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressReport {
    Remove,
    Set,
    Error,
    Indeterminate,
    Pause,
}

/// A progress bar a program drew with OSC 9;4. Not saved with the session.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalProgress {
    pub state: ProgressState,
    /// 0–100, or None when the program never sent a value.
    pub percent: Option<u8>,
    pub updated_at: SystemTime,
}

impl TerminalProgress {
    /// A program that dies mid-run never sends "remove"; the bar goes away
    /// after this long without a report.
    pub const STALE_AFTER: Duration = Duration::from_secs(15 * 60);

    /// The progress after `report`; None when the bar should go away. A
    /// report without a value (-1) keeps the previous percent for error and
    /// pause, as Windows Terminal does.
    pub fn applying(report: ProgressReport, raw: i64, current: Option<&Self>, now: SystemTime) -> Option<Self> {
        let value = if raw < 0 { None } else { Some(raw.min(100) as u8) };
        let previous = current.and_then(|current| current.percent);
        let (state, percent) = match report {
            ProgressReport::Remove => return None,
            ProgressReport::Set => (ProgressState::Normal, Some(value.unwrap_or(0))),
            ProgressReport::Error => (ProgressState::Error, value.or(previous)),
            ProgressReport::Pause => (ProgressState::Paused, value.or(previous)),
            ProgressReport::Indeterminate => (ProgressState::Indeterminate, None),
        };
        Some(Self { state, percent, updated_at: now })
    }

    pub fn is_stale(&self, now: SystemTime) -> bool {
        now.duration_since(self.updated_at).is_ok_and(|age| age >= Self::STALE_AFTER)
    }

    /// Bar fill 0–1; indeterminate fills the whole bar.
    pub fn fraction(&self) -> f64 {
        if self.state == ProgressState::Indeterminate {
            return 1.0;
        }
        f64::from(self.percent.unwrap_or(0)) / 100.0
    }

    /// For a summary (workspace pill, dock): an error wins so it is not
    /// hidden, then the furthest determinate bar, then any live one.
    pub fn summary(all: &[Self], now: SystemTime) -> Option<Self> {
        let live: Vec<&Self> = all.iter().filter(|progress| !progress.is_stale(now)).collect();
        if let Some(error) = live.iter().find(|progress| progress.state == ProgressState::Error) {
            return Some(**error);
        }
        // `max_by_key` keeps the last of equals; Swift's `max(by:)` the first.
        let mut furthest: Option<&Self> = None;
        for progress in live.iter().filter(|progress| progress.state != ProgressState::Indeterminate) {
            if furthest.is_none_or(|best| progress.percent.unwrap_or(0) > best.percent.unwrap_or(0)) {
                furthest = Some(progress);
            }
        }
        furthest.or(live.first().copied()).copied()
    }
}

/// Everything a tab knows about itself. Fields marked runtime are not saved
/// with the session.
#[derive(Clone, Debug, PartialEq)]
pub struct TabState {
    pub content_type: ContentType,
    pub content_state: ContentState,
    pub working_directory: String,
    pub remote_session: Option<RemoteSessionType>,
    pub remote_working_directory: Option<String>,
    pub shell_pid: i32,
    pub title: String,
    pub foreground_process: String,
    pub foreground_process_pid: Option<i32>,
    pub foreground_process_category: Option<String>,
    pub foreground_process_metadata: BTreeMap<String, String>,
    /// Agent session id running in this tab.
    pub agent_session_id: Option<String>,
    pub has_activity: bool,
    pub is_command_running: bool,
    /// OSC 9;4 progress; runtime.
    pub progress: Option<TerminalProgress>,
    /// A session recording is running; runtime.
    pub is_recording: bool,
    /// Profile picked by hand; wins over rules until reset to "Auto". Saved.
    pub profile_override: Option<String>,
    /// The profile in effect; runtime.
    pub profile: Option<String>,
    /// Why `profile` is in effect; runtime.
    pub profile_source: Option<ProfileSource>,
    /// A trigger marked this tab; cleared when the tab is focused. Runtime.
    pub trigger_mark: Option<String>,
    /// Sidebar visibility and width for this tab (sidebar scope "Tab").
    pub sidebar_visible: Option<bool>,
    pub sidebar_width: Option<f64>,
    pub expanded_plugin_ids: BTreeSet<String>,
    /// Sections the user collapsed by hand; they do not auto-expand.
    pub user_collapsed_section_ids: BTreeSet<String>,
    pub sidebar_section_heights: BTreeMap<String, f64>,
    pub sidebar_scroll_offsets: BTreeMap<String, (f64, f64)>,
    /// Section order per plugin id.
    pub sidebar_section_order: BTreeMap<String, Vec<String>>,
    /// The plugin tab last selected in this tab.
    pub selected_plugin_tab_id: Option<String>,
}

impl TabState {
    /// A tab that shows a sidebar panel ("island"), titled like the view.
    pub fn panel(view: PluginViewContentState, working_directory: impl Into<String>) -> Self {
        let title = view.title.clone();
        Self::new(ContentState::PluginView(view), working_directory, title)
    }

    pub fn new(content_state: ContentState, working_directory: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            content_type: content_state.content_type(),
            content_state,
            working_directory: working_directory.into(),
            remote_session: None,
            remote_working_directory: None,
            shell_pid: 0,
            title: title.into(),
            foreground_process: String::new(),
            foreground_process_pid: None,
            foreground_process_category: None,
            foreground_process_metadata: BTreeMap::new(),
            agent_session_id: None,
            has_activity: false,
            is_command_running: false,
            progress: None,
            is_recording: false,
            profile_override: None,
            profile: None,
            profile_source: None,
            trigger_mark: None,
            sidebar_visible: None,
            sidebar_width: None,
            expanded_plugin_ids: BTreeSet::new(),
            user_collapsed_section_ids: BTreeSet::new(),
            sidebar_section_heights: BTreeMap::new(),
            sidebar_scroll_offsets: BTreeMap::new(),
            sidebar_section_order: BTreeMap::new(),
            selected_plugin_tab_id: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabGroup {
    pub id: Id,
    pub name: String,
    pub color: WorkspaceColor,
    pub is_collapsed: bool,
    /// Set for a crew: the agent's tab, first in the group.
    pub crew_parent: Option<Id>,
}

impl TabGroup {
    pub fn new(id: Id, name: impl Into<String>, color: WorkspaceColor) -> Self {
        Self { id, name: name.into(), color, is_collapsed: false, crew_parent: None }
    }

    pub fn is_crew(&self) -> bool {
        self.crew_parent.is_some()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub id: Id,
    pub state: TabState,
    /// The group in this pane the tab belongs to.
    pub group_id: Option<Id>,
}

impl Tab {
    pub fn new(state: TabState) -> Self {
        Self { id: Id::new(), state, group_id: None }
    }

    /// A tab with a given id, to bring a closed tab back as itself.
    pub fn with_id(id: Id, state: TabState) -> Self {
        Self { id, state, group_id: None }
    }

    pub fn title(&self) -> &str {
        &self.state.title
    }

    pub fn set_title(&mut self, title: impl Into<String>) {
        let title = title.into();
        self.state.content_state.set_title(title.clone());
        self.state.title = title;
    }

    pub fn working_directory(&self) -> &str {
        &self.state.working_directory
    }

    pub fn set_working_directory(&mut self, directory: impl Into<String>) {
        let directory = directory.into();
        self.state.content_state.update_terminal(|terminal| terminal.working_directory = directory.clone());
        self.state.working_directory = directory;
    }

    pub fn content_type(&self) -> ContentType {
        self.state.content_type
    }

    /// Changes the type; content of another type is replaced by a fresh state.
    pub fn set_content_type(&mut self, kind: ContentType) {
        self.state.content_type = kind;
        if self.state.content_state.content_type() != kind {
            self.state.content_state =
                ContentState::default_for(kind, &self.state.title, &self.state.working_directory);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pane {
    pub id: Id,
    tabs: Vec<Tab>,
    active: Option<usize>,
    groups: Vec<TabGroup>,
    /// Shows a tmux pane, which holds only its own tab.
    pub tmux_owned: bool,
}

impl Default for Pane {
    fn default() -> Self {
        Self::new(Id::new())
    }
}

impl Pane {
    pub fn new(id: Id) -> Self {
        Self { id, tabs: Vec::new(), active: None, groups: Vec::new(), tmux_owned: false }
    }

    /// A pane with `tabs`; `active_tab_index` is clamped into range.
    pub fn with_tabs(id: Id, tabs: Vec<Tab>, active_tab_index: i64) -> Self {
        let active =
            if tabs.is_empty() { None } else { Some(active_tab_index.clamp(0, tabs.len() as i64 - 1) as usize) };
        Self { id, tabs, active, groups: Vec::new(), tmux_owned: false }
    }

    pub fn cloned_with_id(&self, id: Id) -> Self {
        Self { id, tmux_owned: false, ..self.clone() }
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// Whether every tab shows a plugin panel: a panel pane, drawn as a
    /// stack of island cards with no tab bar. Terminals stay out of it.
    pub fn is_panel_pane(&self) -> bool {
        !self.tabs.is_empty() && self.tabs.iter().all(|tab| tab.state.content_state.panel().is_some())
    }

    pub fn tab_mut(&mut self, index: usize) -> Option<&mut Tab> {
        self.tabs.get_mut(index)
    }

    pub fn groups(&self) -> &[TabGroup] {
        &self.groups
    }

    pub fn active_tab_index(&self) -> Option<usize> {
        self.active
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.active.and_then(|index| self.tabs.get(index))
    }

    pub fn active_tab_id(&self) -> Option<Id> {
        self.active_tab().map(|tab| tab.id)
    }

    fn restore_active(&mut self, id: Option<Id>) {
        if let Some(index) = id.and_then(|id| self.index_of(id)) {
            self.active = Some(index);
        }
    }

    pub fn index_of(&self, tab: Id) -> Option<usize> {
        self.tabs.iter().position(|candidate| candidate.id == tab)
    }

    /// Group of the tab at `index`; None out of range or ungrouped.
    fn gid_at(&self, index: isize) -> Option<Id> {
        usize::try_from(index).ok().and_then(|index| self.tabs.get(index)).and_then(|tab| tab.group_id)
    }

    /// Adds a terminal tab and makes it active; returns its index.
    pub fn add_tab(&mut self, working_directory: &str, title: Option<&str>) -> usize {
        self.add_tab_of(ContentType::Terminal, working_directory, title)
    }

    /// Adds a tab of `kind`; the title defaults to the folder's name for a
    /// terminal, else to the type's default title.
    pub fn add_tab_of(&mut self, kind: ContentType, working_directory: &str, title: Option<&str>) -> usize {
        let title = title.map(str::to_string).unwrap_or_else(|| match kind {
            ContentType::Terminal => path::last_path_component(working_directory).to_string(),
            other => other.default_tab_title().to_string(),
        });
        let state = TabState::new(ContentState::default_for(kind, &title, working_directory), working_directory, title);
        self.tabs.push(Tab::new(state));
        let index = self.tabs.len() - 1;
        self.active = Some(index);
        index
    }

    pub fn move_tab(&mut self, source: usize, destination: usize) {
        let count = self.tabs.len();
        if source >= count || destination >= count || source == destination {
            return;
        }
        let tab = self.tabs.remove(source);
        let destination = self.index_outside_foreign_crew(destination, tab.group_id);
        let own = tab.group_id;
        let id = tab.id;
        self.tabs.insert(destination, tab);
        let alone = !self.tabs.iter().any(|other| other.id != id && other.group_id.is_some() && other.group_id == own);
        self.tabs[destination].group_id = Self::group_after_move(
            own,
            self.gid_at(destination as isize - 1),
            self.gid_at(destination as isize + 1),
            alone,
        );
        self.prune_groups();
        // Keep the active tab pointing at the same tab.
        if let Some(active) = self.active {
            if active == source {
                self.active = Some(destination);
            } else if source < active && destination >= active {
                self.active = Some(active - 1);
            } else if source > active && destination <= active {
                self.active = Some(active + 1);
            }
        }
    }

    pub fn remove_tab(&mut self, index: usize) {
        self.extract_tab(index);
    }

    pub fn set_active_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.active = Some(index);
        // A tab picked by shortcut or palette shows its collapsed group again.
        if let Some(gid) = self.tabs[index].group_id {
            self.update_group(gid, |group| group.is_collapsed = false);
        }
    }

    // MARK: Groups

    pub fn group(&self, id: Option<Id>) -> Option<&TabGroup> {
        let id = id?;
        self.groups.iter().find(|group| group.id == id)
    }

    /// Tab hidden inside a collapsed group.
    pub fn is_tab_hidden(&self, index: usize) -> bool {
        self.group(self.gid_at(index as isize)).is_some_and(|group| group.is_collapsed)
    }

    /// First tab of its group: where the group's chip is drawn.
    pub fn is_first_tab_of_group(&self, index: usize) -> bool {
        match self.gid_at(index as isize) {
            Some(gid) => self.gid_at(index as isize - 1) != Some(gid),
            None => false,
        }
    }

    pub fn tab_indices_in_group(&self, id: Id) -> Vec<usize> {
        (0..self.tabs.len()).filter(|&index| self.tabs[index].group_id == Some(id)).collect()
    }

    /// Drops `source` onto `target`: joins the target's group, or makes a
    /// new group of both. The source moves next to the group.
    pub fn group_tab(&mut self, source: usize, target: usize) -> Option<Id> {
        if source == target || source >= self.tabs.len() || target >= self.tabs.len() {
            return None;
        }
        if self.group(self.tabs[target].group_id).is_some_and(TabGroup::is_crew) {
            return None;
        }
        let gid = match self.tabs[target].group_id {
            Some(gid) => gid,
            None => self.create_group(&[target])?,
        };
        self.add_tab_to_group(source, gid);
        Some(gid)
    }

    /// Puts `helper` in its parent's crew, after the parent and the helpers
    /// before it; the first helper makes the crew. A parent already in a
    /// plain group keeps it, and the helper joins that group.
    pub fn join_crew(&mut self, helper: Id, parent: Id) -> Option<Id> {
        let p = self.index_of(parent)?;
        let h = self.index_of(helper)?;
        if p == h {
            return None;
        }
        if let Some(gid) = self.tabs[p].group_id {
            self.move_into_group(h, gid);
            return Some(gid);
        }
        let gid = self.create_group(&[p, h])?;
        self.update_group(gid, |group| group.crew_parent = Some(parent));
        Some(gid)
    }

    /// Where a tab moved to `index` lands: past the end of a crew it would
    /// otherwise land inside, since only the crew's helpers belong there.
    fn index_outside_foreign_crew(&self, index: usize, own: Option<Id>) -> usize {
        let Some(left) = self.gid_at(index as isize - 1) else { return index };
        if Some(left) != self.gid_at(index as isize) || Some(left) == own {
            return index;
        }
        if !self.group(Some(left)).is_some_and(TabGroup::is_crew) {
            return index;
        }
        match self.tabs.iter().rposition(|tab| tab.group_id == Some(left)) {
            Some(last) => last + 1,
            None => index,
        }
    }

    /// Makes a new group of the tabs at `indices`, gathered in tab order where
    /// the first of them sits. Named after the first tab's folder.
    pub fn create_group(&mut self, indices: &[usize]) -> Option<Id> {
        let picked: BTreeSet<usize> = indices.iter().copied().filter(|&index| index < self.tabs.len()).collect();
        let first = *picked.first()?;
        let gid = Id::new();
        let name = path::last_path_component(self.tabs[first].working_directory()).to_string();
        let color = self.next_group_color();
        self.groups.push(TabGroup::new(gid, if name.is_empty() { "Group".to_string() } else { name }, color));
        let active = self.active_tab_id();
        let tabs = std::mem::take(&mut self.tabs);
        let (mut before, mut members, mut after) = (Vec::new(), Vec::new(), Vec::new());
        for (index, mut tab) in tabs.into_iter().enumerate() {
            if picked.contains(&index) {
                tab.group_id = Some(gid);
                members.push(tab);
            } else if index < first {
                before.push(tab);
            } else {
                after.push(tab);
            }
        }
        before.append(&mut members);
        before.append(&mut after);
        self.tabs = before;
        self.restore_active(active);
        self.prune_groups();
        Some(gid)
    }

    /// Moves the tab to the end of group `id` and makes it a member. A crew
    /// takes only its agent's helpers, through `join_crew`.
    pub fn add_tab_to_group(&mut self, index: usize, id: Id) {
        if self.group(Some(id)).is_none_or(TabGroup::is_crew) {
            return;
        }
        self.move_into_group(index, id);
    }

    fn move_into_group(&mut self, index: usize, id: Id) {
        if index >= self.tabs.len() || self.group(Some(id)).is_none() || self.tabs[index].group_id == Some(id) {
            return;
        }
        let active = self.active_tab_id();
        let mut tab = self.tabs.remove(index);
        tab.group_id = Some(id);
        let end = match self.tabs.iter().rposition(|tab| tab.group_id == Some(id)) {
            Some(last) => last as isize + 1,
            None => index as isize,
        };
        let at = end.clamp(0, self.tabs.len() as isize) as usize;
        self.tabs.insert(at, tab);
        self.restore_active(active);
        self.prune_groups();
    }

    /// Moves a whole group so it starts at insertion index `index`. A spot
    /// inside another group snaps to that group's nearer edge, so groups
    /// never interleave.
    pub fn move_group(&mut self, id: Id, index: usize) {
        let members = self.tab_indices_in_group(id);
        let (Some(&first), Some(&last)) = (members.first(), members.last()) else { return };
        if index >= first && index <= last + 1 {
            return;
        }
        let active = self.active_tab_id();
        let mut rest = std::mem::take(&mut self.tabs);
        let block: Vec<Tab> = rest.drain(first..=last).collect();
        let wanted = if index > last { index - block.len() } else { index };
        let mut dest = wanted.min(rest.len());
        if dest > 0 && dest < rest.len() {
            if let Some(other) = rest[dest].group_id {
                if rest[dest - 1].group_id == Some(other) {
                    let start = rest.iter().position(|tab| tab.group_id == Some(other)).unwrap_or(dest);
                    let end = rest.iter().rposition(|tab| tab.group_id == Some(other)).unwrap_or(dest) + 1;
                    dest = if dest - start <= end - dest { start } else { end };
                }
            }
        }
        rest.splice(dest..dest, block);
        self.tabs = rest;
        self.restore_active(active);
    }

    /// Removes a group and its tabs, for moving them to another pane with
    /// `insert_group`.
    pub fn extract_group(&mut self, id: Id) -> Option<(TabGroup, Vec<Tab>)> {
        let group = self.group(Some(id))?.clone();
        let mut moved = Vec::new();
        while let Some(index) = self.tabs.iter().rposition(|tab| tab.group_id == Some(id)) {
            match self.extract_tab(index) {
                Some(tab) => moved.insert(0, tab),
                None => break,
            }
        }
        Some((group, moved))
    }

    /// Inserts tabs taken out by `extract_group` as one group at `index`
    /// (snapped out of any group there). The first of them becomes active.
    pub fn insert_group(&mut self, mut group: TabGroup, moved: Vec<Tab>, index: usize) {
        if moved.is_empty() {
            return;
        }
        let mut dest = index.min(self.tabs.len());
        if dest > 0 && dest < self.tabs.len() {
            if let Some(other) = self.tabs[dest].group_id {
                if self.tabs[dest - 1].group_id == Some(other) {
                    dest = self.tabs.iter().rposition(|tab| tab.group_id == Some(other)).map_or(dest, |last| last + 1);
                }
            }
        }
        group.is_collapsed = false;
        let gid = group.id;
        self.groups.retain(|existing| existing.id != gid);
        self.groups.push(group);
        let moved = moved.into_iter().map(|mut tab| {
            tab.group_id = Some(gid);
            tab
        });
        self.tabs.splice(dest..dest, moved);
        self.active = Some(dest);
        self.prune_groups();
    }

    /// Takes the tab out of its group, moving it past the group's end.
    pub fn remove_tab_from_group(&mut self, index: usize) {
        let Some(gid) = self.gid_at(index as isize) else { return };
        let active = self.active_tab_id();
        let mut tab = self.tabs.remove(index);
        let end = match self.tabs.iter().rposition(|tab| tab.group_id == Some(gid)) {
            Some(last) => last + 1,
            None => index,
        };
        tab.group_id = None;
        let at = end.min(self.tabs.len());
        self.tabs.insert(at, tab);
        self.restore_active(active);
        self.prune_groups();
    }

    pub fn ungroup(&mut self, id: Id) {
        for tab in self.tabs.iter_mut().filter(|tab| tab.group_id == Some(id)) {
            tab.group_id = None;
        }
        self.prune_groups();
    }

    pub fn update_group(&mut self, id: Id, change: impl FnOnce(&mut TabGroup)) {
        if let Some(group) = self.groups.iter_mut().find(|group| group.id == id) {
            change(group);
        }
    }

    /// The tab to switch to before collapsing `id`, since a collapsed group
    /// cannot hold the active tab. None when every tab is in the group.
    pub fn outside_tab_index(&self, id: Id) -> Option<usize> {
        let members = self.tab_indices_in_group(id);
        let (&first, &last) = (members.first()?, members.last()?);
        if last + 1 < self.tabs.len() && !self.is_tab_hidden(last + 1) {
            return Some(last + 1);
        }
        (0..first)
            .rev()
            .find(|&index| !self.is_tab_hidden(index))
            .or_else(|| (last + 1..self.tabs.len()).find(|&index| !self.is_tab_hidden(index)))
    }

    /// Restores groups saved with the session; `memberships` is per tab.
    pub fn restore_groups(&mut self, saved: Vec<TabGroup>, memberships: &[Option<Id>]) {
        let known: HashSet<Id> = saved.iter().map(|group| group.id).collect();
        self.groups = saved;
        for (tab, gid) in self.tabs.iter_mut().zip(memberships) {
            tab.group_id = gid.filter(|gid| known.contains(gid));
        }
        self.prune_groups();
    }

    fn next_group_color(&self) -> WorkspaceColor {
        let used: HashSet<WorkspaceColor> = self.groups.iter().map(|group| group.color).collect();
        WorkspaceColor::PALETTE
            .into_iter()
            .find(|color| !used.contains(color))
            .unwrap_or(WorkspaceColor::PALETTE[self.groups.len() % WorkspaceColor::PALETTE.len()])
    }

    /// Where a moved tab belongs: inside a group when dropped between two of
    /// its tabs, out of its own group once it no longer touches it.
    pub fn group_after_move(own: Option<Id>, left: Option<Id>, right: Option<Id>, alone: bool) -> Option<Id> {
        if left.is_some() && left == right {
            return left;
        }
        let own = own?;
        if alone || Some(own) == left || Some(own) == right {
            Some(own)
        } else {
            None
        }
    }

    /// Drops groups that lost their tabs and splits a group whose tabs are no
    /// longer one run, keeping the first run. A crew without its parent or
    /// without a helper dissolves.
    fn prune_groups(&mut self) {
        let mut ended: HashSet<Id> = HashSet::new();
        let mut previous: Option<Id> = None;
        for tab in &mut self.tabs {
            if let Some(gid) = tab.group_id {
                if Some(gid) != previous && ended.contains(&gid) {
                    tab.group_id = None;
                }
            }
            if let Some(prev) = previous {
                if Some(prev) != tab.group_id {
                    ended.insert(prev);
                }
            }
            previous = tab.group_id;
        }
        for crew in self.groups.iter().filter(|group| group.is_crew()) {
            let members: Vec<usize> =
                (0..self.tabs.len()).filter(|&index| self.tabs[index].group_id == Some(crew.id)).collect();
            let has_parent = members.iter().any(|&index| Some(self.tabs[index].id) == crew.crew_parent);
            if members.len() >= 2 && has_parent {
                continue;
            }
            for index in members {
                self.tabs[index].group_id = None;
            }
        }
        let live: HashSet<Id> = self.tabs.iter().filter_map(|tab| tab.group_id).collect();
        self.groups.retain(|group| live.contains(&group.id));
    }

    // MARK: Tab state

    /// False when nothing changed.
    pub fn set_activity(&mut self, active: bool, index: usize) -> bool {
        let Some(tab) = self.tabs.get_mut(index) else { return false };
        // A trigger's mark goes with the activity it raised.
        if !active {
            tab.state.trigger_mark = None;
        }
        if tab.state.has_activity == active {
            return false;
        }
        tab.state.has_activity = active;
        true
    }

    pub fn set_recording(&mut self, recording: bool, index: usize) -> bool {
        match self.tabs.get_mut(index) {
            Some(tab) if tab.state.is_recording != recording => {
                tab.state.is_recording = recording;
                true
            }
            _ => false,
        }
    }

    /// False when the bar looks the same, so callers can skip the redraw.
    pub fn set_progress(&mut self, progress: Option<TerminalProgress>, index: usize) -> bool {
        let Some(tab) = self.tabs.get_mut(index) else { return false };
        let old = std::mem::replace(&mut tab.state.progress, progress);
        old.map(|p| p.state) != progress.map(|p| p.state)
            || old.and_then(|p| p.percent) != progress.and_then(|p| p.percent)
    }

    pub fn set_command_running(&mut self, running: bool, index: usize) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.state.is_command_running = running;
        }
    }

    pub fn running_command_tab_index(&self) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.state.is_command_running)
    }

    /// Sets the title; skips transient titles that flash before the prompt
    /// (`cd …`, `git switch …`, `git checkout …`).
    pub fn update_title(&mut self, index: usize, title: &str) {
        let trimmed = title.trim_matches(' ');
        if ["cd ", "git switch ", "git checkout "].iter().any(|prefix| trimmed.starts_with(prefix)) {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.set_title(title);
        }
    }

    /// True when the folder changed (the rules engine re-evaluates the tab).
    pub fn update_working_directory(&mut self, index: usize, directory: &str) -> bool {
        let Some(tab) = self.tabs.get_mut(index) else { return false };
        let changed = tab.working_directory() != directory;
        tab.set_working_directory(directory);
        changed
    }

    /// Returns true: a remote change always re-evaluates the tab.
    pub fn update_remote_session(&mut self, index: usize, session: Option<RemoteSessionType>) -> bool {
        let Some(tab) = self.tabs.get_mut(index) else { return false };
        if session.is_none() {
            tab.state.remote_working_directory = None;
        }
        tab.state.remote_session = session;
        true
    }

    /// True when the remote folder changed.
    pub fn update_remote_working_directory(&mut self, index: usize, directory: Option<&str>) -> bool {
        let Some(tab) = self.tabs.get_mut(index) else { return false };
        let changed = tab.state.remote_working_directory.as_deref() != directory;
        tab.state.remote_working_directory = directory.map(str::to_string);
        changed
    }

    pub fn set_sidebar_state(&mut self, index: usize, visible: bool, width: f64) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.state.sidebar_visible = Some(visible);
            tab.state.sidebar_width = Some(width);
        }
    }

    /// Sets the hand-picked and effective profile; false when nothing changed.
    pub fn set_profile(
        &mut self,
        index: usize,
        override_: Option<String>,
        effective: Option<String>,
        source: Option<ProfileSource>,
    ) -> bool {
        let Some(tab) = self.tabs.get_mut(index) else { return false };
        let state = &mut tab.state;
        if state.profile_override == override_ && state.profile == effective && state.profile_source == source {
            return false;
        }
        state.profile_override = override_;
        state.profile = effective;
        state.profile_source = source;
        true
    }

    /// False when nothing changed.
    pub fn set_trigger_mark(&mut self, mark: Option<String>, index: usize) -> bool {
        match self.tabs.get_mut(index) {
            Some(tab) if tab.state.trigger_mark != mark => {
                tab.state.trigger_mark = mark;
                true
            }
            _ => false,
        }
    }

    /// True when the process name changed.
    pub fn update_foreground_process(
        &mut self,
        index: usize,
        process: &str,
        pid: Option<i32>,
        category: Option<String>,
        metadata: BTreeMap<String, String>,
    ) -> bool {
        let Some(tab) = self.tabs.get_mut(index) else { return false };
        let changed = tab.state.foreground_process != process;
        tab.state.foreground_process = process.to_string();
        tab.state.foreground_process_pid = pid;
        tab.state.foreground_process_category = category;
        tab.state.foreground_process_metadata = metadata;
        tab.state.content_state.update_terminal(|terminal| terminal.foreground_process = process.to_string());
        changed
    }

    pub fn update_shell_pid(&mut self, index: usize, pid: i32) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.state.shell_pid = pid;
            tab.state.content_state.update_terminal(|terminal| terminal.shell_pid = pid);
        }
    }

    /// Replaces the tab's content and mirrors it into the tab's fields.
    /// `category_of` names a foreground process's category (`ai`, …).
    pub fn update_content_state(
        &mut self,
        index: usize,
        content: ContentState,
        category_of: impl Fn(&str) -> Option<String>,
    ) {
        let Some(tab) = self.tabs.get_mut(index) else { return };
        let state = &mut tab.state;
        state.content_type = content.content_type();
        state.title = content.title().to_string();
        match &content {
            ContentState::Terminal(terminal) => {
                state.working_directory = terminal.working_directory.clone();
                state.shell_pid = terminal.shell_pid;
                state.foreground_process = terminal.foreground_process.clone();
                state.foreground_process_pid = None;
                state.foreground_process_category = category_of(&terminal.foreground_process);
                state.foreground_process_metadata = BTreeMap::new();
            }
            other => {
                if let Some(directory) = other.file_directory() {
                    state.working_directory = directory;
                }
            }
        }
        state.content_state = content;
    }

    /// Sets the agent session running in the active tab.
    pub fn update_agent_session_id(&mut self, session: Option<String>) {
        if let Some(tab) = self.active.and_then(|index| self.tabs.get_mut(index)) {
            tab.state.agent_session_id = session;
        }
    }

    /// Removes and returns a tab; its view stays alive (cross-pane drag).
    pub fn extract_tab(&mut self, index: usize) -> Option<Tab> {
        if index >= self.tabs.len() {
            return None;
        }
        let tab = self.tabs.remove(index);
        if let Some(active) = self.active {
            if active >= self.tabs.len() {
                self.active = self.tabs.len().checked_sub(1);
            } else if index < active {
                self.active = Some(active - 1);
            }
        }
        self.prune_groups();
        Some(tab)
    }

    /// Inserts an existing tab at `index`, clamped into range, and makes it
    /// active. A tab from another pane arrives ungrouped.
    pub fn insert_tab(&mut self, mut tab: Tab, index: isize) {
        let wanted = index.clamp(0, self.tabs.len() as isize) as usize;
        if self.group(tab.group_id).is_none() {
            tab.group_id = None;
        }
        let at = self.index_outside_foreign_crew(wanted, tab.group_id);
        let own = tab.group_id;
        self.tabs.insert(at, tab);
        self.active = Some(at);
        self.tabs[at].group_id =
            Self::group_after_move(own, self.gid_at(at as isize - 1), self.gid_at(at as isize + 1), false);
        if let Some(gid) = self.tabs[at].group_id {
            self.update_group(gid, |group| group.is_collapsed = false);
        }
        self.prune_groups();
    }

    pub fn stop_all(&mut self) {
        self.tabs.clear();
    }
}

#[cfg(test)]
mod tests;
