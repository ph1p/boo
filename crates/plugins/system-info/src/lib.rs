//! System resource usage: CPU, memory, network, disk, battery and uptime
//! tiles in the sidebar, and an opt-in status bar segment.
//!
//! Layers: [`model`] folds raw readings into usage and history and formats
//! them (pure, tested); [`fetch`] reads the counters on poll threads; the
//! plugin draws.

pub mod fetch;
pub mod model;

use std::time::{Duration, Instant};

use boo_plugin::egui::{self, Color32, Sense, Stroke};
use boo_plugin::poll::Waker;
use boo_plugin::style::{Radius, Size, Space, Type};
use boo_plugin::{
    poll, ui, Manifest, Platform, Plugin, PluginContext, Poller, Registry, SettingField, StatusItem, TerminalContext,
    Theme, Tone,
};

use model::{Battery, Level, Stats, StatusParts};

pub const ID: &str = "system-info";
pub const STATUS_CPU: &str = "statusBarCPU";
pub const STATUS_MEMORY: &str = "statusBarMemory";
pub const STATUS_DISK: &str = "statusBarDisk";
pub const STATUS_BATTERY: &str = "statusBarBattery";
/// Swift's status bar segment priority.
const STATUS_ORDER: i32 = 35;

/// The systems this plugin can read figures on.
const SYSTEMS: &[Platform] = &[Platform::os("macos"), Platform::os("linux"), Platform::os("windows")];

const SETTINGS: &[SettingField] = &[
    SettingField::bool(STATUS_CPU, "CPU", false),
    SettingField::bool(STATUS_MEMORY, "Memory", false),
    SettingField::bool(STATUS_DISK, "Disk", false),
    SettingField::bool(STATUS_BATTERY, "Battery", false).with_help("The segment appears once one of these is on."),
];

const BATTERY_INTERVAL: Duration = Duration::from_secs(30);
/// How long after its last frame the panel counts as shown.
const PANEL_GRACE: Duration = Duration::from_secs(3);
/// The network graph's floor, so idle noise stays flat.
const NET_FLOOR: f64 = 16.0 * 1024.0;

pub fn register(registry: &mut Registry) {
    registry.add_plugin(SystemInfoPlugin::default());
}

pub struct SystemInfoPlugin {
    readings: Poller<model::Reading>,
    battery: Poller<Option<Battery>>,
    stats: Stats,
    last_at: Option<f64>,
    panel_shown: Option<Instant>,
}

impl Default for SystemInfoPlugin {
    fn default() -> Self {
        Self {
            readings: Poller::new(Duration::from_secs_f64(model::SAMPLE_INTERVAL)),
            battery: Poller::new(BATTERY_INTERVAL),
            stats: Stats::default(),
            last_at: None,
            panel_shown: None,
        }
    }
}

/// What Settings › Status Bar calls the item of a part.
fn status_name(id: &str) -> &'static str {
    match id {
        "cpu" => "CPU Usage",
        "memory" => "Memory Usage",
        "disk" => "Free Disk Space",
        _ => "Battery",
    }
}

fn status_parts(cx: &PluginContext) -> StatusParts {
    StatusParts {
        cpu: cx.setting_bool(STATUS_CPU, false),
        memory: cx.setting_bool(STATUS_MEMORY, false),
        disk: cx.setting_bool(STATUS_DISK, false),
        battery: cx.setting_bool(STATUS_BATTERY, false),
    }
}

fn level_color(theme: &Theme, level: Level) -> Option<Color32> {
    match level {
        Level::Normal => None,
        Level::Warning => Some(theme.yellow),
        Level::Error => Some(theme.red),
    }
}

/// Commands the tiles run in the terminal on click.
struct TileCommands {
    top: &'static str,
    net: &'static str,
    disk: &'static str,
    uptime: &'static str,
}

