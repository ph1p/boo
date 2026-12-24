//! Session recording: a terminal's
//! output saved as an asciicast file (`boo_app::recording`), started and
//! stopped from the Terminal menu, the palette and the status bar item.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use boo_app::recording::{self, Recorder};
use boo_app::BooPaths;
use boo_core::content::ContentType;
use boo_core::settings::RecordingStopAction;
use boo_core::Id;
use boo_plugin::style::{Button, ButtonSize, Radius, Size, Space, Type};
use boo_plugin::{Command, Manifest, MenuItem, Plugin, PluginContext, StatusItem, Tone};
use boo_term::{Session, TapEvent};
use eframe::egui;

use crate::core::GuiCore;

/// How long the "Recording saved" notice stays.
const NOTICE_TIME: Duration = Duration::from_secs(6);

/// The status bar plugin's command prefix: `recording.stop.<tab id>`.
const STOP_PREFIX: &str = "recording.stop.";

/// What the status bar plugin sees and asks for; the app owns the recorders.
#[derive(Default)]
struct Shared {
    /// `(tab, title, started)` of every live recording, oldest first.
    live: Vec<(Id, String, Instant)>,
    /// Tabs whose recording the status menu asked to stop.
    stop: Vec<Id>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared { live: Vec::new(), stop: Vec::new() });

fn shared() -> std::sync::MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}

struct Active {
    tab: Id,
    title: String,
    started: Instant,
    recorder: Recorder,
    session: Arc<Session>,
}

/// A transient notice: "Recording saved" with its actions, or "Marker added".
struct Notice {
    text: String,
    paths: Vec<PathBuf>,
    at: Instant,
}

/// The live recordings of this window.
#[derive(Default)]
pub struct Recordings {
    active: Vec<Active>,
    notice: Option<Notice>,
}

impl Recordings {
    pub fn is_recording(&self, tab: Id) -> bool {
        self.active.iter().any(|a| a.tab == tab)
    }

    pub fn count(&self) -> usize {
        self.active.len()
    }

    /// Starts or stops recording the focused terminal.
    pub fn toggle(&mut self, core: &GuiCore) {
        let Some(tab) = focused_terminal(core) else { return };
        if self.is_recording(tab) {
            self.stop(core, &[tab]);
        } else {
            self.start(core, tab);
        }
    }

    /// Records the front terminal of every pane in the active workspace that
    /// is not recording yet.
    pub fn record_all(&mut self, core: &GuiCore) {
        let tabs: Vec<Id> = core.handler().with_state(|state| {
            let Some(ws) = state.active_workspace() else { return Vec::new() };
            ws.panes()
                .values()
                .filter_map(|pane| pane.active_tab())
                .filter(|tab| tab.content_type() == ContentType::Terminal)
                .map(|tab| tab.id)
                .collect()
        });
        for tab in tabs {
            if !self.is_recording(tab) && !self.start(core, tab) {
                return;
            }
        }
    }

    pub fn stop_all(&mut self, core: &GuiCore) {
        let tabs: Vec<Id> = self.active.iter().map(|a| a.tab).collect();
        self.stop(core, &tabs);
    }

    /// Drops a marker into the focused terminal's recording.
    pub fn add_marker(&mut self, core: &GuiCore) {
        let Some(tab) = focused_terminal(core) else { return };
        if let Some(active) = self.active.iter().find(|a| a.tab == tab) {
            active.recorder.marker("");
            self.notice = Some(Notice { text: "Marker added".into(), paths: Vec::new(), at: Instant::now() });
        }
    }

    /// Opens the recordings folder in the file manager.
    pub fn reveal_folder(core: &GuiCore) {
        let dir = folder(core);
        let _ = std::fs::create_dir_all(&dir);
        let _ = open_in_file_manager(&dir, false);
    }

