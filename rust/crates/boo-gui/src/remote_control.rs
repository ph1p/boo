//! Remote Control from the window: the Terminal menu's Start/Stop and Copy URL,
//! the "Remote Control Server Running" alert and the "◉ Remote" status item
//! while the server runs. The server itself is `boo_app::remote_control`,
//! owned by [`crate::core::GuiCore`] behind the `remote_control` command.

use boo_ipc::Message;
use boo_plugin::serde_json::{json, Value};
use boo_plugin::style::{Button, ButtonSize, Space, Type};
use boo_plugin::{Command, Host, Manifest, MenuItem, Plugin, PluginContext, StatusItem, Tone, Window};
use eframe::egui::{self, Key};

use crate::core::REMOTE_CONTROL;

/// Starts the server when it is stopped, stops it otherwise.
pub const TOGGLE: &str = "remote.toggle";
pub const COPY_URL: &str = "remote.copyUrl";
/// The alert that shows the URL after a start.
pub const URL_WINDOW: &str = "remote.url";
const WIDTH: f32 = 360.0;
/// Minutes without an authorized request before the server stops.
const IDLE_MINUTES: u64 = boo_app::remote_control::IDLE_STOP.as_secs() / 60;

/// Whether the server runs, and its URL then.
pub fn status(host: &mut dyn Host) -> Option<String> {
    url_of(&host.control(REMOTE_CONTROL, json!({"action": "status"})))
}

fn url_of(reply: &Message) -> Option<String> {
    let running = reply.get("running").and_then(Value::as_bool).unwrap_or(false);
    running.then(|| reply.get("url").and_then(Value::as_str).unwrap_or_default().to_string())
}

/// The alert's text for `url`.
pub fn warning(url: &str) -> String {
    format!(
        "Open this URL on any device in your network:\n\n{url}\n\nThe link contains a session token \u{2014} anyone \
         with it can control this terminal. The connection is plain HTTP: use it only on a network you trust, since \
         anyone on it can read the token and the terminal contents.\n\nThe server stops after {IDLE_MINUTES} minutes \
         without use."
    )
}

/// Toggles the server: a start opens the URL alert, a stop says so.
fn toggle(cx: &mut PluginContext) {
    let reply = cx.host.control(REMOTE_CONTROL, json!({"action": "toggle"}));
    if let Some(error) = reply.get("error").and_then(Value::as_str) {
        cx.host.toast_kind(&format!("Remote Control: {error}. The port may be in use."), boo_plugin::ToastKind::Error);
        return;
    }
    match url_of(&reply) {
        Some(_) => cx.host.open_window(URL_WINDOW),
        None => cx.host.toast("Remote Control server stopped"),
    }
}

fn copy_url(host: &mut dyn Host) {
    match status(host) {
        Some(url) => {
            host.copy(&url);
            host.toast_kind("Remote Control URL copied", boo_plugin::ToastKind::Success);
        }
        None => host.toast_kind("Remote Control server is not running", boo_plugin::ToastKind::Warning),
    }
}

/// The commands and the status bar item.
pub struct RemoteControlPlugin;

impl Plugin for RemoteControlPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new("remote-control", "Remote Control", "globe")
            .description("Serves this window to a browser on your network.")
            .no_sidebar()
    }

    fn status(&mut self, cx: &mut PluginContext) -> Vec<StatusItem> {
        if status(cx.host).is_none() {
            return Vec::new();
        }
        vec![StatusItem::new("\u{25c9} Remote")
            .tone(Tone::Warning)
            .right()
            .tooltip("Remote Control is reachable on your network \u{2014} click to copy the URL or stop it")
            .menu(vec![
                MenuItem::action("Copy Remote Control URL", COPY_URL),
                MenuItem::action("Stop Remote Control Server", TOGGLE),
            ])]
    }

    fn commands(&self) -> Vec<Command> {
        vec![
            Command::new(TOGGLE, "Start/Stop Remote Control Server").menu("Terminal"),
            Command::new(COPY_URL, "Copy Remote Control URL").menu("Terminal"),
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
        match id {
            TOGGLE => toggle(cx),
            COPY_URL => copy_url(cx.host),
            _ => return false,
        }
        true
    }
}

/// "Remote Control Server Running": the URL, the warning, Copy URL and OK.
#[derive(Default)]
pub struct UrlWindow {
    url: String,
}

