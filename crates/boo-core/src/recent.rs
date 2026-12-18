//! Open Recent: the workspaces closed last, newest first, one per folder.
//!
//! Unlike Recently Closed (`closed`), entries never expire. Each keeps its
//! workspace's whole layout as a session entry and opens again with fresh
//! shells in the same folders. A workspace closed again replaces the entry
//! for its folder and moves to the top.

use crate::closed::now;
use crate::path;
use crate::session::{SessionWindow, SessionWorkspace};
use crate::session_convert::{self, RestoreOptions, TabExtras};
use crate::workspace::{SidebarWorkspaceState, Workspace};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How many workspaces Open Recent remembers.
pub const CAPACITY: usize = 20;

/// A workspace in Open Recent, and when it closed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentWorkspace {
    /// Seconds since the Unix epoch.
    pub closed_at: u64,
    pub workspace: SessionWorkspace,
}

impl RecentWorkspace {
    /// The workspace's own name, or its folder's.
    pub fn name(&self) -> String {
        self.workspace
            .custom_name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| path::last_path_component(&self.workspace.folder_path).to_string())
    }

    pub fn folder(&self) -> &str {
        &self.workspace.folder_path
    }

    /// The workspace rebuilt with fresh tabs. None when `exists` no longer
    /// accepts its folder.
    pub fn reopen(&self, exists: &dyn Fn(&str) -> bool) -> Option<Workspace> {
        let window = SessionWindow::new(0, vec![self.workspace.clone()]);
        let options = RestoreOptions { exists, default_sidebar: SidebarWorkspaceState::default() };
        session_convert::workspaces_from_window(&window, &options).workspaces.into_iter().next()
    }
}

/// The recent workspaces, newest first, at most [`CAPACITY`], one per folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecentWorkspaces {
    entries: Vec<RecentWorkspace>,
    /// Changed since [`RecentWorkspaces::take_changed`] last ran.
    changed: bool,
}

impl RecentWorkspaces {
    /// Records `ws` closed now. A tmux workspace (never saved) is skipped.
    pub fn record(&mut self, ws: &Workspace) {
        self.record_at(ws, now());
    }

    pub fn record_at(&mut self, ws: &Workspace, closed_at: u64) {
        let mut copy = [ws.clone()];
        let saved = session_convert::build_window(&mut copy, Some(0), &TabExtras::default());
        if let Some(workspace) = saved.workspaces.into_iter().next() {
            self.push(RecentWorkspace { closed_at, workspace });
        }
    }

    /// Puts `entry` on top, replacing the one for the same folder.
    pub fn push(&mut self, entry: RecentWorkspace) {
        if entry.workspace.folder_path.is_empty() {
            return;
        }
        self.entries.retain(|old| old.workspace.folder_path != entry.workspace.folder_path);
        self.entries.insert(0, entry);
        self.entries.truncate(CAPACITY);
        self.changed = true;
    }

    /// The entry at `place` (0 the newest).
    pub fn get(&self, place: usize) -> Option<&RecentWorkspace> {
        self.entries.get(place)
    }

    /// Takes the entry at `place` (0 the newest).
    pub fn take(&mut self, place: usize) -> Option<RecentWorkspace> {
        (place < self.entries.len()).then(|| {
            self.changed = true;
            self.entries.remove(place)
        })
    }

    /// Drops the entry for `folder`, as when that folder opens again.
    pub fn forget(&mut self, folder: &str) {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.workspace.folder_path != folder);
        self.changed |= self.entries.len() != before;
    }

    pub fn clear(&mut self) {
        self.changed |= !self.entries.is_empty();
        self.entries.clear();
    }

    /// The entries, newest first.
    pub fn iter(&self) -> impl Iterator<Item = &RecentWorkspace> {
        self.entries.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the list changed since the last call, which resets it.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// The entries as saved, newest first.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(&self.entries).unwrap_or_default()
    }

    /// The entries saved in `value`. An entry that does not parse is
    /// skipped, and so is a second one for a folder.
    pub fn from_value(value: &Value) -> Self {
        let mut items = Self::default();
        let entries = value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| serde_json::from_value::<RecentWorkspace>(entry.clone()).ok());
        for entry in entries {
            let seen = items.entries.iter().any(|old| old.workspace.folder_path == entry.workspace.folder_path);
            if !seen && !entry.workspace.folder_path.is_empty() && items.entries.len() < CAPACITY {
                items.entries.push(entry);
            }
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(folder: &str) -> Workspace {
        Workspace::new(folder, SidebarWorkspaceState::default())
    }

    #[test]
    fn newest_first_and_one_per_folder() {
        let mut recent = RecentWorkspaces::default();
        recent.record_at(&ws("/a"), 1);
        recent.record_at(&ws("/b"), 2);
        recent.record_at(&ws("/a"), 3);
        let folders: Vec<&str> = recent.iter().map(RecentWorkspace::folder).collect();
        assert_eq!(folders, ["/a", "/b"]);
        assert_eq!(recent.get(0).map(|entry| entry.closed_at), Some(3));
        assert_eq!(recent.get(0).map(RecentWorkspace::name).as_deref(), Some("a"));
    }

    #[test]
    fn keeps_at_most_capacity() {
        let mut recent = RecentWorkspaces::default();
        for n in 0..CAPACITY + 5 {
            recent.record_at(&ws(&format!("/w{n}")), n as u64);
        }
        assert_eq!(recent.len(), CAPACITY);
        assert_eq!(recent.get(0).map(RecentWorkspace::folder), Some(format!("/w{}", CAPACITY + 4).as_str()));
    }

    #[test]
    fn round_trips_and_reopens_the_layout() {
        let mut recent = RecentWorkspaces::default();
        let mut open = ws("/a");
        open.custom_name = Some("api".to_string());
        recent.record_at(&open, 7);
        recent.record_at(&ws("/b"), 8);
        let back = RecentWorkspaces::from_value(&recent.to_value());
        assert_eq!(back.len(), 2);
        let entry = back.get(1).expect("entry");
        assert_eq!(entry.name(), "api");
        let reopened = entry.reopen(&|_| true).expect("reopens");
        assert_eq!(reopened.folder_path, "/a");
        assert_eq!(reopened.custom_name.as_deref(), Some("api"));
        assert!(entry.reopen(&|_| false).is_none(), "a gone folder does not reopen");
    }

    #[test]
    fn broken_entries_are_skipped() {
        let value = serde_json::json!([{ "closedAt": 1 }, "nope"]);
        assert!(RecentWorkspaces::from_value(&value).is_empty());
    }

    #[test]
    fn changes_are_tracked() {
        let mut recent = RecentWorkspaces::default();
        assert!(!recent.take_changed());
        recent.record_at(&ws("/a"), 1);
        assert!(recent.take_changed());
        assert!(!recent.take_changed());
        recent.forget("/nope");
        assert!(!recent.take_changed());
        recent.forget("/a");
        assert!(recent.take_changed());
    }
}
