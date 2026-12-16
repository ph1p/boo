//! A tab, its state and progress, and the tab groups of a pane.

use super::WorkspaceColor;
use crate::content::{ContentState, ContentType, PluginViewContentState};
use crate::remote::RemoteSessionType;
use crate::Id;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, SystemTime};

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
    /// A panel card's share of its pane's height, against the other cards'
    /// weights; unset takes their mean. Saved.
    pub card_weight: Option<f64>,
    /// A script written in the compose editor and not yet run; runtime.
    pub compose_draft: String,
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
            card_weight: None,
            compose_draft: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabGroup {
    pub id: Id,
    pub name: String,
    pub color: WorkspaceColor,
    pub is_collapsed: bool,
}

impl TabGroup {
    pub fn new(id: Id, name: impl Into<String>, color: WorkspaceColor) -> Self {
        Self { id, name: name.into(), color, is_collapsed: false }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub id: Id,
    pub state: TabState,
    /// The group in this pane the tab belongs to.
    pub group_id: Option<Id>,
    /// Set for a helper agent's tab: the tab in this pane it is nested in
    /// (see `crew.rs`). A helper never shows in the tab bar.
    pub crew_parent: Option<Id>,
}

impl Tab {
    pub fn new(state: TabState) -> Self {
        Self { id: Id::new(), state, group_id: None, crew_parent: None }
    }

    /// A tab with a given id, to bring a closed tab back as itself.
    pub fn with_id(id: Id, state: TabState) -> Self {
        Self { id, state, group_id: None, crew_parent: None }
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
