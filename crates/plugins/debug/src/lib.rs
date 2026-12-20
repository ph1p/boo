//! Debug: logs every plugin event and shows the focused terminal's context,
//! for checking process, folder and remote-session tracking. Also the
//! smallest complete plugin: start a new one from this crate.

use std::collections::VecDeque;
use std::time::SystemTime;

use boo_plugin::egui;
use boo_plugin::menu::ActionMenu;
use boo_plugin::style::{Icon, Size};
use boo_plugin::{
    ui, Command, Manifest, Plugin, PluginContext, PluginEvent, Registry, SettingField, StatusItem, TerminalContext,
};

pub const ID: &str = "debug";
const MAX_ENTRIES: &str = "maxEntries";
const CLEAR: &str = "debug.clear";

const SETTINGS: &[SettingField] = &[SettingField::number(MAX_ENTRIES, "Max log entries", 200.0, 10.0, 5000.0)];

/// Adds the plugin to `registry`.
pub fn register(registry: &mut Registry) {
    registry.add_plugin(DebugPlugin::default());
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Seconds since the Unix epoch.
    pub at: u64,
    pub event: String,
    pub detail: String,
}

#[derive(Default)]
pub struct DebugPlugin {
    entries: VecDeque<Entry>,
    events: u64,
}

impl Entry {
    /// The entry as one log line: time, event and detail.
    pub fn line(&self) -> String {
        format!("{} {} {}", self.at, self.event, self.detail)
    }
}

impl DebugPlugin {
    /// The whole log, oldest first, one entry per line.
    fn log_text(&self) -> String {
        self.entries.iter().map(Entry::line).collect::<Vec<_>>().join("\n")
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter()
    }

    fn log(&mut self, event: &str, detail: String, max: usize) {
        let at = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.entries.push_back(Entry { at, event: event.to_string(), detail });
        while self.entries.len() > max.max(1) {
            self.entries.pop_front();
        }
        self.events += 1;
    }
}

/// One event as a name and a detail line.
pub fn describe(event: &PluginEvent) -> (&'static str, String) {
    let short = |id: &boo_plugin::Id| id.to_string().chars().take(8).collect::<String>();
    match event {
        PluginEvent::CwdChanged { tab, cwd } => ("cwdChanged", format!("tab={} path={cwd}", short(tab))),
        PluginEvent::RemoteSessionChanged { tab, session } => {
            ("remoteSessionChanged", format!("tab={} session={session:?}", short(tab)))
        }
        PluginEvent::ProcessChanged { tab, process } => {
            let name = if process.is_empty() { "(empty)" } else { process };
            ("processChanged", format!("tab={} name={name}", short(tab)))
        }
        PluginEvent::TerminalCreated { tab } => ("terminalCreated", format!("id={}", short(tab))),
        PluginEvent::TerminalClosed { tab } => ("terminalClosed", format!("id={}", short(tab))),
        PluginEvent::FocusChanged { tab } => ("focusChanged", format!("id={}", short(tab))),
        PluginEvent::CommandStarted { tab, command } => ("commandStarted", format!("tab={} {command}", short(tab))),
        PluginEvent::CommandEnded { tab, command, exit_code, seconds, .. } => (
            "commandEnded",
            format!(
                "tab={} {command} exit={} {seconds:.1}s",
                short(tab),
                exit_code.map_or("?".into(), |c| c.to_string())
            ),
        ),
        PluginEvent::WorkspaceChanged { folder } => ("workspaceChanged", format!("folder={folder}")),
        PluginEvent::SettingChanged { plugin, key } => {
            ("settingChanged", format!("{}.{key}", plugin.as_deref().unwrap_or("app")))
        }
        PluginEvent::ThemeChanged => ("themeChanged", String::new()),
    }
}

/// The rows `first..last` of `count` fixed-height rows that intersect the
/// visible band `top..bottom` (relative to the first row).
fn visible_range(top: f32, bottom: f32, row: f32, count: usize) -> (usize, usize) {
    let first = ((top / row).floor().max(0.0) as usize).min(count);
    let last = ((bottom / row).ceil().max(0.0) as usize).clamp(first, count);
    (first, last)
}

fn context_rows(terminal: &TerminalContext) -> Vec<(&'static str, String)> {
    let or_dash = |s: &str| if s.is_empty() { "-".to_string() } else { s.to_string() };
    vec![
        ("tab", terminal.tab.map_or("-".into(), |t| t.to_string())),
        ("cwd", or_dash(&terminal.cwd)),
        ("workspace", or_dash(&terminal.workspace_folder)),
        ("process", or_dash(&terminal.process)),
        ("title", or_dash(&terminal.title)),
        ("remote", terminal.remote.as_ref().map_or("-".into(), |r| format!("{r:?}"))),
        ("last exit", terminal.last_exit_code.map_or("-".into(), |c| c.to_string())),
    ]
}