const COMMANDS: TileCommands = if cfg!(target_os = "macos") {
    TileCommands {
        top: "top -l 1 -n 10 -stats pid,command,cpu,mem",
        net: "netstat -ib",
        disk: "df -h",
        uptime: "uptime",
    }
} else if cfg!(windows) {
    // Spelled so that PowerShell, cmd.exe and Git Bash all run them.
    TileCommands {
        top: "powershell -NoProfile -Command \"Get-Process | Sort-Object CPU -Descending | Select-Object -First 10 Id, ProcessName, CPU, WorkingSet\"",
        net: "netstat -e",
        disk: "powershell -NoProfile -Command \"Get-PSDrive -PSProvider FileSystem\"",
        uptime: "powershell -NoProfile -Command \"(Get-CimInstance Win32_OperatingSystem).LastBootUpTime\"",
    }
} else {
    TileCommands { top: "top -b -n 1 | head -20", net: "ip -s link", disk: "df -h", uptime: "uptime" }
};

impl SystemInfoPlugin {
    /// Samples while the panel shows or a status part is on.
    fn sample(&mut self, wanted: bool, waker: Option<Waker>) {
        if !wanted {
            return;
        }
        self.readings.poll("sample", waker.clone(), |_| fetch::read());
        self.battery.poll("battery", waker, |_| fetch::battery());
        if let Some(reading) = self.readings.value() {
            if self.last_at != Some(reading.at) {
                self.last_at = Some(reading.at);
                let mut reading = reading.clone();
                reading.battery = self.battery.value().copied().flatten();
                self.stats.ingest(reading);
            }
        }
    }

    fn panel_visible(&self) -> bool {
        self.panel_shown.is_some_and(|t| t.elapsed() < PANEL_GRACE)
    }

    pub fn stats(&self) -> &Stats {
        &self.stats
    }
}

/// A tile's text: title, value, detail, and the command a click runs.
#[derive(Default)]
struct Tile<'a> {
    title: &'a str,
    value: String,
    value_color: Option<Color32>,
    detail: String,
    command: Option<&'a str>,
}

impl<'a> Tile<'a> {
    fn new(title: &'a str, value: impl Into<String>, detail: impl Into<String>) -> Self {
        Self { title, value: value.into(), detail: detail.into(), ..Default::default() }
    }

    fn color(mut self, color: Option<Color32>) -> Self {
        self.value_color = color;
        self
    }

    fn command(mut self, command: &'a str) -> Self {
        self.command = Some(command);
        self
    }
}

/// Draws `tile` on a [`ui::card`] with `chart` under its text. Returns its
/// command when clicked.
fn tile(ui: &mut egui::Ui, theme: &Theme, tile: Tile, chart: impl FnOnce(&mut egui::Ui)) -> Option<String> {
    let Tile { title, value, value_color, detail, command } = tile;
    let origin = ui.cursor().min;
    ui::card(ui, theme, |ui| {
        ui.horizontal(|ui| {
            ui.label(Type::Caption.rich(title).color(theme.text_secondary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !detail.is_empty() {
                    ui.label(Type::Caption.rich(&detail).color(theme.text_secondary));
                }
            });
        });
        if !value.is_empty() {
            ui.label(Type::ControlStrong.rich(&value).color(value_color.unwrap_or(theme.foreground)));
        }
        chart(ui);
    });
    let command = command?;
    let rect = egui::Rect::from_min_max(origin, egui::pos2(ui.max_rect().right(), ui.min_rect().bottom()));
    let response = ui
        .interact(rect, ui.make_persistent_id(("system-info.tile", title)), Sense::click())
        .on_hover_text(format!("Run {command}"));
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked().then(|| command.to_string())
}

/// Line graphs of `series` (values 0-1), oldest left.
fn sparkline(ui: &mut egui::Ui, series: &[(&[f64], Color32)]) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), Size::SPARKLINE), Sense::hover());
    let painter = ui.painter_at(rect);
    let slots = (model::HISTORY_LENGTH - 1) as f32;
    for (values, color) in series {
        if values.len() < 2 {
            continue;
        }
        let start = model::HISTORY_LENGTH - values.len();
        let points: Vec<egui::Pos2> = values
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let x = rect.left() + rect.width() * (start + i) as f32 / slots;
                let y = rect.bottom() - rect.height() * v.clamp(0.0, 1.0) as f32;
                egui::pos2(x, y)
            })
            .collect();
        painter.add(egui::Shape::line(points, Stroke::new(Size::CHART_STROKE, *color)));
    }
}

