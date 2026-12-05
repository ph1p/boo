//! Hosts: the SSH hosts of `~/.ssh/config` (and its includes) in a sidebar
//! panel. Click connects in a new tab, ⌥-click in a split; open sessions and
//! recent connections show per host.
//!
//! Layers: [`model`] parses and groups (pure, tested), the [`Poller`] reads
//! the config off the UI thread, [`HostsPlugin::sidebar`] draws.

pub mod model;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use boo_plugin::egui;
use boo_plugin::remote::RemoteSessionType;
use boo_plugin::serde_json::json;
use boo_plugin::style::{Icon, Space, Type};
use boo_plugin::{poll, ui, ContentType, Host, Id, Manifest, Plugin, PluginContext, PluginEvent, Poller, Registry};

use model::{SshConfig, SshHost};

pub const ID: &str = "hosts";

/// How often the config files are read again (Swift watched them).
const RELOAD: Duration = Duration::from_secs(3);

pub fn register(registry: &mut Registry) {
    registry.add_plugin(HostsPlugin::default());
}

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn ssh_dir() -> Option<PathBuf> {
    model::home_dir().map(|h| h.join(".ssh"))
}

pub struct HostsPlugin {
    config: Poller<SshConfig>,
    /// Last connection (Unix seconds) per alias, from finished ssh commands.
    recent: HashMap<String, u64>,
    /// The ssh target (alias or host) per tab with an open ssh session.
    live: HashMap<Id, String>,
    filter: String,
}

impl Default for HostsPlugin {
    fn default() -> Self {
        Self { config: Poller::new(RELOAD), recent: HashMap::new(), live: HashMap::new(), filter: String::new() }
    }
}

impl HostsPlugin {
    fn hosts(&self) -> &[SshHost] {
        self.config.value().map_or(&[], |c| c.hosts.as_slice())
    }

    /// Tabs with an open session per alias.
    fn sessions(&self) -> HashMap<String, Vec<Id>> {
        let mut found: HashMap<String, Vec<Id>> = HashMap::new();
        for (tab, target) in &self.live {
            if let Some(alias) = model::alias_for(self.hosts(), target) {
                found.entry(alias.to_string()).or_default().push(*tab);
            }
        }
        for tabs in found.values_mut() {
            tabs.sort_by_key(|t| t.to_string());
        }
        found
    }

    fn poll_config(&mut self, waker: Option<poll::Waker>) {
        let Some(dir) = ssh_dir() else { return };
        let path = dir.join("config");
        self.config.poll(&path.to_string_lossy(), waker, move |key| model::parse_config(&PathBuf::from(key), &dir));
    }
}

/// Opens a new tab (or a split right of the focused pane) connected to `host`.
pub fn connect(host: &mut dyn Host, ssh: &SshHost, split: bool) {
    let command = ssh.command();
    if split {
        host.control("split_pane", json!({ "direction": "right", "command": command }));
    } else {
        let home = model::home_dir().map(|h| h.to_string_lossy().into_owned());
        host.new_tab(home.as_deref(), Some(&command));
    }
}