    /// Starts recording `tab`; false (after telling the user) when the file
    /// could not be created.
    fn start(&mut self, core: &GuiCore, tab: Id) -> bool {
        let Some(session) = core.handler().with_frontend(|_, frontend| frontend.session(tab)) else { return false };
        let (title, cwd) = core
            .handler()
            .with_state(|state| {
                let at = state.locate_tab(tab)?;
                let pane = state.windows[at.window].workspaces[at.workspace].pane(at.pane)?;
                let t = pane.tabs().get(at.tab_index)?;
                Some((t.state.title.clone(), t.state.working_directory.clone()))
            })
            .unwrap_or_else(|| ("terminal".into(), String::new()));
        let title = if title.is_empty() { "terminal".to_string() } else { title };
        let (template, idle, redact) = core
            .read_settings(|s| (s.recording_file_name_template(), s.recording_idle_time_limit(), s.redact_secrets()));
        let (day, time) = recording::local_stamp(recording::now_unix());
        let cwd = (!cwd.is_empty()).then_some(cwd.as_str());
        let name = recording::file_name(&template, &title, cwd, &day, &time);
        let path = recording::unique_path(&folder(core), &name);
        let size = session.size();
        let recorder = match Recorder::start(path, size.cols, size.rows, Some(&title), Some(idle), redact) {
            Ok(recorder) => recorder,
            Err(err) => {
                self.notice = Some(Notice {
                    text: format!("Couldn't start recording: {err}"),
                    paths: Vec::new(),
                    at: Instant::now(),
                });
                return false;
            }
        };
        let sink = recorder.sink();
        session.set_tap(Some(Box::new(move |event: TapEvent<'_>| match event {
            TapEvent::Output(bytes) => sink.output(bytes),
            TapEvent::Resize(size) => sink.resize(size.cols, size.rows),
        })));
        mark(core, tab, true);
        self.active.push(Active { tab, title, started: Instant::now(), recorder, session });
        self.publish();
        true
    }

    /// Stops the recordings of `tabs`, then follows `recordingStopAction`.
    fn stop(&mut self, core: &GuiCore, tabs: &[Id]) {
        let mut paths = Vec::new();
        let mut index = 0;
        while index < self.active.len() {
            if !tabs.contains(&self.active[index].tab) {
                index += 1;
                continue;
            }
            let active = self.active.remove(index);
            // The tap holds the recorder's sender: remove it first so finishing does not wait.
            active.session.set_tap(None);
            mark(core, active.tab, false);
            paths.push(active.recorder.finish());
        }
        self.publish();
        if paths.is_empty() {
            return;
        }
        match core.read_settings(|s| s.recording_stop_action()) {
            RecordingStopAction::Nothing => {}
            RecordingStopAction::Reveal => {
                for path in &paths {
                    let _ = open_in_file_manager(path, true);
                }
            }
            RecordingStopAction::Toast => {
                let text = if paths.len() == 1 {
                    "Recording saved".to_string()
                } else {
                    format!("{} recordings saved", paths.len())
                };
                self.notice = Some(Notice { text, paths, at: Instant::now() });
            }
        }
    }

    /// Once a frame: ends recordings whose tab closed and runs the status
    /// menu's stop requests.
    pub fn sync(&mut self, core: &GuiCore) {
        let requested = std::mem::take(&mut shared().stop);
        if !requested.is_empty() {
            self.stop(core, &requested);
        }
        if self.active.is_empty() {
            return;
        }
        let gone: Vec<Id> = self
            .active
            .iter()
            .filter(|a| core.handler().with_frontend(|_, frontend| frontend.session(a.tab)).is_none())
            .map(|a| a.tab)
            .collect();
        if !gone.is_empty() {
            self.stop(core, &gone);
        }
    }

    fn publish(&self) {
        shared().live = self.active.iter().map(|a| (a.tab, a.title.clone(), a.started)).collect();
    }

    /// Draws the notice above the status bar, bottom right.
    pub fn show(&mut self, ctx: &egui::Context, core: &GuiCore, theme: &boo_plugin::Theme) {
        let Some(notice) = &self.notice else { return };
        let left = NOTICE_TIME.saturating_sub(notice.at.elapsed());
        if left.is_zero() {
            self.notice = None;
            return;
        }
        ctx.request_repaint_after(left);
        let mut close = false;
        egui::Area::new(egui::Id::unique("boo.recording.notice"))
            .anchor(
                egui::Align2::RIGHT_BOTTOM,
                egui::vec2(-Space::LG, -(crate::plugin_host::STATUS_BAR_HEIGHT + Space::LG)),
            )
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(theme.surface)
                    .stroke(egui::Stroke::new(1.0, theme.border))
                    .corner_radius(Radius::CONTROL)
                    .inner_margin(Space::margin_xy(Space::LG, Space::SM))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(Type::Body.rich(&notice.text).color(theme.foreground));
                            if notice.paths.is_empty() {
                                return;
                            }
                            ui.add_space(Space::SM);
                            if notice.paths.len() == 1
                                && ui.add(Button::secondary("Play").size(ButtonSize::Sm)).clicked()
                            {
                                core.open_tab(ContentType::CastPlayer, &notice.paths[0].to_string_lossy());
                                close = true;
                            }
                            if ui.add(Button::secondary("Reveal").size(ButtonSize::Sm)).clicked() {
                                for path in &notice.paths {
                                    let _ = open_in_file_manager(path, true);
                                }
                                close = true;
                            }
                            let copy = if notice.paths.len() == 1 { "Copy Path" } else { "Copy Paths" };
                            if ui.add(Button::secondary(copy).size(ButtonSize::Sm)).clicked() {
                                let text: Vec<String> =
                                    notice.paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
                                ui.ctx().copy_text(text.join("\n"));
                                close = true;
                            }
                        });
                    });
            });
        if close {
            self.notice = None;
        }
    }
}

