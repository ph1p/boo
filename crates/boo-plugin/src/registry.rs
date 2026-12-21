//! Every contribution of every feature crate, and the dispatch over them.

use std::collections::{HashMap, HashSet};

use boo_core::content::ContentType;

use crate::content::ContentViewer;
use crate::context::{PluginContext, TerminalContext};
use crate::event::PluginEvent;
use crate::hooks::{Hooks, NativeWindowEvent};
use crate::host::Host;
use crate::plugin::{Command, Manifest, Plugin, StatusItem};
use crate::theme::Theme;
use crate::window::{NativeChrome, NativeFrame, Window};

/// The prefix of the palette commands that open a window.
pub const WINDOW_COMMAND_PREFIX: &str = "window.";

#[derive(Default)]
pub struct Registry {
    plugins: Vec<Box<dyn Plugin>>,
    viewers: Vec<Box<dyn ContentViewer>>,
    windows: Vec<Box<dyn Window>>,
    /// Plugins `activate` was called on and `deactivate` not since.
    active: HashSet<&'static str>,
    /// Windows shown, in open order (the last is on top).
    open: Vec<&'static str>,
    /// Native windows opened again while open: focused on their next frame.
    raise: HashSet<&'static str>,
    /// How native windows are framed on this OS.
    chrome: NativeChrome,
    /// Per native window: the window material the host applied to it.
    materials: HashMap<&'static str, (f32, f32)>,
    /// Island windows `opened` was called on since they last closed.
    islands: HashSet<&'static str>,
    hooks: Hooks,
}

/// The per-frame state every dispatch needs.
pub struct Frame<'a> {
    pub terminal: &'a TerminalContext,
    pub theme: &'a Theme,
    pub host: &'a mut dyn Host,
}