impl Window for UrlWindow {
    fn id(&self) -> &'static str {
        URL_WINDOW
    }

    fn title(&self) -> &'static str {
        "Remote Control Server Running"
    }

    fn command_title(&self) -> Option<&'static str> {
        None
    }

    fn opened(&mut self, cx: &mut PluginContext) {
        self.url = status(cx.host).unwrap_or_default();
    }

    fn show(&mut self, ctx: &egui::Context, open: &mut bool, cx: &mut PluginContext) {
        let mut copy = false;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("remote.url")).show(ctx, |ui| {
            ui.set_width(WIDTH);
            ui.label(Type::Title.rich(self.title()));
            ui.add_space(Space::SM);
            ui.label(Type::Body.rich(warning(&self.url)));
            ui.add_space(Space::LG);
            ui.horizontal(|ui| {
                let primary = ui.add(Button::primary("Copy URL").size(ButtonSize::Lg));
                copy = primary.clicked() || ui.input(|i| i.key_pressed(Key::Enter));
                close = ui.add(Button::secondary("OK").size(ButtonSize::Lg)).clicked();
            });
        });
        if copy {
            cx.host.copy(&self.url);
            close = true;
        }
        if close || modal.should_close() {
            *open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::{RecordingHost, TerminalContext, Theme};

    fn running(host: &mut RecordingHost, url: &str) {
        let reply = json!({"ok": true, "running": true, "url": url}).as_object().cloned().unwrap_or_default();
        host.replies.insert(REMOTE_CONTROL.into(), reply);
    }

    #[test]
    fn warning_names_the_url_and_the_idle_stop() {
        let text = warning("http://10.0.0.2:8899/#ab");
        assert!(text.contains("\n\nhttp://10.0.0.2:8899/#ab\n\n"));
        assert!(text.ends_with("The server stops after 30 minutes without use."));
    }

    #[test]
    fn copy_url_copies_only_while_running() {
        let mut host = RecordingHost::new();
        copy_url(&mut host);
        assert!(!host.calls.iter().any(|c| c.starts_with("copy")));
        running(&mut host, "http://h:1/#t");
        copy_url(&mut host);
        assert!(host.calls.contains(&"copy http://h:1/#t".to_string()), "{:?}", host.calls);
    }

    /// Pictures of the Remote Control alert and, with the agents plugin, the
    /// New Agent Task dialog, in Boo Dark and Boo Light:
    /// `BOO_SNAPSHOT_DIR=/some/dir cargo test -p boo-gui --all-features window_snapshots -- --ignored`
    #[test]
    #[ignore = "renders with wgpu; run with --ignored"]
    fn window_snapshots() {
        use crate::chrome::snapshot::{self, Shot};
        let mut windows = vec![(URL_WINDOW, "remote-control-url")];
        if cfg!(feature = "agents") {
            windows.push(("agents.newTask", "agents-new-task"));
        }
        let model = snapshot::model();
        for (id, name) in windows {
            for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
                let mut registry = boo_plugin::Registry::new();
                crate::plugins::register(&mut registry);
                registry.add_window(UrlWindow::default());
                // In a git checkout, so New Agent Task shows its form.
                let mut terminal = TerminalContext::local("/Users/me/dev/boo");
                terminal.git_root = Some("/Users/me/dev/boo".into());
                let mut host = RecordingHost::new();
                running(&mut host, "http://192.168.1.20:8899/#3f9a0c1d2e4b5a6978c0d1e2f3a4b5c6");
                let mut opened = false;
                let shot =
                    Shot { name: &format!("{name}-{suffix}"), theme, size: egui::vec2(560.0, 420.0), pointer: None };
                let path = shot.render(&model, |ui, _cx| {
                    let theme = Theme::of(ui.ctx());
                    let mut frame = boo_plugin::registry::Frame { terminal: &terminal, theme: &theme, host: &mut host };
                    if !std::mem::replace(&mut opened, true) {
                        registry.open_window(id, &mut frame);
                    }
                    registry.show_windows(ui.ctx(), &mut frame);
                });
                eprintln!("{}", path.display());
            }
        }
    }

    #[test]
    fn starting_opens_the_url_alert() {
        let terminal = TerminalContext::local("/");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        running(&mut host, "http://h:1/#t");
        let mut cx = PluginContext::new("remote-control", &terminal, &theme, &mut host);
        assert!(RemoteControlPlugin.run_command(TOGGLE, &mut cx));
        assert!(host.calls.iter().any(|c| c == "open_window remote.url"), "{:?}", host.calls);
        assert!(host.calls.iter().any(|c| c.contains("\"action\":\"toggle\"")), "{:?}", host.calls);
    }
}