impl Drop for Recordings {
    /// Quitting while recording still leaves complete files.
    fn drop(&mut self) {
        for active in self.active.drain(..) {
            active.session.set_tap(None);
            active.recorder.finish();
        }
        shared().live.clear();
    }
}

/// The focused tab of the active workspace when it is a terminal.
fn focused_terminal(core: &GuiCore) -> Option<Id> {
    core.handler().with_state(|state| {
        let ws = state.active_workspace()?;
        let tab = ws.pane(ws.active_pane_id())?.active_tab()?;
        (tab.content_type() == ContentType::Terminal).then_some(tab.id)
    })
}

/// Sets the tab's `is_recording` (the tab's red dot).
fn mark(core: &GuiCore, tab: Id, on: bool) {
    core.handler().update(|state, _, _| {
        let Some(at) = state.locate_tab(tab) else { return };
        if let Some(pane) = state.windows[at.window].workspaces[at.workspace].pane_mut(at.pane) {
            pane.set_recording(on, at.tab_index);
        }
    });
}

/// The recording frame: an `error` ring around a pane whose front tab
/// records, unless `highlightRecordingPane` is off.
pub fn paint_frame(painter: &egui::Painter, body: egui::Rect, recording: bool, core: &GuiCore, error: egui::Color32) {
    if recording && core.read_settings(|s| s.highlight_recording_pane()) {
        let stroke = egui::Stroke::new(Size::ACTIVE_RING, error.gamma_multiply(0.8));
        painter.rect_stroke(body, 0.0, stroke, egui::StrokeKind::Inside);
    }
}

/// The `recordingsFolder` setting, or `~/.boo/recordings`.
pub fn folder(core: &GuiCore) -> PathBuf {
    folder_for(&core.read_settings(|s| s.recordings_folder()))
}

/// The recordings folder for a `recordingsFolder` setting value.
fn folder_for(setting: &str) -> PathBuf {
    let paths = BooPaths::from_env().unwrap_or_else(|| BooPaths::new("."));
    recording::folder(setting, paths.home(), paths.recordings_dir())
}

/// Terminal › Open Recording…: the command the menu and the palette run.
pub const OPEN_RECORDING: &str = "recording.open";

