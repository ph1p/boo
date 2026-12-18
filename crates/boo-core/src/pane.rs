//! A pane's tabs and the groups they form.
//!
//! A group is a contiguous run of tabs in one pane. A crew is an agent's
//! tab and the helpers it started, nested in it (`crew.rs`).

mod color;
mod crew;
mod groups;
mod tab;

pub use color::*;
pub use tab::*;

use crate::content::{ContentState, ContentType};
use crate::path;
use crate::remote::RemoteSessionType;
use crate::Id;
use std::collections::BTreeMap;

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
        let active = self.active_tab_id();
        let tab = self.tabs.remove(source);
        let own = tab.group_id;
        let id = tab.id;
        self.tabs.insert(destination, tab);
        // Its own helpers move with it and share its group; they don't make
        // it less alone there.
        let alone = !self.tabs.iter().any(|other| {
            other.id != id && other.crew_parent != Some(id) && other.group_id.is_some() && other.group_id == own
        });
        self.tabs[destination].group_id = Self::group_after_move(
            own,
            self.gid_at(destination as isize - 1),
            self.gid_at(destination as isize + 1),
            alone,
        );
        // Keep the active tab pointing at the same tab.
        self.restore_active(active);
        self.tidy();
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
        if tab.state.remote_session == session {
            return false;
        }
        // A new session starts in its own home, not in the last one's folder.
        tab.state.remote_working_directory = None;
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
        let was_active = self.active == Some(index);
        let tab = self.tabs.remove(index);
        // A shown helper that leaves hands the view back to its parent.
        let parent = tab.crew_parent.filter(|_| was_active).and_then(|parent| self.index_of(parent));
        if let Some(parent) = parent {
            self.active = Some(parent);
        } else if let Some(active) = self.active {
            if active >= self.tabs.len() {
                self.active = self.tabs.len().checked_sub(1);
            } else if index < active {
                self.active = Some(active - 1);
            }
        }
        self.tidy();
        Some(tab)
    }

    /// Inserts an existing tab at `index`, clamped into range, and makes it
    /// active. A tab from another pane arrives ungrouped.
    pub fn insert_tab(&mut self, tab: Tab, index: isize) {
        self.place(tab, index);
        self.tidy();
    }

    /// `insert_tab` without the tidying, for callers that insert more first.
    /// Returns where the tab went.
    fn place(&mut self, mut tab: Tab, index: isize) -> usize {
        if self.group(tab.group_id).is_none() {
            tab.group_id = None;
        }
        let at = index.clamp(0, self.tabs.len() as isize) as usize;
        let own = tab.group_id;
        self.tabs.insert(at, tab);
        self.active = Some(at);
        self.tabs[at].group_id =
            Self::group_after_move(own, self.gid_at(at as isize - 1), self.gid_at(at as isize + 1), false);
        if let Some(gid) = self.tabs[at].group_id {
            self.update_group(gid, |group| group.is_collapsed = false);
        }
        at
    }

    pub fn stop_all(&mut self) {
        self.tabs.clear();
    }
}

#[cfg(test)]
mod tests;