fn bar(ui: &mut egui::Ui, theme: &Theme, ratio: f64, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), Size::BAR), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, Radius::SM, theme.highlight);
    let mut fill = rect;
    fill.set_width(rect.width() * ratio.clamp(0.0, 1.0) as f32);
    painter.rect_filled(fill, Radius::SM, color);
}

fn draw(ui: &mut egui::Ui, theme: &Theme, s: &Stats) -> Option<String> {
    let mut run = None;
    let level = |usage: f64| level_color(theme, model::usage_level(usage));
    let graph = |usage: f64| level(usage).unwrap_or(theme.accent);
    let cpu: Vec<f64> = s.cpu_history.iter().copied().collect();
    let memory: Vec<f64> = s.memory_history.iter().copied().collect();

    ui.spacing_mut().item_spacing.y = Space::SM;
    // Windows keeps no load average.
    let load = if cfg!(windows) { String::new() } else { format!("Load {:.2}", s.load) };
    let cpu_tile = Tile::new("CPU", model::percent(s.cpu), load).color(level(s.cpu)).command(COMMANDS.top);
    run = run.or(tile(ui, theme, cpu_tile, |ui| sparkline(ui, &[(&cpu, graph(s.cpu))])));
    let memory_tile = Tile::new(
        "Memory",
        format!("{} / {:.0} GB", model::gigabytes(s.memory_used_gb, false), s.memory_total_gb),
        format!("{} used", model::percent(s.memory)),
    )
    .color(level(s.memory));
    run = run.or(tile(ui, theme, memory_tile, |ui| sparkline(ui, &[(&memory, graph(s.memory))])));
    let peak = s.in_history.iter().chain(&s.out_history).copied().fold(NET_FLOOR, f64::max);
    let rx: Vec<f64> = s.in_history.iter().map(|v| v / peak).collect();
    let tx: Vec<f64> = s.out_history.iter().map(|v| v / peak).collect();
    run = run.or(tile(ui, theme, Tile::new("Network", "", "").command(COMMANDS.net), |ui| {
        sparkline(ui, &[(&tx, theme.muted), (&rx, theme.accent)]);
        ui.horizontal(|ui| {
            ui.label(Type::Caption.rich(format!("↓ {}", model::rate_label(s.rate_in))).color(theme.accent));
            ui.label(Type::Caption.rich(format!("↑ {}", model::rate_label(s.rate_out))).color(theme.text_secondary));
        });
    }));
    let disk_tile = Tile::new(
        "Disk",
        format!("{} free", model::gigabytes(s.disk_free_gb, true)),
        format!("{} used", model::percent(s.disk)),
    )
    .color(level(s.disk))
    .command(COMMANDS.disk);
    run = run.or(tile(ui, theme, disk_tile, |ui| bar(ui, theme, s.disk, graph(s.disk))));
    if let Some(battery) = s.battery {
        let color = if battery.charging {
            theme.green
        } else if battery.level < 0.15 {
            theme.red
        } else if battery.level < 0.3 {
            theme.yellow
        } else {
            theme.accent
        };
        let value_color = (!battery.charging && battery.level < 0.3).then_some(color);
        let battery_tile =
            Tile::new("Battery", model::percent(battery.level), battery.state_label()).color(value_color);
        run = run.or(tile(ui, theme, battery_tile, |ui| bar(ui, theme, battery.level, color)));
    }
    let uptime_tile = Tile::new("Uptime", model::uptime_label(s.uptime), "").command(COMMANDS.uptime);
    run.or(tile(ui, theme, uptime_tile, |_| {}))
}