impl Plugin for HostsPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "Hosts", "server.rack").description("SSH hosts from ~/.ssh/config")
    }

    fn deactivate(&mut self) {
        self.config.reset();
    }

    fn on_event(&mut self, event: &PluginEvent, _cx: &mut PluginContext) {
        match event {
            PluginEvent::RemoteSessionChanged { tab, session } => {
                // Plain ssh only: mosh and containers are not ~/.ssh/config hosts.
                match session.as_ref().filter(|s| matches!(s, RemoteSessionType::Ssh { .. })) {
                    Some(s) => self.live.insert(*tab, s.ssh_connection_target().to_string()),
                    None => self.live.remove(tab),
                };
            }
            PluginEvent::TerminalClosed { tab } => {
                self.live.remove(tab);
            }
            PluginEvent::CommandEnded { command, seconds, .. } => {
                let Some(destination) = model::ssh_destination(command) else { return };
                let Some(alias) = model::alias_for(self.hosts(), &destination) else { return };
                let started = now().saturating_sub(seconds.max(0.0) as u64);
                let entry = self.recent.entry(alias.to_string()).or_insert(0);
                *entry = (*entry).max(started);
            }
            _ => {}
        }
    }

    fn update(&mut self, _cx: &mut PluginContext) {
        self.poll_config(None);
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        self.poll_config(Some(poll::waker(ui.ctx())));
        let theme = cx.theme;

        ui.horizontal(|ui| {
            let edit = ui::tool_button(ui, Icon::Pencil, "Edit ~/.ssh/config");
            ui::search(ui, &mut self.filter, "Filter hosts");
            if edit.clicked() {
                if let Some(dir) = ssh_dir() {
                    cx.host.open_tab(ContentType::Editor, &dir.join("config").to_string_lossy());
                }
            }
        });

        if self.config.loading() {
            ui::empty(ui, theme, "Loading…");
            return;
        }
        if self.hosts().is_empty() {
            ui::empty(ui, theme, "No hosts in ~/.ssh/config");
            return;
        }

        let sessions = self.sessions();
        let groups = model::grouped(self.hosts(), &self.filter, &self.recent);
        if groups.is_empty() {
            ui::empty(ui, theme, "No matching hosts");
            return;
        }
        let show_headers = groups.len() > 1 || groups.iter().any(|g| g.name.is_some());
        let now = now();
        let mut action: Option<(SshHost, Action)> = None;

        for group in &groups {
            if show_headers {
                ui::section(ui, theme, group.name.as_deref().unwrap_or("Other"));
            }
            for host in &group.hosts {
                let open = sessions.get(&host.alias).map_or(0, Vec::len);
                let mut label = host.alias.clone();
                if !host.tags.is_empty() {
                    label.push_str(&format!("  {}", host.tags.join(" · ")));
                }
                let address = host.address();
                if address != host.alias {
                    label.push_str(&format!("  {address}"));
                }
                let mut detail = String::new();
                if open > 1 {
                    detail.push_str(&format!("×{open} "));
                }
                if let Some(at) = self.recent.get(&host.alias) {
                    detail.push_str(&model::compact_age(now.saturating_sub(*at)));
                }
                let (icon, color) =
                    if open > 0 { (Icon::CircleDot, theme.accent) } else { (Icon::Circle, theme.muted) };
                let row = ui::row_colored(ui, theme, icon, color, &label, detail.trim(), false)
                    .on_hover_text("Click: connect in new tab · ⌥-click: connect in split");
                if row.clicked() {
                    let split = ui.input(|i| i.modifiers.alt);
                    action = Some(((*host).clone(), if split { Action::Split } else { Action::Connect }));
                }
                row.context_menu(|ui| {
                    let mut pick = |a: Action| action = Some(((*host).clone(), a));
                    if ui.button("Connect in New Tab").clicked() {
                        pick(Action::Connect);
                    }
                    if ui.button("Connect in Split").clicked() {
                        pick(Action::Split);
                    }
                    if open > 0 && ui.button("Go to Session").clicked() {
                        pick(Action::Jump);
                    }
                    ui.separator();
                    if ui.button("Copy ssh Command").clicked() {
                        pick(Action::Copy);
                    }
                    if ui.button("Edit in Config").clicked() {
                        pick(Action::Edit);
                    }
                });
            }
        }

        if let Some((host, action)) = action {
            match action {
                Action::Connect => connect(cx.host, &host, false),
                Action::Split => connect(cx.host, &host, true),
                Action::Jump => {
                    if let Some(tab) = sessions.get(&host.alias).and_then(|t| t.first()) {
                        // Any window or workspace; a closed tab already left `live`.
                        cx.host.focus_tab(*tab);
                    }
                }
                Action::Copy => cx.host.copy(&host.command()),
                Action::Edit => cx.host.open_file_at(&host.file, host.line),
            }
        }
        ui.add_space(Space::XS);
        ui.label(Type::Caption.rich(format!("{} hosts", self.hosts().len())).color(theme.muted));
    }

    fn sidebar_title(&self, _cx: &PluginContext) -> Option<String> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Connect,
    Split,
    Jump,
    Copy,
    Edit,
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::{RecordingHost, TerminalContext, Theme};

    fn ssh(alias: &str) -> SshHost {
        SshHost { alias: alias.into(), ..Default::default() }
    }

    #[test]
    fn connect_opens_tab_or_split() {
        let mut host = RecordingHost::new();
        connect(&mut host, &ssh("web"), false);
        connect(&mut host, &ssh("db"), true);
        assert!(host.calls[0].starts_with("control new_tab"));
        assert!(host.calls[0].contains("\"command\":\"ssh web\""));
        assert_eq!(host.calls[1], r#"control split_pane {"direction":"right","command":"ssh db"}"#);
    }

    #[test]
    fn manifest_matches_swift() {
        let m = HostsPlugin::default().manifest();
        assert_eq!(m.id, "hosts");
        assert_eq!(m.name, "Hosts");
    }

    #[test]
    fn tracks_sessions_and_closes() {
        let mut plugin = HostsPlugin::default();
        let terminal = TerminalContext::local("/");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        let tab = Id::new();
        plugin.on_event(&PluginEvent::TerminalClosed { tab }, &mut cx);
        plugin.live.insert(tab, "web".into());
        plugin.on_event(&PluginEvent::TerminalClosed { tab }, &mut cx);
        assert!(plugin.live.is_empty());
    }
}
