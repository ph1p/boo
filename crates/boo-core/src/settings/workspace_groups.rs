//! Saved workspace groups.

use super::{keys, AppSettings, SettingsStore};
use crate::pane::WorkspaceColor;
use crate::workspace::{groups, Rgb, WorkspaceGroup};
use serde_json::Value;

impl<S: SettingsStore> AppSettings<S> {
    /// The saved groups; unreadable entries are skipped.
    pub fn workspace_groups(&self) -> Vec<WorkspaceGroup> {
        let Some(Value::Array(items)) = self.object(keys::WORKSPACE_GROUPS) else {
            return Vec::new();
        };
        if !items.iter().all(Value::is_object) {
            return Vec::new();
        }
        items.iter().filter_map(|item| item.as_object().and_then(WorkspaceGroup::from_dictionary)).collect()
    }

    /// Saves `groups`, dropping any without members.
    pub fn set_workspace_groups(&mut self, groups: &[WorkspaceGroup]) {
        let kept: Vec<Value> =
            groups.iter().filter(|g| !g.members.is_empty()).map(|g| Value::Object(g.to_dictionary())).collect();
        self.put(keys::WORKSPACE_GROUPS, Value::Array(kept));
    }

    fn update_groups(&mut self, body: impl FnOnce(&mut Vec<WorkspaceGroup>) -> bool) -> bool {
        let mut list = self.workspace_groups();
        let changed = body(&mut list);
        if changed {
            self.set_workspace_groups(&list);
        }
        changed
    }

    pub fn workspace_group_for_member(&self, member: &str) -> Option<WorkspaceGroup> {
        groups::group_for_member(&self.workspace_groups(), member).cloned()
    }

    pub fn workspace_group(&self, id: &str) -> Option<WorkspaceGroup> {
        self.workspace_groups().into_iter().find(|group| group.id == id)
    }

    /// Moves a workspace into group `to`, or out of every group with None.
    pub fn assign_workspace(&mut self, member: &str, to: Option<&str>) -> bool {
        self.update_groups(|list| groups::assign(list, member, to))
    }

    pub fn remove_workspaces_from_groups(&mut self, members: &[String]) -> bool {
        self.update_groups(|list| groups::remove_members(list, members))
    }

    /// A new group of `members`; None for a blank name or no members.
    pub fn create_workspace_group(&mut self, name: &str, members: &[String]) -> Option<String> {
        let mut list = self.workspace_groups();
        let id = groups::create(&mut list, name, members)?;
        self.set_workspace_groups(&list);
        Some(id)
    }

    pub fn next_workspace_group_name(&self) -> String {
        groups::next_name(&self.workspace_groups())
    }

    pub fn rename_workspace_group(&mut self, id: &str, name: &str) -> bool {
        self.update_groups(|list| groups::rename(list, id, name))
    }

    pub fn set_workspace_group_collapsed(&mut self, id: &str, collapsed: bool) -> bool {
        self.update_groups(|list| groups::set_collapsed(list, id, collapsed))
    }

    pub fn set_workspace_group_color(&mut self, id: &str, color: WorkspaceColor) -> bool {
        self.update_groups(|list| groups::set_color(list, id, color))
    }

    pub fn set_workspace_group_custom_color(&mut self, id: &str, color: Rgb) -> bool {
        self.update_groups(|list| groups::set_custom_color(list, id, color))
    }

    pub fn delete_workspace_group(&mut self, id: &str) -> bool {
        self.update_groups(|list| groups::delete(list, id))
    }
}
