//! Hosts: the SSH hosts of `~/.ssh/config` (and its includes) in a sidebar
//! panel. Click connects in a new tab, ⌥-click in a split; open sessions and
//! recent connections show per host.
//!
//! Layers: [`model`] parses and groups (pure, tested), the [`Poller`] reads
//! the config off the UI thread, [`HostsPlugin::sidebar`] draws.

pub mod model;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use boo_plugin::egui;
use boo_plugin::menu::ActionMenu;
use boo_plugin::remote::RemoteSessionType;
use boo_plugin::serde_json::{json, Map, Value};
use boo_plugin::style::Icon;
use boo_plugin::{
    poll, ui, ContentType, Host, Id, Manifest, Plugin, PluginContext, PluginEvent, Poller, Registry, ToastKind,
};

use model::{SshConfig, SshHost};

pub const ID: &str = "hosts";

/// A control reply (`ok` plus fields).
type Message = Map<String, Value>;

/// How often the config files are read again (Swift watched them).
const RELOAD: Duration = Duration::from_secs(3);

/// How often the tunnel states are asked for (a cheap, lock-free command).
const REMOTE_POLL: Duration = Duration::from_secs(1);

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
    /// Tunnel state per attached alias.
    remote: HashMap<String, RemoteStatus>,
    remote_polled: Option<Instant>,
    /// The open "Attach Boo Server" list.
    picker: Option<Picker>,
    /// The host whose "Uninstall Boo Server" question is open.
    confirm_uninstall: Option<String>,
    /// The host whose Boo Server is being removed; its result becomes a toast.
    uninstalling: Option<String>,
}

