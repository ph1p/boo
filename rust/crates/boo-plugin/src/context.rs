//! What a plugin sees of the app on a call: the focused terminal, the theme
//! and the host.

use boo_core::id::Id;
use boo_core::remote::RemoteSessionType;
use serde_json::Value;

use crate::host::Host;
use crate::theme::Theme;

/// The focused terminal of the active workspace, as of this frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TerminalContext {
    /// The focused tab, `None` with no workspace open.
    pub tab: Option<Id>,
    /// The pane that holds the focused tab.
    pub pane: Option<Id>,
    /// The terminal's working directory: the remote one during a remote
    /// session once known, the local one otherwise.
    pub cwd: String,
    /// The remote working directory during a remote session, once the shell
    /// reported it (Swift's `remoteCwd`).
    pub remote_cwd: Option<String>,
    /// The local working directory, even during a remote session.
    pub local_cwd: String,
    /// The folder of the active workspace.
    pub workspace_folder: String,
    /// The active workspace's id and its sidebar name.
    pub workspace_id: Option<Id>,
    pub workspace_name: String,
    /// The git work tree holding `local_cwd`, `None` outside one or during a
    /// remote session.
    pub git_root: Option<String>,
    /// The foreground process name, `""` at the shell prompt.
    pub process: String,
    /// The tab title.
    pub title: String,
    /// The ssh, mosh or container session the terminal is in.
    pub remote: Option<RemoteSessionType>,
    /// The last command's exit code, once one ended.
    pub last_exit_code: Option<i32>,
}

impl TerminalContext {
    /// A local terminal in `cwd`, for tests.
    pub fn local(cwd: impl Into<String>) -> Self {
        let cwd = cwd.into();
        Self { tab: Some(Id::new()), pane: Some(Id::new()), workspace_folder: cwd.clone(), cwd, ..Self::default() }
    }

    pub fn is_remote(&self) -> bool {
        self.remote.is_some()
    }
}

/// One call's view of the app for one plugin.
pub struct PluginContext<'a> {
    pub terminal: &'a TerminalContext,
    pub theme: &'a Theme,
    pub host: &'a mut dyn Host,
    /// The plugin this context was made for; scopes the setting helpers.
    pub plugin_id: &'a str,
}

impl<'a> PluginContext<'a> {
    pub fn new(plugin_id: &'a str, terminal: &'a TerminalContext, theme: &'a Theme, host: &'a mut dyn Host) -> Self {
        Self { terminal, theme, host, plugin_id }
    }

    /// This plugin's setting `key`.
    pub fn setting(&self, key: &str) -> Option<Value> {
        self.host.plugin_setting(self.plugin_id, key)
    }

    pub fn setting_bool(&self, key: &str, default: bool) -> bool {
        self.setting(key).and_then(|v| v.as_bool()).unwrap_or(default)
    }

    pub fn setting_string(&self, key: &str, default: &str) -> String {
        self.setting(key).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| default.to_string())
    }

    pub fn setting_f64(&self, key: &str, default: f64) -> f64 {
        self.setting(key).and_then(|v| v.as_f64()).unwrap_or(default)
    }

    pub fn set_setting(&mut self, key: &str, value: impl Into<Value>) {
        let id = self.plugin_id.to_string();
        self.host.set_plugin_setting(&id, key, value.into());
    }

    /// A context for another plugin id over the same frame state.
    pub fn reborrow(&mut self) -> PluginContext<'_> {
        PluginContext { terminal: self.terminal, theme: self.theme, host: &mut *self.host, plugin_id: self.plugin_id }
    }
}
