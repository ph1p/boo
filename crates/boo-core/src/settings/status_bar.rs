//! Status bar segment order and visibility.

use super::{keys, AppSettings, SettingsStore, StatusBarClockFormat, StatusBarPathStyle, EXPLORER, GIT_PANEL};
use crate::status_layout::{self, Layout};
use serde_json::Value;

impl<S: SettingsStore> AppSettings<S> {
    bool_settings! {
        status_bar_show_path / set_status_bar_show_path = "statusBarShowPath", true;
        status_bar_separators / set_status_bar_separators = "statusBarSeparators", true;
    }

    int_choice_settings! {
        status_bar_clock_format / set_status_bar_clock_format: StatusBarClockFormat =
            "statusBarClockFormat", HoursMinutes;
        status_bar_path_style / set_status_bar_path_style: StatusBarPathStyle = "statusBarPathStyle", Abbreviated;
    }

    /// Kept in the git panel's plugin settings.
    pub fn status_bar_show_git_branch(&self) -> bool {
        self.plugin_bool(GIT_PANEL, "showBranch", true)
    }

    pub fn set_status_bar_show_git_branch(&mut self, value: bool) {
        self.set_plugin_setting(GIT_PANEL, "showBranch", Value::Bool(value));
    }

    /// Longest branch name shown; 20 when unset. The setter clamps to 4…80.
    pub fn status_bar_branch_max_length(&self) -> i64 {
        let value = self.integer("statusBarBranchMaxLength");
        if value > 0 {
            value
        } else {
            20
        }
    }

    pub fn set_status_bar_branch_max_length(&mut self, value: i64) {
        self.put("statusBarBranchMaxLength", Value::from(value.clamp(4, 80)));
    }

    /// Segment order and visibility (`statusBarLayout`). Before the first
    /// save it reads the older keys the Swift app writes.
    pub fn status_bar_layout(&self) -> Layout {
        self.object(keys::STATUS_BAR_LAYOUT)
            .and_then(|value| Layout::from_value(&value))
            .unwrap_or_else(|| self.legacy_status_bar_layout())
    }

    /// The global sidebar column (`sidebarLayout`): the switcher, the main
    /// panel and the islands kept open. A workspace may override it.
    pub fn sidebar_layout(&self) -> crate::sidebar_layout::SidebarLayout {
        self.object(keys::SIDEBAR_LAYOUT)
            .and_then(|value| crate::sidebar_layout::SidebarLayout::from_value(&value))
            .unwrap_or_default()
    }

    pub fn set_sidebar_layout(&mut self, layout: &crate::sidebar_layout::SidebarLayout) {
        self.put(keys::SIDEBAR_LAYOUT, layout.to_value());
    }

    pub fn set_status_bar_layout(&mut self, layout: &Layout) {
        self.put(keys::STATUS_BAR_LAYOUT, layout.to_value());
    }

    fn update_status_bar_layout(&mut self, change: impl FnOnce(&mut Layout)) {
        let mut layout = self.status_bar_layout();
        change(&mut layout);
        self.set_status_bar_layout(&layout);
    }

    /// The layout the older keys describe: both orders, the hidden list and
    /// each built-in segment's own toggle (`path` the explorer's `showPath`).
    fn legacy_status_bar_layout(&self) -> Layout {
        let mut hidden = self.strings("statusBarHiddenSegments");
        let mut hide = |id: &str, shown: bool| {
            if !shown && !hidden.iter().any(|s| s == id) {
                hidden.push(id.to_string());
            }
        };
        hide("path", self.plugin_bool(EXPLORER, "showPath", true));
        hide("git-branch", self.status_bar_show_git_branch());
        for id in ["time", "pane-info", "ports", "environment"] {
            if let Some(key) = Self::segment_toggle(id) {
                hide(id, self.bool_or(key, true));
            }
        }
        Layout { left: self.strings("statusBarLeftOrder"), right: self.strings("statusBarRightOrder"), hidden }
    }