impl Default for HostsPlugin {
    fn default() -> Self {
        Self {
            config: Poller::new(RELOAD),
            recent: HashMap::new(),
            live: HashMap::new(),
            filter: String::new(),
            remote: HashMap::new(),
            remote_polled: None,
            picker: None,
            confirm_uninstall: None,
            uninstalling: None,
        }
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

    /// Refreshes the tunnel states (at most once per [`REMOTE_POLL`]) and moves
    /// a waiting attach list on once its tunnel is up.
    fn poll_remote(&mut self, host: &mut dyn Host) {
        if self.remote_polled.is_some_and(|at| at.elapsed() < REMOTE_POLL) {
            return;
        }
        self.remote_polled = Some(Instant::now());
        self.remote = parse_statuses(&host.control("remote_status", json!({})));
        self.poll_uninstall(host);
        let Some(picker) = self.picker.as_mut().filter(|p| matches!(p.state, PickerState::Waiting)) else { return };
        match self.remote.get(&picker.host) {
            Some(RemoteStatus { state: RemoteState::Connected, .. }) => {
                let reply = host.control("remote_list", json!({ "host": picker.host }));
                picker.state = match parse_terminals(&reply) {
                    Ok(list) => PickerState::Ready(list),
                    Err(error) => PickerState::Failed(error),
                };
            }
            Some(RemoteStatus { state: RemoteState::Disconnected, reason }) => {
                picker.state = PickerState::Failed(reason.clone().unwrap_or_else(|| "cannot connect".to_string()));
            }
            Some(RemoteStatus { state: RemoteState::Missing, reason }) => {
                picker.state = PickerState::Missing(reason.clone().unwrap_or_else(|| NOT_INSTALLED.to_string()));
            }
            _ => {}
        }
    }

    /// Turns a finished uninstall into a toast.
    fn poll_uninstall(&mut self, host: &mut dyn Host) {
        let Some(alias) = self.uninstalling.clone() else { return };
        let reply = host.control("remote_uninstalled", json!({ "host": alias }));
        let message = reply.get("message").and_then(Value::as_str).unwrap_or_default();
        match reply.get("state").and_then(Value::as_str) {
            Some("running") => return,
            Some("done") if message.is_empty() => {
                host.toast_kind(&format!("Removed Boo Server from {alias}"), ToastKind::Success);
            }
            Some("done") => host.toast_kind(message, ToastKind::Success),
            Some("failed") => host.toast_kind(&format!("Uninstall failed: {message}"), ToastKind::Error),
            _ => {}
        }
        self.uninstalling = None;
    }

    /// Removes Boo Server from `alias` (after the question was answered).
    fn uninstall(&mut self, host: &mut dyn Host, alias: &str) {
        let reply = host.control("remote_uninstall", json!({ "host": alias }));
        if reply.get("ok").and_then(Value::as_bool) == Some(false) {
            host.toast_kind(&failure(&reply, "cannot uninstall"), ToastKind::Error);
            return;
        }
        if self.picker.as_ref().is_some_and(|p| p.host == alias) {
            self.picker = None;
        }
        self.uninstalling = Some(alias.to_string());
        self.remote_polled = None;
    }

    /// Copies Boo Server to `alias` and connects once it runs.
    fn install(&mut self, host: &mut dyn Host, alias: &str) {
        let reply = host.control("remote_install", json!({ "host": alias }));
        let state = if reply.get("ok").and_then(Value::as_bool) == Some(false) {
            PickerState::Failed(failure(&reply, "cannot install"))
        } else {
            PickerState::Waiting
        };
        self.picker = Some(Picker { host: alias.to_string(), state });
        self.remote_polled = None;
    }

    /// The "Uninstall Boo Server" question, while one is open.
    fn confirm_ui(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        let Some(alias) = self.confirm_uninstall.clone() else { return };
        let title = format!("Uninstall Boo Server from \u{201c}{alias}\u{201d}?");
        let outcome = ui::Dialog::alert("hosts.confirm_uninstall", &title)
            .icon(Icon::Trash)
            .message(&uninstall_detail(&alias))
            .primary("Uninstall")
            .destructive(true)
            .ask(ui.ctx());
        match outcome {
            ui::Outcome::Open => {}
            ui::Outcome::Confirm => {
                self.confirm_uninstall = None;
                self.uninstall(cx.host, &alias);
            }
            _ => self.confirm_uninstall = None,
        }
    }

    /// Starts the tunnel to `alias` and shows its terminals once it is up.
    fn attach(&mut self, host: &mut dyn Host, alias: &str) {
        let reply = host.control("remote_attach", json!({ "host": alias }));
        let state = if reply.get("ok").and_then(Value::as_bool) == Some(false) {
            PickerState::Failed(failure(&reply, "cannot attach"))
        } else {
            PickerState::Waiting
        };
        self.picker = Some(Picker { host: alias.to_string(), state });
        self.remote_polled = None;
    }

    /// The attach list: pick one terminal, open all, or a new one.
    fn picker_ui(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        let theme = cx.theme;
        let Some(picker) = &self.picker else { return };
        let alias = picker.host.clone();
        let mut open: Vec<Option<String>> = Vec::new();
        let mut close = false;
        let mut install = false;
        ui::section(ui, theme, &format!("Boo server on {alias}"));
        match &picker.state {
            PickerState::Waiting => {
                let status = self.remote.get(&alias);
                let text = match status {
                    Some(RemoteStatus { state: RemoteState::Installing, reason: Some(step) }) => format!("{step}…"),
                    _ => "Connecting…".to_string(),
                };
                ui::empty(ui, theme, &text);
                ui.ctx().request_repaint_after(REMOTE_POLL);
            }
            PickerState::Failed(error) => ui::error(ui, theme, error),
            PickerState::Missing(reason) => {
                ui::error(ui, theme, reason);
                install = ui::row(ui, theme, Icon::Download, "Install Boo Server", "", false)
                    .on_hover_text("Copies boo-server to ~/.local/bin on the host")
                    .clicked();
            }
            PickerState::Ready(list) => {
                if list.is_empty() {
                    ui::empty(ui, theme, "No terminals running");
                }
                for terminal in list {
                    let detail = if terminal.alive { "" } else { "exited" };
                    let label = if terminal.cwd.is_empty() { terminal.id.as_str() } else { terminal.cwd.as_str() };
                    if ui::row(ui, theme, Icon::Terminal, label, detail, false).clicked() {
                        open.push(Some(terminal.id.clone()));
                    }
                }
                if list.len() > 1 && ui::row(ui, theme, Icon::Plus, "Open all", "", false).clicked() {
                    open.extend(list.iter().map(|t| Some(t.id.clone())));
                }
                if ui::row(ui, theme, Icon::Plus, "New terminal", "", false).clicked() {
                    open.push(None);
                }
            }
        }
        if ui::row(ui, theme, Icon::X, "Close", "", false).clicked() {
            close = true;
        }
        for terminal in &open {
            open_remote(cx.host, &alias, terminal.as_deref());
        }
        if close || !open.is_empty() {
            self.picker = None;
        } else if install {
            self.install(cx.host, &alias);
        }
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

/// A terminal the remote `boo-server` runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteTerminal {
    pub id: String,
    pub cwd: String,
    pub alive: bool,
}

/// The attach list of one host.
struct Picker {
    host: String,
    state: PickerState,
}

enum PickerState {
    /// The tunnel is coming up.
    Waiting,
    Ready(Vec<RemoteTerminal>),
    Failed(String),
    /// Boo Server is not on the host (or its install failed): offers one.
    Missing(String),
}

/// The reason `remote_status` gives for a host without Boo Server.
const NOT_INSTALLED: &str = "boo-server is not installed on the host";

/// The text of the "Uninstall Boo Server" question.
pub fn uninstall_detail(alias: &str) -> String {
    format!(
        "Stops the Boo terminals running on {alias} and removes ~/.local/bin/boo-server. \
         Tabs attached to them close. Boo offers to install it again on the next connect."
    )
}

fn failure(reply: &Message, fallback: &str) -> String {
    reply.get("error").and_then(Value::as_str).unwrap_or(fallback).to_string()
}

/// The state of a tunnel to a remote `boo-server`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteState {
    Connecting,
    Connected,
    Disconnected,
    /// Boo Server is not on the host; waits for an install.
    Missing,
    /// Boo copies Boo Server to the host.
    Installing,
    /// Boo removes Boo Server from the host.
    Uninstalling,
}

impl RemoteState {
    /// Parses the `status` of a `remote_status` entry; an unknown word counts
    /// as disconnected.
    fn parse(word: &str) -> Self {
        match word {
            "connected" => Self::Connected,
            "connecting" => Self::Connecting,
            "missing" => Self::Missing,
            "installing" => Self::Installing,
            "uninstalling" => Self::Uninstalling,
            _ => Self::Disconnected,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Disconnected => "disconnected",
            Self::Missing => "not installed",
            Self::Installing => "installing",
            Self::Uninstalling => "uninstalling",
        }
    }
}

/// A tunnel's state and, when it dropped, why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteStatus {
    pub state: RemoteState,
    pub reason: Option<String>,
}