impl Plugin for DebugPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "Debug", "ladybug")
            .description("Logs all plugin events and shows the live terminal state")
            .order(900)
            .off_by_default()
            .settings(SETTINGS)
    }

    fn on_event(&mut self, event: &PluginEvent, cx: &mut PluginContext) {
        let max = cx.setting_f64(MAX_ENTRIES, 200.0) as usize;
        let (name, detail) = describe(event);
        self.log(name, detail, max);
    }

    /// Pinned header with the copy and clear buttons.
    fn sidebar_header(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        let mut clear = false;
        let mut copy = false;
        let status = format!("{} events", self.entries.len());
        ui::Header::new("Debug").status(Some(&status)).show(ui, cx.theme, |bar| {
            copy = bar.button(Icon::Copy, "Copy the event log").clicked();
            clear = bar.button(Icon::Trash, "Clear the event log").clicked();
        });
        if copy {
            cx.host.copy(&self.log_text());
        }
        if clear {
            self.entries.clear();
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        let theme = cx.theme.clone();
        let menu_owner = egui::Id::unique("debug.entry_menu");
        ui::section(ui, &theme, "CONTEXT");
        ui::rows(ui, |ui| {
            for (key, value) in context_rows(cx.terminal) {
                ui::row(ui, &theme, ui::Lead::None, key, &value, false);
            }
        });
        ui::section(ui, &theme, &format!("EVENTS ({})", self.entries.len()));
        if self.entries.is_empty() {
            ui::empty(ui, &theme, "No events yet");
        }
        let len = self.entries.len();
        // Only the rows inside the clip rect are laid out; the rest is blank space.
        let top = ui.cursor().top();
        let clip = ui.clip_rect();
        let (first, last) = visible_range(clip.top() - top, clip.bottom() - top, Size::ROW_TWO_LINE, len);
        ui::rows(ui, |ui| {
            ui.add_space(first as f32 * Size::ROW_TWO_LINE);
            for i in first..last {
                let entry = &self.entries[len - 1 - i];
                let response = ui::two_line_row(ui, &theme, ui::Lead::None, &entry.event, &entry.detail, false)
                    .on_hover_text(entry.line());
                if response.secondary_clicked() {
                    let mut menu = ActionMenu::new();
                    menu.action("Copy Entry", entry.line());
                    menu.show(ui.ctx(), menu_owner);
                }
            }
            ui.add_space((len - last) as f32 * Size::ROW_TWO_LINE);
        });
        if let Some(line) = ActionMenu::<String>::take(ui.ctx(), menu_owner) {
            cx.host.copy(&line);
        }
    }

    fn status(&mut self, _cx: &mut PluginContext) -> Vec<StatusItem> {
        vec![StatusItem::new(format!("{} {}", Icon::Bug, self.events))
            .named("events", "Plugin Events")
            .tooltip("Plugin events since start")
            .right()
            .order(900)
            .on_click(CLEAR)]
    }

    fn commands(&self) -> Vec<Command> {
        vec![Command::new(CLEAR, "Debug: Clear Event Log")]
    }

    fn run_command(&mut self, id: &str, _cx: &mut PluginContext) -> bool {
        if id != CLEAR {
            return false;
        }
        self.entries.clear();
        self.events = 0;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::{Id, RecordingHost, Theme};

    #[test]
    fn logs_events_up_to_the_limit() {
        let mut plugin = DebugPlugin::default();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::default();
        host.plugin_settings.insert((ID.into(), MAX_ENTRIES.into()), 2.0.into());
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        for _ in 0..3 {
            plugin.on_event(&PluginEvent::TerminalCreated { tab: Id::new() }, &mut cx);
        }
        assert_eq!(plugin.entries().count(), 2);
        assert_eq!(plugin.status(&mut cx)[0].text, format!("{} 3", Icon::Bug));
        assert!(plugin.run_command(CLEAR, &mut cx));
        assert_eq!(plugin.entries().count(), 0);
    }

    #[test]
    fn only_visible_rows_are_drawn() {
        assert_eq!(visible_range(-50.0, 100.0, 40.0, 10), (0, 3));
        assert_eq!(visible_range(85.0, 205.0, 40.0, 10), (2, 6));
        assert_eq!(visible_range(500.0, 700.0, 40.0, 10), (10, 10));
    }

    #[test]
    fn describes_command_ends() {
        let (name, detail) = describe(&PluginEvent::CommandEnded {
            tab: Id::new(),
            command: "make".into(),
            exit_code: Some(2),
            seconds: 1.25,
            cwd: String::new(),
        });
        assert_eq!(name, "commandEnded");
        assert!(detail.ends_with("make exit=2 1.2s") || detail.ends_with("make exit=2 1.3s"), "{detail}");
    }
}
