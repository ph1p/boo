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

mod items;
#[cfg(test)]
mod tests;
mod view;

use items::{
    agent_items, agent_label, closed_items, collect_tabs, command_items, file_items, open_file, previous_id,
    recent_items, remember, tab_items, tilde,
};
pub use items::{agent_summary, file_icon, previous_workspace, workspace_sections};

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
/// Workspaces closed earlier, from File > Open Recent.
const OPEN_RECENT: &str = "Open Recent";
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
    /// An Open Recent workspace, by its folder.
    Recent(String),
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