/// The tunnel states of a `remote_status` reply.
pub fn parse_statuses(reply: &Message) -> HashMap<String, RemoteStatus> {
    let list = reply.get("hosts").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    list.iter()
        .filter_map(|entry| {
            let host = entry.get("host")?.as_str()?;
            let state = RemoteState::parse(entry.get("status")?.as_str()?);
            let reason = entry.get("reason").and_then(Value::as_str).map(str::to_string);
            Some((host.to_string(), RemoteStatus { state, reason }))
        })
        .collect()
}

/// The terminals of a `remote_list` reply, or its error.
pub fn parse_terminals(reply: &Message) -> Result<Vec<RemoteTerminal>, String> {
    if reply.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err(failure(reply, "cannot list terminals"));
    }
    let list = reply.get("terminals").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    Ok(list
        .iter()
        .filter_map(|entry| {
            Some(RemoteTerminal {
                id: entry.get("id")?.as_str()?.to_string(),
                cwd: entry.get("cwd").and_then(Value::as_str).unwrap_or_default().to_string(),
                alive: entry.get("alive").and_then(Value::as_bool).unwrap_or(true),
            })
        })
        .collect())
}

/// Opens a Boo terminal on `alias`: a fresh shell, or the running `terminal`.
pub fn open_remote(host: &mut dyn Host, alias: &str, terminal: Option<&str>) {
    let mut args = json!({ "host": alias });
    if let (Some(id), Some(map)) = (terminal, args.as_object_mut()) {
        map.insert("terminal_id".into(), json!(id));
    }
    host.control("remote_open", args);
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

    /// Pinned header: title, edit action and the filter field.
    fn sidebar_header(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        let mut edit = false;
        let count = (!self.hosts().is_empty()).then(|| format!("{} hosts", self.hosts().len()));
        ui::Header::new("Hosts").status(count.as_deref()).show(ui, cx.theme, |bar| {
            edit = bar.button(Icon::Pencil, "Edit ~/.ssh/config").clicked();
        });
        if edit {
            if let Some(dir) = ssh_dir() {
                cx.host.open_tab(ContentType::Editor, &dir.join("config").to_string_lossy());
            }
        }
        ui::search(ui, &mut self.filter, "Filter hosts");
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        self.poll_config(Some(poll::waker(ui.ctx())));
        self.poll_remote(cx.host);
        let theme = cx.theme;

        self.picker_ui(ui, cx);
        self.confirm_ui(ui, cx);

        if self.config.loading() {
            ui::EmptyState::loading("Reading ~/.ssh/config…").show(ui, theme);
            return;
        }
        if self.hosts().is_empty() {
            ui::EmptyState::new(Icon::Server, "No SSH hosts")
                .body("Add a Host entry to ~/.ssh/config and it shows here.")
                .show(ui, theme);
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
                let status = self.remote.get(&host.alias);
                let tunnel = status.map(|status| status.state);
                let (icon, color) = match (tunnel, open > 0) {
                    (Some(RemoteState::Connected), _) => (Icon::CircleDot, theme.green),
                    (Some(RemoteState::Connecting | RemoteState::Installing | RemoteState::Uninstalling), _) => {
                        (Icon::CircleDot, theme.yellow)
                    }
                    (Some(RemoteState::Missing), _) => (Icon::CircleDot, theme.muted),
                    (Some(_), _) => (Icon::CircleDot, theme.red),
                    (None, true) => (Icon::CircleDot, theme.accent),
                    (None, false) => (Icon::Circle, theme.muted),
                };
                if let Some(state) = tunnel {
                    detail = format!("boo {} {detail}", state.label());
                }
                let mut hover = "Click: connect in new tab · ⌥-click: connect in split".to_string();
                if let Some(reason) = status.and_then(|s| s.reason.as_deref()) {
                    hover = format!("Boo Server: {reason}\n{hover}");
                }
                let row = ui::row_colored(ui, theme, icon, color, &label, detail.trim(), false).on_hover_text(hover);
                if row.clicked() {
                    let split = ui.input(|i| i.modifiers.alt);
                    action = Some(((*host).clone(), if split { Action::Split } else { Action::Connect }));
                }
                let owner = egui::Id::unique(("hosts.menu", &host.alias));
                if row.secondary_clicked() {
                    let mut menu = ActionMenu::new();
                    menu.action("Connect in New Tab", Action::Connect);
                    menu.action("Connect in Split", Action::Split);
                    if open > 0 {
                        menu.action("Go to Session", Action::Jump);
                    }
                    menu.separator();
                    menu.action("Open Boo Terminal", Action::OpenBoo);
                    menu.action("Attach Boo Server…", Action::AttachBoo);
                    if tunnel.is_some() {
                        menu.action("Detach Boo Server", Action::DetachBoo);
                    }
                    if tunnel == Some(RemoteState::Missing) {
                        menu.action("Install Boo Server", Action::InstallBoo);
                    }
                    menu.action("Uninstall Boo Server…", Action::UninstallBoo);
                    menu.separator();
                    menu.action("Copy ssh Command", Action::Copy);
                    menu.action("Edit in Config", Action::Edit);
                    menu.show(ui.ctx(), owner);
                }
                if let Some(pick) = ActionMenu::<Action>::take(ui.ctx(), owner) {
                    action = Some(((*host).clone(), pick));
                }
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
                Action::OpenBoo => open_remote(cx.host, &host.alias, None),
                Action::AttachBoo => self.attach(cx.host, &host.alias),
                Action::DetachBoo => {
                    cx.host.control("remote_detach", json!({ "host": host.alias }));
                    self.remote.remove(&host.alias);
                }
                Action::InstallBoo => self.install(cx.host, &host.alias),
                Action::UninstallBoo => self.confirm_uninstall = Some(host.alias.clone()),
            }
        }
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
    OpenBoo,
    AttachBoo,
    DetachBoo,
    InstallBoo,
    UninstallBoo,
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

    fn reply(value: Value) -> Message {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn open_remote_sends_host_and_optional_terminal() {
        let mut host = RecordingHost::new();
        open_remote(&mut host, "web", None);
        open_remote(&mut host, "web", Some("t1"));
        assert_eq!(host.calls[0], r#"control remote_open {"host":"web"}"#);
        assert_eq!(host.calls[1], r#"control remote_open {"host":"web","terminal_id":"t1"}"#);
    }

    #[test]
    fn parses_statuses_and_terminals() {
        let statuses = parse_statuses(&reply(
            json!({ "ok": true, "hosts": [{ "host": "a", "status": "connected" }, { "host": "b" }] }),
        ));
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses["a"], RemoteStatus { state: RemoteState::Connected, reason: None });
        let dropped = parse_statuses(&reply(
            json!({ "ok": true, "hosts": [{ "host": "b", "status": "disconnected", "reason": "refused" }] }),
        ));
        assert_eq!(dropped["b"].state, RemoteState::Disconnected);
        assert_eq!(dropped["b"].reason.as_deref(), Some("refused"));
        let list = parse_terminals(&reply(
            json!({ "ok": true, "terminals": [{ "id": "x", "cwd": "/tmp", "alive": false }, { "cwd": "no id" }] }),
        ))
        .unwrap();
        assert_eq!(list, vec![RemoteTerminal { id: "x".into(), cwd: "/tmp".into(), alive: false }]);
        let error = parse_terminals(&reply(json!({ "ok": false, "error": "web is not connected" })));
        assert_eq!(error, Err("web is not connected".to_string()));
    }

    #[test]
    fn attach_waits_for_the_tunnel_then_lists() {
        let mut plugin = HostsPlugin::default();
        let mut host = RecordingHost::new();
        host.replies.insert("remote_attach".into(), reply(json!({ "ok": true, "status": "connecting" })));
        host.replies.insert(
            "remote_status".into(),
            reply(json!({ "ok": true, "hosts": [{ "host": "web", "status": "connected" }] })),
        );
        host.replies.insert(
            "remote_list".into(),
            reply(json!({ "ok": true, "terminals": [{ "id": "t1", "cwd": "/", "alive": true }] })),
        );
        plugin.attach(&mut host, "web");
        assert!(matches!(plugin.picker.as_ref().map(|p| &p.state), Some(PickerState::Waiting)));
        plugin.poll_remote(&mut host);
        assert_eq!(plugin.remote["web"].state, RemoteState::Connected);
        match plugin.picker.as_ref().map(|p| &p.state) {
            Some(PickerState::Ready(list)) => assert_eq!(list.len(), 1),
            _ => panic!("expected the terminal list"),
        }
        // Throttled: a second call within a second asks nothing.
        let calls = host.calls.len();
        plugin.poll_remote(&mut host);
        assert_eq!(host.calls.len(), calls);
    }

    #[test]
    fn failed_attach_shows_the_error() {
        let mut plugin = HostsPlugin::default();
        let mut host = RecordingHost::new();
        host.replies.insert("remote_attach".into(), reply(json!({ "ok": false, "error": "invalid host" })));
        plugin.attach(&mut host, "-bad");
        assert!(
            matches!(plugin.picker.as_ref().map(|p| &p.state), Some(PickerState::Failed(e)) if e == "invalid host")
        );
    }

    #[test]
    fn parses_the_install_states() {
        let statuses = parse_statuses(&reply(json!({ "ok": true, "hosts": [
            { "host": "a", "status": "missing", "reason": "boo-server is not installed on the host" },
            { "host": "b", "status": "installing", "reason": "Copying" },
            { "host": "c", "status": "uninstalling" },
        ] })));
        assert_eq!(statuses["a"].state, RemoteState::Missing);
        assert_eq!(statuses["a"].state.label(), "not installed");
        assert_eq!(statuses["b"].state, RemoteState::Installing);
        assert_eq!(statuses["b"].reason.as_deref(), Some("Copying"));
        assert_eq!(statuses["c"].state, RemoteState::Uninstalling);
    }

    #[test]
    fn a_missing_server_offers_an_install() {
        let mut plugin = HostsPlugin::default();
        let mut host = RecordingHost::new();
        host.replies.insert("remote_attach".into(), reply(json!({ "ok": true })));
        host.replies.insert(
            "remote_status".into(),
            reply(json!({ "ok": true, "hosts": [{ "host": "web", "status": "missing" }] })),
        );
        plugin.attach(&mut host, "web");
        plugin.poll_remote(&mut host);
        assert!(
            matches!(plugin.picker.as_ref().map(|p| &p.state), Some(PickerState::Missing(r)) if r == NOT_INSTALLED)
        );
        plugin.install(&mut host, "web");
        assert!(host.calls.iter().any(|c| c == r#"control remote_install {"host":"web"}"#));
        assert!(matches!(plugin.picker.as_ref().map(|p| &p.state), Some(PickerState::Waiting)));
    }

    #[test]
    fn uninstall_waits_for_its_result() {
        let mut plugin = HostsPlugin::default();
        let mut host = RecordingHost::new();
        host.replies.insert("remote_uninstall".into(), reply(json!({ "ok": true })));
        host.replies.insert("remote_uninstalled".into(), reply(json!({ "ok": true, "state": "running" })));
        plugin.uninstall(&mut host, "web");
        assert_eq!(plugin.uninstalling.as_deref(), Some("web"));
        plugin.poll_uninstall(&mut host);
        assert_eq!(plugin.uninstalling.as_deref(), Some("web"));
        host.replies.insert("remote_uninstalled".into(), reply(json!({ "ok": true, "state": "done" })));
        plugin.poll_uninstall(&mut host);
        assert_eq!(plugin.uninstalling, None);
        assert!(host.calls.iter().any(|c| c == r#"control remote_uninstalled {"host":"web"}"#));
    }

    #[test]
    fn a_refused_uninstall_does_not_wait() {
        let mut plugin = HostsPlugin::default();
        let mut host = RecordingHost::new();
        host.replies.insert("remote_uninstall".into(), reply(json!({ "ok": false, "error": "already running" })));
        plugin.uninstall(&mut host, "web");
        assert_eq!(plugin.uninstalling, None);
    }

    #[test]
    fn the_uninstall_question_names_what_goes() {
        let text = uninstall_detail("web");
        assert!(text.contains("Boo terminals running on web"));
        assert!(text.contains("~/.local/bin/boo-server"));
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