    /// Writes `statusBarLayout` from the older keys once, when they differ
    /// from the default. The older keys stay as they are.
    pub(super) fn migrate_status_bar_layout(&mut self) {
        if self.has(keys::STATUS_BAR_LAYOUT) {
            return;
        }
        let legacy = self.legacy_status_bar_layout();
        if legacy != Layout::default() {
            self.put_quietly(keys::STATUS_BAR_LAYOUT, legacy.to_value());
        }
    }

    pub fn status_bar_show_time(&self) -> bool {
        !self.is_status_bar_segment_hidden("time")
    }

    pub fn set_status_bar_show_time(&mut self, value: bool) {
        self.set_status_bar_segment("time", !value);
    }

    pub fn status_bar_show_pane_info(&self) -> bool {
        !self.is_status_bar_segment_hidden("pane-info")
    }

    pub fn set_status_bar_show_pane_info(&mut self, value: bool) {
        self.set_status_bar_segment("pane-info", !value);
    }

    pub fn status_bar_show_ports(&self) -> bool {
        !self.is_status_bar_segment_hidden("ports")
    }

    pub fn set_status_bar_show_ports(&mut self, value: bool) {
        self.set_status_bar_segment("ports", !value);
    }

    pub fn status_bar_show_connection(&self) -> bool {
        !self.is_status_bar_segment_hidden("environment")
    }

    pub fn set_status_bar_show_connection(&mut self, value: bool) {
        self.set_status_bar_segment("environment", !value);
    }

    pub fn status_bar_left_order(&self) -> Vec<String> {
        self.status_bar_layout().left
    }

    pub fn set_status_bar_left_order(&mut self, ids: &[String]) {
        self.update_status_bar_layout(|layout| layout.left = ids.to_vec());
    }

    pub fn status_bar_right_order(&self) -> Vec<String> {
        self.status_bar_layout().right
    }

    pub fn set_status_bar_right_order(&mut self, ids: &[String]) {
        self.update_status_bar_layout(|layout| layout.right = ids.to_vec());
    }

    /// Hidden segments that have no toggle of their own (plugin segments),
    /// as the Swift app keeps them.
    pub fn status_bar_hidden_segments(&self) -> Vec<String> {
        let layout = self.status_bar_layout();
        layout.hidden.into_iter().filter(|id| Self::segment_toggle(id).is_none()).collect()
    }

    /// Replaces the hidden segments that have no toggle of their own.
    pub fn set_status_bar_hidden_segments(&mut self, ids: &[String]) {
        self.update_status_bar_layout(|layout| {
            layout.hidden.retain(|id| Self::segment_toggle(id).is_some());
            for id in ids {
                layout.set_hidden(id, true);
            }
        });
    }

    /// The key of a built-in segment's own toggle in the older layout.
    fn segment_toggle(id: &str) -> Option<&'static str> {
        match id {
            "time" => Some("statusBarShowTime"),
            "pane-info" => Some("statusBarShowPaneInfo"),
            "ports" => Some("statusBarShowPorts"),
            "environment" => Some("statusBarShowConnection"),
            _ => None,
        }
    }

    pub fn is_status_bar_segment_hidden(&self, id: &str) -> bool {
        self.status_bar_layout().is_hidden(id)
    }

    pub fn set_status_bar_segment(&mut self, id: &str, hidden: bool) {
        self.update_status_bar_layout(|layout| layout.set_hidden(id, hidden));
    }

    /// Saves both sides at once.
    pub fn set_status_bar_order(&mut self, left: &[String], right: &[String]) {
        self.update_status_bar_layout(|layout| {
            layout.set_order(status_layout::Arrangement { left: left.to_vec(), right: right.to_vec() })
        });
    }

    /// Back to the default order with every segment shown.
    pub fn reset_status_bar_layout(&mut self) {
        self.set_status_bar_layout(&Layout::default());
    }
}