impl Frame<'_> {
    fn cx<'b>(&'b mut self, plugin_id: &'b str) -> PluginContext<'b> {
        PluginContext::new(plugin_id, self.terminal, self.theme, &mut *self.host)
    }
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a plugin; a later one with the same id replaces it.
    pub fn add_plugin(&mut self, plugin: impl Plugin + 'static) {
        let id = plugin.manifest().id;
        self.plugins.retain(|p| p.manifest().id != id);
        self.plugins.push(Box::new(plugin));
    }

    pub fn add_viewer(&mut self, viewer: impl ContentViewer + 'static) {
        let id = viewer.id();
        self.viewers.retain(|v| v.id() != id);
        self.viewers.push(Box::new(viewer));
    }

    pub fn add_window(&mut self, window: impl Window + 'static) {
        let id = window.id();
        self.windows.retain(|w| w.id() != id);
        self.windows.push(Box::new(window));
    }

    /// Every plugin's manifest, sorted by order then name.
    pub fn manifests(&self) -> Vec<Manifest> {
        let mut all: Vec<Manifest> = self.plugins.iter().map(|p| p.manifest()).collect();
        all.sort_by(|a, b| a.order.cmp(&b.order).then(a.name.cmp(b.name)));
        all
    }

    pub fn plugin_mut(&mut self, id: &str) -> Option<&mut (dyn Plugin + 'static)> {
        self.plugins.iter_mut().find(|p| p.manifest().id == id).map(|p| p.as_mut())
    }

    pub fn viewer_ids(&self) -> Vec<&'static str> {
        self.viewers.iter().map(|v| v.id()).collect()
    }

    /// The first viewer that draws `kind`.
    pub fn viewer_for(&mut self, kind: ContentType) -> Option<&mut (dyn ContentViewer + 'static)> {
        self.viewers.iter_mut().find(|v| v.handles(kind)).map(|v| v.as_mut())
    }

    pub fn viewers_mut(&mut self) -> impl Iterator<Item = &mut (dyn ContentViewer + 'static)> {
        self.viewers.iter_mut().map(|v| v.as_mut())
    }

    pub fn window_ids(&self) -> Vec<&'static str> {
        self.windows.iter().map(|w| w.id()).collect()
    }

    /// Activates newly enabled plugins and deactivates disabled ones. Call
    /// it once per frame before the other dispatches.
    pub fn sync_enabled(&mut self, frame: &mut Frame) {
        for plugin in &mut self.plugins {
            let manifest = plugin.manifest();
            let id = manifest.id;
            let enabled = manifest.runs_here() && frame.host.is_plugin_enabled(id);
            if enabled && self.active.insert(id) {
                plugin.activate(&mut frame.cx(id));
            } else if !enabled && self.active.remove(id) {
                plugin.deactivate();
            }
        }
    }

    pub fn is_active(&self, id: &str) -> bool {
        self.active.contains(id)
    }

    /// Calls `update` on every active plugin.
    pub fn update(&mut self, frame: &mut Frame) {
        for plugin in self.plugins.iter_mut().filter(|p| self.active.contains(p.manifest().id)) {
            let id = plugin.manifest().id;
            plugin.update(&mut frame.cx(id));
        }
    }

    /// Sends `event` to every active plugin.
    pub fn broadcast(&mut self, event: &PluginEvent, frame: &mut Frame) {
        for plugin in self.plugins.iter_mut().filter(|p| self.active.contains(p.manifest().id)) {
            let id = plugin.manifest().id;
            plugin.on_event(event, &mut frame.cx(id));
        }
    }

    /// The panels the sidebar shows for this terminal: active plugins with
    /// a sidebar that are available, in tab order.
    pub fn sidebar_panels(&self, terminal: &TerminalContext) -> Vec<Manifest> {
        let mut panels: Vec<Manifest> = self
            .plugins
            .iter()
            .filter(|p| self.active.contains(p.manifest().id) && p.is_available(terminal))
            .map(|p| p.manifest())
            .filter(|m| m.sidebar)
            .collect();
        panels.sort_by(|a, b| a.order.cmp(&b.order).then(a.name.cmp(b.name)));
        panels
    }

    /// Draws plugin `id`'s panel. Returns its title.
    pub fn show_sidebar(&mut self, id: &str, ui: &mut egui::Ui, frame: &mut Frame) -> Option<String> {
        let plugin = self.plugins.iter_mut().find(|p| p.manifest().id == id)?;
        let manifest = plugin.manifest();
        let mut cx = frame.cx(manifest.id);
        let title = plugin.sidebar_title(&cx).unwrap_or_else(|| manifest.name.to_string());
        plugin.sidebar(ui, &mut cx);
        Some(title)
    }

    /// The extra islands ([`crate::Plugin::islands`]) of the plugins in
    /// `panels`, as (full id `plugin/island`, title, icon).
    pub fn plugin_islands(&self, panels: &[Manifest]) -> Vec<(String, String, &'static str)> {
        panels
            .iter()
            .filter_map(|m| self.plugins.iter().find(|p| p.manifest().id == m.id).map(|p| (m, p)))
            .flat_map(|(m, p)| {
                p.islands().into_iter().map(move |spec| {
                    let icon = if spec.icon.is_empty() { m.icon } else { spec.icon };
                    (format!("{}/{}", m.id, spec.id), spec.title, icon)
                })
            })
            .collect()
    }

    /// Draws island `id` (`plugin/island`) of an active plugin. `false`
    /// when no plugin has it.
    pub fn show_plugin_island(&mut self, id: &str, ui: &mut egui::Ui, frame: &mut Frame) -> bool {
        let Some((plugin_id, island)) = id.split_once('/') else { return false };
        let active = &self.active;
        let Some(plugin) = self.plugins.iter_mut().find(|p| p.manifest().id == plugin_id && active.contains(plugin_id))
        else {
            return false;
        };
        let mut cx = frame.cx(plugin.manifest().id);
        plugin.island(island, ui, &mut cx);
        true
    }

    /// Draws plugin `id`'s pinned header; `false` if it is not loaded.
    pub fn show_sidebar_header(&mut self, id: &str, ui: &mut egui::Ui, frame: &mut Frame) -> bool {
        let Some(plugin) = self.plugins.iter_mut().find(|p| p.manifest().id == id) else {
            return false;
        };
        let mut cx = frame.cx(plugin.manifest().id);
        plugin.sidebar_header(ui, &mut cx);
        true
    }

    /// The status items of every active, available plugin, sorted per side.
    pub fn status_items(&mut self, frame: &mut Frame) -> Vec<StatusItem> {
        let mut items = Vec::new();
        for plugin in self.plugins.iter_mut().filter(|p| self.active.contains(p.manifest().id)) {
            if !plugin.is_available(frame.terminal) {
                continue;
            }
            let id = plugin.manifest().id;
            items.extend(plugin.status(&mut frame.cx(id)).into_iter().map(|mut item| {
                item.plugin = id.to_string();
                item
            }));
        }
        items.sort_by_key(|i| i.order);
        items
    }

    /// Draws plugin `id`'s status popover `key`. Returns whether it is
    /// active.
    pub fn show_status_popover(&mut self, id: &str, key: &str, ui: &mut egui::Ui, frame: &mut Frame) -> bool {
        let Some(plugin) = self.plugins.iter_mut().find(|p| p.manifest().id == id) else { return false };
        if !self.active.contains(id) {
            return false;
        }
        plugin.status_popover(key, ui, &mut frame.cx(id));
        true
    }

    /// The commands of active plugins plus one per window, for the palette.
    pub fn commands(&self) -> Vec<Command> {
        let mut all: Vec<Command> =
            self.plugins.iter().filter(|p| self.active.contains(p.manifest().id)).flat_map(|p| p.commands()).collect();
        for window in &self.windows {
            if let Some(title) = window.command_title() {
                let mut command = Command::new(format!("{WINDOW_COMMAND_PREFIX}{}", window.id()), title);
                command.shortcut = window.shortcut().map(str::to_string);
                command.menu = window.menu().map(str::to_string);
                all.push(command);
            }
        }
        all
    }

    /// Runs command `id`: opens a window for `window.<id>`, else asks each
    /// active plugin. Returns whether anything took it.
    pub fn run_command(&mut self, id: &str, frame: &mut Frame) -> bool {
        if let Some(window) = id.strip_prefix(WINDOW_COMMAND_PREFIX) {
            return self.open_window(window, frame);
        }
        for plugin in self.plugins.iter_mut().filter(|p| self.active.contains(p.manifest().id)) {
            let plugin_id = plugin.manifest().id;
            if plugin.run_command(id, &mut frame.cx(plugin_id)) {
                return true;
            }
        }
        for viewer in self.viewers.iter_mut() {
            let viewer_id = viewer.id();
            if viewer.run_command(id, &mut frame.cx(viewer_id)) {
                return true;
            }
        }
        false
    }

    /// [`Registry::open_window`] at `page`, a part of the window it names
    /// itself ([`Window::open_page`]).
    pub fn open_window_at(&mut self, id: &str, page: &str, frame: &mut Frame) -> bool {
        let Some(window) = self.windows.iter_mut().find(|w| w.id() == id) else { return false };
        window.open_page(page);
        self.open_window(id, frame)
    }

    /// Calls `hook` on changes to the host's native windows.
    pub fn on_native_window(&mut self, hook: fn(&NativeWindowEvent)) {
        self.hooks.native_window.push(hook);
    }

    /// Calls `hook` once, before the app quits.
    pub fn on_exit(&mut self, hook: fn()) {
        self.hooks.exit.push(hook);
    }

    /// Hands the hooks the plugins registered to the host, to keep and call.
    pub fn take_hooks(&mut self) -> Hooks {
        std::mem::take(&mut self.hooks)
    }

    /// Shows window `id` on top; `false` when none has that id. An island
    /// window ([`Window::island`]) opens as a tab, or focuses its tab.
    pub fn open_window(&mut self, id: &str, frame: &mut Frame) -> bool {
        let Some(window) = self.windows.iter_mut().find(|w| w.id() == id) else { return false };
        let id = window.id();
        if window.island() && window.native().is_some() {
            window.opened(&mut frame.cx(id));
            self.islands.insert(id);
            frame.host.open_island(id, None);
            return true;
        }
        if !self.open.contains(&id) {
            window.opened(&mut frame.cx(id));
        } else if window.native().is_some() {
            self.raise.insert(id);
        }
        self.open.retain(|o| *o != id);
        self.open.push(id);
        true
    }

    pub fn close_window(&mut self, id: &str) {
        self.open.retain(|o| *o != id);
    }

    pub fn is_window_open(&self, id: &str) -> bool {
        self.open.contains(&id)
    }

    /// The open windows, bottom first.
    pub fn open_windows(&self) -> &[&'static str] {
        &self.open
    }

    /// Sets how native windows ([`Window::native`]) are framed: the host
    /// calls it once with its OS title bar style.
    pub fn set_native_chrome(&mut self, chrome: NativeChrome) {
        self.chrome = chrome;
        chrome.install();
    }

    /// The open native windows, as their ids.
    pub fn open_native_windows(&self) -> Vec<&'static str> {
        self.open
            .iter()
            .copied()
            .filter(|id| self.windows.iter().any(|w| w.id() == *id && w.native().is_some()))
            .collect()
    }

    /// Sets the material the host gave native window `id`: the opacity of
    /// its backdrop and of its islands (1 and 1: opaque).
    pub fn set_native_material(&mut self, id: &'static str, backdrop_alpha: f32, island_alpha: f32) {
        self.materials.insert(id, (backdrop_alpha, island_alpha));
    }

    /// The island windows ([`Window::island`]) as (id, title, icon): panels
    /// a tab can show, beside the plugins' sidebar panels.
    pub fn island_windows(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        self.windows
            .iter()
            .filter(|w| w.island() && w.native().is_some())
            .map(|w| (w.id(), w.title(), w.icon()))
            .collect()
    }

    /// Draws island window `id` into `ui`, which its tab fills. `None`: no
    /// island window has that id; `Some(false)`: it asked to close.
    pub fn show_island(&mut self, id: &str, ui: &mut egui::Ui, frame: &mut Frame) -> Option<bool> {
        let window = self.windows.iter_mut().find(|w| w.id() == id && w.island() && w.native().is_some())?;
        let id = window.id();
        let mut cx = frame.cx(id);
        if self.islands.insert(id) {
            // Shown without `open_window`: restored with the session.
            window.opened(&mut cx);
        }
        // The pane card is the backdrop; no title band, the tab names it.
        let native = NativeFrame { backdrop_alpha: 0.0, ..NativeFrame::default() };
        let mut open = true;
        window.show_native(ui, native, &mut open, &mut cx);
        if !open {
            self.islands.remove(id);
        }
        Some(open)
    }

    /// Draws every open window; closes the ones that set `open` to false.
    /// A native window draws in its own viewport.
    pub fn show_windows(&mut self, ctx: &egui::Context, frame: &mut Frame) {
        let open = self.open.clone();
        for id in open {
            let Some(window) = self.windows.iter_mut().find(|w| w.id() == id) else { continue };
            let mut still_open = true;
            if let Some(spec) = window.native() {
                let raise = self.raise.remove(id);
                let mut native = self.chrome.frame;
                if let Some(&(backdrop, island)) = self.materials.get(id) {
                    native.backdrop_alpha = backdrop;
                    native.island_alpha = island;
                }
                still_open = crate::window::show_native(
                    ctx,
                    window.as_mut(),
                    spec,
                    self.chrome,
                    native,
                    raise,
                    &mut frame.cx(id),
                );
            } else {
                window.show(ctx, &mut still_open, &mut frame.cx(id));
            }
            if !still_open {
                self.open.retain(|o| *o != id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::RecordingHost;
    use crate::plugin::{Platform, StatusSide};

    #[derive(Default)]
    struct Probe {
        id: &'static str,
        events: usize,
        activated: usize,
        deactivated: usize,
    }

    impl Plugin for Probe {
        fn manifest(&self) -> Manifest {
            Manifest::new(self.id, "Probe", "puzzlepiece").order(if self.id == "b" { 1 } else { 2 })
        }
        fn activate(&mut self, _cx: &mut PluginContext) {
            self.activated += 1;
        }
        fn deactivate(&mut self) {
            self.deactivated += 1;
        }
        fn on_event(&mut self, _event: &PluginEvent, cx: &mut PluginContext) {
            self.events += 1;
            cx.set_setting("events", self.events);
        }
        fn status(&mut self, cx: &mut PluginContext) -> Vec<StatusItem> {
            vec![StatusItem::new(format!("{} in {}", self.id, cx.terminal.cwd))]
        }
        fn commands(&self) -> Vec<Command> {
            vec![Command::new(format!("{}.go", self.id), "Go")]
        }
        fn islands(&self) -> Vec<crate::IslandSpec> {
            vec![crate::IslandSpec::new("log", "Log"), crate::IslandSpec::new("branches", "Branches").icon("tree")]
        }
        fn island(&mut self, id: &str, _ui: &mut egui::Ui, cx: &mut PluginContext) {
            cx.set_setting("island", id);
        }
        fn run_command(&mut self, id: &str, cx: &mut PluginContext) -> bool {
            if id != format!("{}.go", self.id) {
                return false;
            }
            cx.host.exec("echo go");
            true
        }
    }

    struct Pane;

    impl Window for Pane {
        fn id(&self) -> &'static str {
            "pane"
        }
        fn title(&self) -> &'static str {
            "Pane"
        }
        fn show(&mut self, _ctx: &egui::Context, open: &mut bool, _cx: &mut PluginContext) {
            *open = false;
        }
    }

    fn registry() -> Registry {
        let mut registry = Registry::new();
        registry.add_plugin(Probe { id: "a", ..Probe::default() });
        registry.add_plugin(Probe { id: "b", ..Probe::default() });
        registry.add_window(Pane);
        registry
    }

    #[test]
    fn enabling_drives_activation_and_dispatch() {
        let mut registry = registry();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        host.disabled.push("a".into());
        let mut frame = Frame { terminal: &terminal, theme: &theme, host: &mut host };
        registry.sync_enabled(&mut frame);
        assert!(!registry.is_active("a"));
        assert!(registry.is_active("b"));

        let event = PluginEvent::FocusChanged { tab: terminal.tab.unwrap() };
        registry.broadcast(&event, &mut frame);
        assert_eq!(frame.host.plugin_setting("b", "events"), Some(1.into()));
        assert_eq!(frame.host.plugin_setting("a", "events"), None);

        let items = registry.status_items(&mut frame);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "b in /tmp");
        assert_eq!(items[0].side, StatusSide::Left);

        frame.host.set_plugin_enabled("a", true);
        frame.host.set_plugin_enabled("b", false);
        registry.sync_enabled(&mut frame);
        assert!(registry.is_active("a"));
        assert!(!registry.is_active("b"));
        assert_eq!(registry.sidebar_panels(&terminal).iter().map(|m| m.id).collect::<Vec<_>>(), ["a"]);
    }

    #[test]
    fn a_plugin_stays_off_where_it_does_not_run() {
        struct Elsewhere;
        impl Plugin for Elsewhere {
            fn manifest(&self) -> Manifest {
                const HERE: &[Platform] = &[Platform::new(std::env::consts::OS, std::env::consts::ARCH)];
                Manifest::new("elsewhere", "Elsewhere", "gear").not_on(HERE)
            }
        }
        let mut registry = registry();
        registry.add_plugin(Elsewhere);
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        assert!(host.is_plugin_enabled("elsewhere"));
        registry.sync_enabled(&mut Frame { terminal: &terminal, theme: &theme, host: &mut host });
        assert!(!registry.is_active("elsewhere"));
        assert!(registry.is_active("a"));
        // Settings still lists it.
        assert!(registry.manifests().iter().any(|m| m.id == "elsewhere"));
    }

    #[test]
    fn manifests_name_systems_and_architectures() {
        let m = Manifest::new("x", "X", "gear");
        assert!(m.runs_on("linux", "x86_64"));
        const MAC: &[Platform] = &[Platform::os("macos")];
        const ARM: &[Platform] = &[Platform::new("windows", "aarch64"), Platform::arch("arm")];
        let mac = m.clone().only_on(MAC);
        assert!(mac.runs_on("macos", "aarch64"));
        assert!(!mac.runs_on("windows", "x86_64"));
        let arm = m.clone().not_on(ARM);
        assert!(!arm.runs_on("windows", "aarch64"));
        assert!(!arm.runs_on("linux", "arm"));
        assert!(arm.runs_on("windows", "x86_64"));
    }

    #[test]
    fn commands_reach_their_plugin_or_window() {
        let mut registry = registry();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut frame = Frame { terminal: &terminal, theme: &theme, host: &mut host };
        registry.sync_enabled(&mut frame);
        let ids: Vec<String> = registry.commands().into_iter().map(|c| c.id).collect();
        assert_eq!(ids, ["a.go", "b.go", "window.pane"]);

        assert!(registry.run_command("b.go", &mut frame));
        assert!(!registry.run_command("nope", &mut frame));
        assert_eq!(frame.host.plugin_setting("b", "events"), None);

        assert!(registry.run_command("window.pane", &mut frame));
        assert!(registry.is_window_open("pane"));
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| registry.show_windows(ui.ctx(), &mut frame));
        output.textures_delta.clear();
        assert!(!registry.is_window_open("pane"), "the window closed itself");
        assert_eq!(host.calls_to("control send_text").len(), 1);
    }

    /// A window in its own viewport: counts its frames, closes on request.
    #[derive(Default)]
    struct Native {
        frames: usize,
        close: bool,
    }

    impl Window for Native {
        fn id(&self) -> &'static str {
            "native"
        }
        fn title(&self) -> &'static str {
            "Native"
        }
        fn native(&self) -> Option<crate::NativeWindow> {
            Some(crate::NativeWindow::new([400.0, 300.0], [200.0, 150.0]))
        }
        fn show_native(&mut self, _ui: &mut egui::Ui, _: crate::NativeFrame, open: &mut bool, _: &mut PluginContext) {
            self.frames += 1;
            if self.close {
                *open = false;
            }
        }
    }

    #[test]
    fn native_windows_draw_in_a_viewport_and_open_once() {
        let mut registry = Registry::new();
        registry.add_window(Native::default());
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut frame = Frame { terminal: &terminal, theme: &theme, host: &mut host };
        assert!(registry.open_window("native", &mut frame));
        registry.open_window("native", &mut frame);
        assert_eq!(registry.open_windows(), ["native"], "opening again focuses, never duplicates");
        assert!(registry.raise.contains("native"));
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |ui| registry.show_windows(ui.ctx(), &mut frame)).textures_delta.clear();
        assert!(registry.raise.is_empty(), "raised once");
        assert!(registry.is_window_open("native"));
    }

    /// A native window that opens as a tab: counts `opened` and its frames.
    #[derive(Default)]
    struct Island {
        counts: std::rc::Rc<std::cell::Cell<(usize, usize)>>,
        close: bool,
    }

    impl Window for Island {
        fn id(&self) -> &'static str {
            "island"
        }
        fn title(&self) -> &'static str {
            "Island"
        }
        fn native(&self) -> Option<crate::NativeWindow> {
            Some(crate::NativeWindow::new([400.0, 300.0], [200.0, 150.0]))
        }
        fn island(&self) -> bool {
            true
        }
        fn opened(&mut self, _cx: &mut PluginContext) {
            let (opened, frames) = self.counts.get();
            self.counts.set((opened + 1, frames));
        }
        fn show_native(
            &mut self,
            _ui: &mut egui::Ui,
            frame: crate::NativeFrame,
            open: &mut bool,
            _: &mut PluginContext,
        ) {
            assert_eq!((frame.title_bar, frame.backdrop_alpha), (0.0, 0.0), "the pane card is the backdrop");
            let (opened, frames) = self.counts.get();
            self.counts.set((opened, frames + 1));
            *open = !self.close;
        }
    }

    #[test]
    fn island_windows_open_as_tabs() {
        let mut registry = Registry::new();
        let island = Island::default();
        let counts = island.counts.clone();
        registry.add_window(island);
        registry.add_window(Native::default());
        assert_eq!(registry.island_windows(), [("island", "Island", "macwindow")]);
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut frame = Frame { terminal: &terminal, theme: &theme, host: &mut host };
        assert!(registry.open_window("island", &mut frame));
        assert!(registry.open_windows().is_empty(), "no OS window");
        let ctx = egui::Context::default();
        let mut shown = None;
        ctx.run_ui(egui::RawInput::default(), |ui| shown = registry.show_island("island", ui, &mut frame))
            .textures_delta
            .clear();
        assert_eq!(shown, Some(true));
        assert_eq!(counts.get(), (1, 1), "opened once, by open_window");
        ctx.run_ui(egui::RawInput::default(), |ui| {
            assert_eq!(registry.show_island("native", ui, &mut frame), None, "not an island");
            assert_eq!(registry.show_island("nothing", ui, &mut frame), None);
        })
        .textures_delta
        .clear();
        assert_eq!(
            host.calls_to("control open_panel"),
            ["control open_panel {\"panel\":\"island\",\"direction\":\"auto\"}"]
        );
    }

    #[test]
    fn restored_islands_open_on_first_show_and_close_their_tab() {
        let mut registry = Registry::new();
        let island = Island { close: true, ..Island::default() };
        let counts = island.counts.clone();
        registry.add_window(island);
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut frame = Frame { terminal: &terminal, theme: &theme, host: &mut host };
        let ctx = egui::Context::default();
        let mut shown = None;
        ctx.run_ui(egui::RawInput::default(), |ui| shown = registry.show_island("island", ui, &mut frame))
            .textures_delta
            .clear();
        assert_eq!(shown, Some(false), "it asked to close");
        ctx.run_ui(egui::RawInput::default(), |ui| shown = registry.show_island("island", ui, &mut frame))
            .textures_delta
            .clear();
        assert_eq!(counts.get(), (2, 2), "shown again after closing: opened again");
    }

    #[test]
    fn sidebar_tabs_follow_order() {
        let mut registry = registry();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        registry.sync_enabled(&mut Frame { terminal: &terminal, theme: &theme, host: &mut host });
        let ids: Vec<&str> = registry.sidebar_panels(&terminal).iter().map(|m| m.id).collect();
        assert_eq!(ids, ["b", "a"]);
    }

    #[test]
    fn plugin_islands_name_their_plugin_and_draw_through_it() {
        let mut registry = registry();
        let terminal = TerminalContext::local("/tmp");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut frame = Frame { terminal: &terminal, theme: &theme, host: &mut host };
        registry.sync_enabled(&mut frame);
        let panels = registry.sidebar_panels(&terminal);
        let islands = registry.plugin_islands(&panels[..1]);
        assert_eq!(
            islands,
            [
                ("b/log".to_string(), "Log".to_string(), "puzzlepiece"),
                ("b/branches".to_string(), "Branches".to_string(), "tree"),
            ]
        );
        let ctx = egui::Context::default();
        let mut drawn = (false, false);
        ctx.run_ui(egui::RawInput::default(), |ui| {
            drawn = (
                registry.show_plugin_island("b/log", ui, &mut frame),
                registry.show_plugin_island("b", ui, &mut frame),
            );
        })
        .textures_delta
        .clear();
        assert_eq!(drawn, (true, false), "only plugin/island ids");
        assert_eq!(host.plugin_setting("b", "island"), Some(serde_json::json!("log")));
    }
}
