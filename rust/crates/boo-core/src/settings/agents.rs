//! Agent, notification, scrollback and tmux settings.

use super::{
    json, keys, AgentRecoveryMode, AppIconStyle, AppSettings, DigitKeysSelect, ProgramResumeMode, SettingsStore,
    TmuxMode, PALETTE_RECENT_LIMIT,
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

impl<S: SettingsStore> AppSettings<S> {
    bool_settings! {
        agent_cost_tracking / set_agent_cost_tracking = "agentCostTracking", false;
        port_notifications_enabled / set_port_notifications_enabled = "portNotificationsEnabled", true;
        error_agent_button_enabled / set_error_agent_button_enabled = "errorAgentButtonEnabled", true;
        activity_notifications_enabled / set_activity_notifications_enabled = "activityNotificationsEnabled", true;
        notification_group_bursts / set_notification_group_bursts = "notificationGroupBursts", true;
        notify_agent_needs_input / set_notify_agent_needs_input = "notifyAgentNeedsInput", true;
        notify_agent_done / set_notify_agent_done = "notifyAgentDone", true;
        notify_agent_error / set_notify_agent_error = "notifyAgentError", true;
        notify_sound / set_notify_sound = "notifySound", true;
        notify_dock_badge / set_notify_dock_badge = "notifyDockBadge", true;
        notify_only_when_away / set_notify_only_when_away = "notifyOnlyWhenAway", false;
        resume_agents_after_quit / set_resume_agents_after_quit = "resumeAgentsAfterQuit", false;
        resume_agents_immediately / set_resume_agents_immediately = "resumeAgentsImmediately", true;
        continue_interrupted_agents / set_continue_interrupted_agents = "continueInterruptedAgents", false;
        secure_keyboard_entry / set_secure_keyboard_entry = "secureKeyboardEntry", false;
        // macOS: Ctrl+1..9 jump to bookmarks; off leaves Ctrl+digit to Spaces and programs.
        bookmark_digit_shortcuts / set_bookmark_digit_shortcuts = "bookmarkDigitShortcuts", true;
    }

    /// Whether terminals run in the background `boo-ptyd` server, so they
    /// outlive the app (default on where unix sockets exist).
    pub fn persistent_terminals(&self) -> bool {
        self.bool_or("persistentTerminals", cfg!(unix))
    }

    pub fn set_persistent_terminals(&mut self, value: bool) {
        self.put("persistentTerminals", Value::Bool(value));
    }

    string_settings! {
        // A full ntfy topic URL (https://ntfy.sh/my-topic); empty turns push off.
        ntfy_url / set_ntfy_url = "ntfyUrl", "";
    }

    int_settings! {
        notify_min_command_seconds / set_notify_min_command_seconds = "notifyMinCommandSeconds", 10;
        notification_expiry_minutes / set_notification_expiry_minutes = "notificationExpiryMinutes", 15;
    }

    fn positive_double(&self, key: &str) -> Option<f64> {
        Some(self.double(key)).filter(|value| *value > 0.0)
    }

    /// None when unset or not positive.
    pub fn agent_budget_per_task(&self) -> Option<f64> {
        self.positive_double("agentBudgetPerTask")
    }

    pub fn set_agent_budget_per_task(&mut self, value: Option<f64>) {
        self.put("agentBudgetPerTask", json::num(value.unwrap_or(0.0)));
    }

    pub fn agent_budget_per_day(&self) -> Option<f64> {
        self.positive_double("agentBudgetPerDay")
    }

    pub fn set_agent_budget_per_day(&mut self, value: Option<f64>) {
        self.put("agentBudgetPerDay", json::num(value.unwrap_or(0.0)));
    }

    str_choice_settings! {
        agent_recovery / set_agent_recovery: AgentRecoveryMode = "agentRecovery", Resume;
        app_icon / set_app_icon: AppIconStyle = "appIcon", Dark;
        digit_keys_select / set_digit_keys_select: DigitKeysSelect = "digitKeysSelect", Auto;
        program_resume / set_program_resume: ProgramResumeMode = "programResume", Ask;
    }

    /// The remote control port, 1024 to 65535; 8899 otherwise.
    pub fn remote_control_port(&self) -> i64 {
        let value = self.integer("remoteControlPort");
        if (1024..=65535).contains(&value) {
            value
        } else {
            8899
        }
    }

    pub fn set_remote_control_port(&mut self, value: i64) {
        self.put("remoteControlPort", Value::from(value));
    }

    /// Not saved to the settings file.
    pub fn welcome_shown(&self) -> bool {
        self.bool_or(keys::WELCOME_SHOWN, false)
    }

    pub fn set_welcome_shown(&mut self, value: bool) {
        self.put_quietly(keys::WELCOME_SHOWN, Value::Bool(value));
    }

    pub fn shortcut_overrides(&self) -> BTreeMap<String, String> {
        let Some(Value::Object(map)) = self.object("shortcutOverrides") else {
            return BTreeMap::new();
        };
        map.iter()
            .map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
            .collect::<Option<_>>()
            .unwrap_or_default()
    }

    pub fn set_shortcut_overrides(&mut self, overrides: &BTreeMap<String, String>) {
        let map: Map<String, Value> = overrides.iter().map(|(k, v)| (k.clone(), Value::from(v.clone()))).collect();
        self.put("shortcutOverrides", Value::Object(map));
    }

    /// Recent command palette entries, newest first. Not saved to the file.
    pub fn palette_recents(&self) -> Vec<String> {
        self.strings(keys::PALETTE_RECENTS)
    }

    pub fn set_palette_recents(&mut self, recents: &[String]) {
        let kept = &recents[..recents.len().min(PALETTE_RECENT_LIMIT)];
        self.put_quietly(keys::PALETTE_RECENTS, Value::from(kept.to_vec()));
    }

    bool_settings! {
        restore_scrollback / set_restore_scrollback = "restoreScrollback", true;
        tmux_integration / set_tmux_integration = "tmuxIntegration", true;
        tmux_auto_unpause / set_tmux_auto_unpause = "tmuxAutoUnpause", false;
        tmux_external_windows_in_background / set_tmux_external_windows_in_background =
            "tmuxExternalWindowsInBackground", true;
        tmux_mirror_paste_buffer / set_tmux_mirror_paste_buffer = "tmuxMirrorPasteBuffer", false;
        tmux_reattach_on_launch / set_tmux_reattach_on_launch = "tmuxReattachOnLaunch", false;
    }

    int_settings! {
        tmux_history_lines / set_tmux_history_lines = "tmuxHistoryLines", 1000;
        tmux_pause_after_seconds / set_tmux_pause_after_seconds = "tmuxPauseAfterSeconds", 0;
        tmux_attach_window_limit / set_tmux_attach_window_limit = "tmuxAttachWindowLimit", 10;
    }

    /// Never while tmux integration is off; else the stored mode, or ask.
    pub fn tmux_mode(&self) -> TmuxMode {
        if !self.tmux_integration() {
            return TmuxMode::Never;
        }
        self.string("tmuxMode").and_then(|raw| TmuxMode::from_raw(&raw)).unwrap_or(TmuxMode::Ask)
    }

    pub fn set_tmux_mode(&mut self, mode: TmuxMode) {
        self.put("tmuxMode", Value::from(mode.raw()));
    }
}