/// Asks for a `.cast` file in the open panel, starting in the recordings
/// folder, and plays it in a recording tab.
fn open_recording(host: &mut dyn boo_plugin::Host) {
    let setting = host.app_setting("recordingsFolder").and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
    let pick = boo_plugin::FilePick::file("Open Recording")
        .filter("Terminal recording", &["cast"])
        .directory(folder_for(&setting));
    if let Some(path) = host.pick_path(pick) {
        host.open_tab(ContentType::CastPlayer, &path.to_string_lossy());
    }
}

/// Shows `path` in the file manager: selected when `select`, else opened.
fn open_in_file_manager(path: &Path, select: bool) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let child = if select {
        boo_core::process::command("open").arg("-R").arg(path).spawn()
    } else {
        boo_core::process::command("open").arg(path).spawn()
    };
    #[cfg(target_os = "windows")]
    let child = if select {
        boo_core::process::command("explorer").arg(format!("/select,{}", path.display())).spawn()
    } else {
        boo_core::process::command("explorer").arg(path).spawn()
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let child = {
        let target = if select { path.parent().unwrap_or(path) } else { path };
        boo_core::process::command("xdg-open").arg(target).spawn()
    };
    child.map(|_| ())
}

/// `m:ss` (or `h:mm:ss`) for a running recording.
fn elapsed_label(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The "● N recording" status bar item; its menu stops one or all.
pub struct RecordingStatus;

impl Plugin for RecordingStatus {
    fn manifest(&self) -> Manifest {
        Manifest::new("recording", "Recording", "circle-dot")
            .description("Shows live session recordings in the status bar.")
            .no_sidebar()
    }

    fn status(&mut self, _cx: &mut PluginContext) -> Vec<StatusItem> {
        let shared = shared();
        if shared.live.is_empty() {
            return Vec::new();
        }
        let mut menu = vec![MenuItem::Label("Recordings".into())];
        for (tab, title, started) in &shared.live {
            menu.push(MenuItem::action(
                format!("Stop \u{201c}{title}\u{201d} \u{2014} {}", elapsed_label(started.elapsed())),
                format!("{STOP_PREFIX}{tab}"),
            ));
        }
        if shared.live.len() > 1 {
            menu.push(MenuItem::Separator);
            menu.push(MenuItem::action("Stop All Recordings", "app.stop_all_recordings"));
        }
        menu.push(MenuItem::Separator);
        menu.push(MenuItem::action("Show Recordings Folder", "app.show_recordings_folder"));
        vec![StatusItem::new(format!("\u{25cf} {} recording", shared.live.len()))
            .named("recording", "Recordings")
            .tone(Tone::Error)
            .order(-100)
            .tooltip("Session recordings")
            .menu(menu)]
    }

    fn commands(&self) -> Vec<Command> {
        vec![Command::new(OPEN_RECORDING, "Open Recording\u{2026}").menu("Terminal")]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        if id == OPEN_RECORDING {
            open_recording(cx.host);
            return true;
        }
        let Some(tab) = id.strip_prefix(STOP_PREFIX).and_then(|t| t.parse::<Id>().ok()) else { return false };
        shared().stop.push(tab);
        cx.host.request_repaint();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_labels() {
        assert_eq!(elapsed_label(Duration::from_secs(5)), "0:05");
        assert_eq!(elapsed_label(Duration::from_secs(125)), "2:05");
        assert_eq!(elapsed_label(Duration::from_secs(3725)), "1:02:05");
    }

    #[test]
    fn open_recording_plays_the_picked_cast() {
        let mut host = boo_plugin::RecordingHost::new();
        host.picked = Some(PathBuf::from("/r/demo.cast"));
        open_recording(&mut host);
        assert_eq!(host.calls, vec!["pick_path Open Recording", "open_tab castPlayer /r/demo.cast"]);

        let mut cancelled = boo_plugin::RecordingHost::new();
        open_recording(&mut cancelled);
        assert_eq!(cancelled.calls, vec!["pick_path Open Recording"]);
    }
}