/// Swift colors a status part red or orange by its level.
fn tone(level: Level) -> Tone {
    match level {
        Level::Normal => Tone::Normal,
        Level::Warning => Tone::Warning,
        Level::Error => Tone::Error,
    }
}

impl Plugin for SystemInfoPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, "System", "gauge.with.dots.needle.33percent")
            .description("System resource usage (CPU, memory, disk)")
            .settings(SETTINGS)
            .only_on(SYSTEMS)
    }

    fn is_available(&self, terminal: &TerminalContext) -> bool {
        !terminal.is_remote()
    }

    fn deactivate(&mut self) {
        self.readings.reset();
        self.battery.reset();
        self.stats = Stats::default();
        self.last_at = None;
    }

    fn update(&mut self, cx: &mut PluginContext) {
        let wanted = self.panel_visible() || (!cx.terminal.is_remote() && status_parts(cx).any());
        self.sample(wanted, cx.host.waker());
    }

    /// Pinned title-only header.
    fn sidebar_header(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        ui::Header::new("System").show(ui, cx.theme, |_| {});
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut PluginContext) {
        self.panel_shown = Some(Instant::now());
        self.sample(true, Some(poll::waker(ui.ctx())));
        let theme = cx.theme;
        if self.stats.samples() == 0 {
            ui::EmptyState::loading("Reading system stats…").show(ui, theme);
            return;
        }
        if let Some(command) = draw(ui, theme, &self.stats) {
            cx.host.exec(&command);
        }
    }

    fn sidebar_title(&self, _cx: &PluginContext) -> Option<String> {
        let s = &self.stats;
        Some(format!("System (CPU {}% / Mem {}%)", model::whole_percent(s.cpu), model::whole_percent(s.memory)))
    }

    fn status(&mut self, cx: &mut PluginContext) -> Vec<StatusItem> {
        if cx.terminal.is_remote() || self.stats.samples() == 0 {
            return Vec::new();
        }
        // One item per part, so each warns on its own.
        model::status_parts(&self.stats, status_parts(cx))
            .into_iter()
            .enumerate()
            .map(|(i, (id, text, level))| {
                StatusItem::new(text)
                    .named(id, status_name(id))
                    .tooltip("System")
                    .right()
                    .order(STATUS_ORDER + i as i32)
                    .tone(tone(level))
                    .on_click(format!("{ID}.show"))
            })
            .collect()
    }

    fn commands(&self) -> Vec<boo_plugin::Command> {
        vec![boo_plugin::Command::new(format!("{ID}.show"), "Show System Info")]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        if id != format!("{ID}.show") {
            return false;
        }
        cx.host.show_sidebar_panel(ID);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::serde_json::Value;
    use boo_plugin::RecordingHost;

    #[test]
    fn manifest_matches_swift() {
        let m = SystemInfoPlugin::default().manifest();
        assert_eq!((m.id, m.name, m.icon), (ID, "System", "gauge.with.dots.needle.33percent"));
        let keys: Vec<&str> = m.settings.iter().map(|f| f.key).collect();
        assert_eq!(keys, [STATUS_CPU, STATUS_MEMORY, STATUS_DISK, STATUS_BATTERY]);
        assert!(m.settings.iter().all(|f| f.default_value() == Value::Bool(false)));
    }

    #[test]
    fn status_follows_settings() {
        let mut plugin = SystemInfoPlugin::default();
        plugin.stats.ingest(model::Reading { memory_used: 9, memory_total: 10, ..Default::default() });
        let terminal = TerminalContext::local("/");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(ID, &terminal, &theme, &mut host);
        assert!(plugin.status(&mut cx).is_empty());
        cx.set_setting(STATUS_MEMORY, true);
        let items = plugin.status(&mut cx);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "Mem 90%");
        assert_eq!(items[0].tone, Tone::Error);
        assert_eq!(plugin.sidebar_title(&cx).as_deref(), Some("System (CPU 0% / Mem 90%)"));
        assert!(plugin.run_command("system-info.show", &mut cx));
        assert_eq!(host.calls, vec!["show_sidebar_panel system-info"]);
    }
}
