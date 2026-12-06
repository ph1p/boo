//! Hosts the plugins of `boo-plugin`: turns the core's state into a
//! [`TerminalContext`] and events each frame, implements [`Host`] over the
//! core, and draws the sidebar tab strip, the status bar, content viewers
//! and windows from the [`Registry`].

use std::collections::HashSet;

use boo_core::content::{ContentState, ContentType, PanelInfo};
use boo_core::workspace::Workspace;
use boo_core::Id;
use boo_ipc::Message;
use boo_plugin::icons;
use boo_plugin::registry::Frame;
use boo_plugin::style::{paint_icon, Icon, IconSize, Radius, Space, Type};
use boo_plugin::ui::{text_field, Dialog, Outcome as DialogOutcome};
use boo_plugin::{Command, Host, Manifest, PluginEvent, Registry, StatusItem, TerminalContext, Theme};
use eframe::egui::{self, pos2, vec2, Sense, Stroke};
use serde_json::Value;

use crate::core::GuiCore;
use crate::keymap::effective_spec;
use crate::palette::Palette;

/// Height of the sidebar's plugin tab strip.
pub const STRIP_HEIGHT: f32 = 30.0;
/// The widest a sidebar tab icon cell gets.
const TAB_CELL_WIDTH: f32 = 30.0;
/// The narrowest: an icon with a little room on each side. Below it the
/// tabs that do not fit move into the "…" menu.
const TAB_CELL_MIN: f32 = 24.0;

/// How the sidebar switcher lays its tabs out in the room it has.
#[derive(Clone, Debug, PartialEq)]
struct Switcher {
    /// The indexes of the tabs that get a cell, in order.
    shown: Vec<usize>,
    /// The width of each cell, the "…" one included.
    cell: f32,
    /// The last cell is a "…" that lists the tabs not shown.
    overflow: bool,
}

/// Lays `count` tabs out in `room` points: cells shrink from
/// [`TAB_CELL_WIDTH`] to [`TAB_CELL_MIN`] first; when they still do not fit,
/// the last cell becomes a "…" menu of the rest. The `selected` tab always
/// keeps a cell.
fn switcher(room: f32, count: usize, selected: Option<usize>) -> Switcher {
    let room = room.max(0.0);
    let fits = ((room / TAB_CELL_MIN).floor() as usize).max(1);
    if count <= fits {
        let cell = (room / count.max(1) as f32).min(TAB_CELL_WIDTH);
        return Switcher { shown: (0..count).collect(), cell, overflow: false };
    }
    // One cell goes to the "…"; at least one tab keeps a cell.
    let slots = fits.max(2);
    let mut shown: Vec<usize> = (0..slots - 1).collect();
    if let Some(selected) = selected.filter(|selected| *selected >= slots - 1 && *selected < count) {
        if let Some(last) = shown.last_mut() {
            *last = selected;
        }
    }
    Switcher { shown, cell: (room / slots as f32).min(TAB_CELL_WIDTH), overflow: true }
}

/// Height of the status bar.
pub const STATUS_BAR_HEIGHT: f32 = boo_app::themes::chrome::metrics::STATUS_BAR_HEIGHT;

/// What plugins asked for during a dispatch, run once the registry is free.
#[derive(Debug, Default)]
struct Requests {
    windows: Vec<String>,
    panel: Option<String>,
    commands: Vec<String>,
    /// A control command ran: the app reads the model again.
    refresh: bool,
    /// Toasts asked for this frame.
    toasts: Vec<Toast>,
    /// Tab contents viewers changed this frame.
    contents: Vec<(Id, ContentState)>,
    /// A question a plugin asked; shown until answered.
    confirm: Option<boo_plugin::Confirm>,
    /// App commands (`app.*`) run through the palette or a plugin, for the
    /// app to do; see [`PluginHost::take_app_actions`].
    app_actions: Vec<crate::keys::Action>,
}

/// How long a toast stays up.
const TOAST_TIME: std::time::Duration = std::time::Duration::from_secs(3);
/// How long a toast with a button stays up, so there is time to reach it.
const ACTION_TOAST_TIME: std::time::Duration = std::time::Duration::from_secs(6);

/// A toast: its text, and the app action its button runs.
#[derive(Debug)]
struct Toast {
    text: String,
    action: Option<(String, crate::keys::Action)>,
}

impl Toast {
    fn plain(text: &str) -> Self {
        Self { text: text.to_string(), action: None }
    }

    fn lifetime(&self) -> std::time::Duration {
        if self.action.is_some() {
            ACTION_TOAST_TIME
        } else {
            TOAST_TIME
        }
    }
}

/// [`Host`] over the core for one dispatch.
struct GuiHost<'a> {
    core: &'a GuiCore,
    ctx: &'a egui::Context,
    requests: &'a mut Requests,
    manifests: &'a [Manifest],
    commands: &'a [Command],
    status: &'a [(String, String, bool)],
}

impl Host for GuiHost<'_> {
    fn control(&mut self, cmd: &str, args: Value) -> Message {
        // Answered here: they need the GUI (fonts) or must not store anything.
        match cmd {
            "list_fonts" => {
                let fonts = crate::fonts::system_families().into_iter().map(Value::String).collect();
                let mut reply = Message::new();
                reply.insert("ok".into(), Value::Bool(true));
                reply.insert("fonts".into(), Value::Array(fonts));
                return reply;
            }
            "search_themes" => {
                let query = args.get("query").and_then(Value::as_str).unwrap_or_default();
                let names = boo_app::themes::catalog::Catalog::shared().search(query, 40);
                let mut reply = Message::new();
                reply.insert("ok".into(), Value::Bool(true));
                reply.insert("themes".into(), Value::Array(names.into_iter().map(Value::String).collect()));
                return reply;
            }
            "import_theme" => {
                // A file path, or the name of a bundled Ghostty theme.
                let target = args.get("path").or_else(|| args.get("name")).and_then(Value::as_str).unwrap_or_default();
                let mut reply = Message::new();
                match boo_app::themes::import::import_path_or_name(target) {
                    Ok(theme) => {
                        reply.insert("ok".into(), Value::Bool(true));
                        reply.insert("theme".into(), theme.to_json());
                    }
                    Err(e) => {
                        reply.insert("ok".into(), Value::Bool(false));
                        reply.insert("error".into(), Value::String(e.to_string()));
                    }
                }
                return reply;
            }
            _ => {}
        }
        self.requests.refresh = true;
        self.core.control(cmd, args)
    }

    fn copy(&mut self, text: &str) {
        self.ctx.copy_text(text.to_string());
    }

    fn open_tab(&mut self, kind: ContentType, target: &str) {
        self.requests.refresh = true;
        self.core.open_tab(kind, target);
    }

    fn open_external(&mut self, target: &str) {
        let _ = crate::content_view::open_externally(target);
    }

    fn reveal(&mut self, path: &str) {
        let _ = reveal(path);
    }

    fn open_in_editor(&mut self, path: &str) {
        let editor = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).ok();
        match editor {
            Some(editor) if !editor.trim().is_empty() => {
                let command = format!("{editor} {}", boo_plugin::host::shell_quote(path));
                let folder = std::path::Path::new(path).parent().map(|p| p.to_string_lossy().into_owned());
                self.new_tab(folder.as_deref(), Some(&command));
            }
            _ => self.open_tab(ContentType::Editor, path),
        }
    }

    fn notify(&mut self, title: &str, body: &str) {
        let _ = notify(title, body);
    }

    fn plugin_setting(&self, plugin: &str, key: &str) -> Option<Value> {
        self.core.read_settings(|s| s.plugin_value(plugin, key))
    }

    fn status_items(&self) -> Vec<(String, String, bool)> {
        self.status.to_vec()
    }

    fn set_plugin_setting(&mut self, plugin: &str, key: &str, value: Value) {
        self.core.write_settings(|s| s.set_plugin_setting(plugin, key, value));
    }

    fn app_setting(&self, key: &str) -> Option<Value> {
        self.core.read_settings(|s| s.effective_object(key))
    }

    fn set_app_setting(&mut self, key: &str, value: Value) {
        self.requests.refresh = true;
        self.core.write_settings(|s| s.put(key, value));
    }

    fn plugins(&self) -> Vec<Manifest> {
        self.manifests.to_vec()
    }

    fn is_plugin_enabled(&self, id: &str) -> bool {
        self.core.read_settings(|s| s.is_plugin_enabled(id))
    }

    fn set_plugin_enabled(&mut self, id: &str, enabled: bool) {
        self.core.write_settings(|s| s.set_plugin_enabled(id, enabled));
    }

    fn open_window(&mut self, id: &str) {
        self.requests.windows.push(id.to_string());
    }

    fn show_sidebar_panel(&mut self, id: &str) {
        self.requests.panel = Some(id.to_string());
    }

    fn run_command(&mut self, id: &str) {
        self.requests.commands.push(id.to_string());
        self.ctx.request_repaint();
    }

    fn commands(&self) -> Vec<Command> {
        self.commands.to_vec()
    }

    fn request_repaint(&self) {
        self.ctx.request_repaint();
    }

    fn waker(&self) -> Option<boo_plugin::poll::Waker> {
        Some(boo_plugin::poll::waker(self.ctx))
    }

    fn theme_preview(&self, name: &str) -> Option<boo_plugin::ThemePreview> {
        let (customs, level) = self.core.read_settings(|s| (s.custom_themes(), s.chrome_contrast()));
        let catalog = Some(boo_app::themes::catalog::Catalog::shared());
        Some(crate::visuals::theme_preview(&boo_app::themes::resolve_named(name, &customs, catalog, level)))
    }

    fn toast(&mut self, text: &str) {
        self.requests.toasts.push(Toast::plain(text));
        self.ctx.request_repaint();
    }

    fn open_file_at(&mut self, path: &str, line: usize) {
        self.requests.refresh = true;
        self.core.open_file_at(path, line);
    }

    fn focus_tab(&mut self, tab: Id) -> bool {
        self.requests.refresh = true;
        self.core.focus_tab(tab)
    }

    fn capture(&self, tab: Id) -> Option<boo_plugin::Capture> {
        self.core.capture(tab)
    }

    fn confirm(&mut self, confirm: boo_plugin::Confirm) {
        self.requests.confirm = Some(confirm);
        self.ctx.request_repaint();
    }

    fn pick_path(&mut self, pick: boo_plugin::FilePick) -> Option<std::path::PathBuf> {
        crate::file_dialog::pick(&pick)
    }

    fn quit(&mut self) {
        // The same close request the window's close button sends: the app asks
        // about unsaved editors before it quits.
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn set_content(&mut self, tab: Id, state: ContentState) {
        self.requests.contents.retain(|(id, _)| *id != tab);
        self.requests.contents.push((tab, state));
    }
}

/// What [`PluginHost::draw_sidebar`] left to the app.
pub struct SidebarOutcome {
    /// A built-in panel is selected: draw it into this rect.
    pub builtin: Option<(&'static str, egui::Rect)>,
    /// The model changed: read it again.
    pub refresh: bool,
}

/// The plugins of one window and their per-frame state.
pub struct PluginHost {
    registry: Registry,
    terminal: TerminalContext,
    theme: Theme,
    /// The sidebar panel shown, by plugin id.
    selected: Option<String>,
    requests: Requests,
    /// Fixed once the registry is built.
    manifests: Vec<Manifest>,
    /// The commands of the active plugins, then `app_commands` with their
    /// enabled state applied.
    commands: Vec<Command>,
    /// How many of `commands` come from plugins.
    plugin_commands: usize,
    /// The app commands in `commands` follow `disabled`: out of date until set.
    app_commands_stale: bool,
    /// The sidebar panels as of this frame, each with an "Open … as Island"
    /// command in `commands`.
    panels: Vec<Manifest>,
    /// The panels last given to the core, for `open_panel`.
    published: Vec<PanelInfo>,
    /// The theme `theme` was cloned from.
    applied: Option<std::sync::Arc<crate::visuals::Applied>>,
    /// The plugin status items drawn last frame, for the settings lists.
    status: Vec<(String, String, bool)>,
    /// The tabs of the active workspace last frame.
    tabs: HashSet<Id>,
    command_seq: u64,
    started: bool,
    /// Toasts on screen, with when they appeared.
    toasts: Vec<(Toast, std::time::Instant)>,
    /// App actions that cannot run now (as the menus show them).
    disabled: Vec<crate::keys::Action>,
}

/// The id prefix of the "Open … as Island" command of each panel.
const ISLAND_COMMAND: &str = "boo.island.";

/// Runs `$body` with a [`Frame`] over the host's state; the registry stays
/// borrowable beside it.
macro_rules! with_frame {
    ($self:ident, $core:expr, $ctx:expr, |$registry:ident, $frame:ident| $body:expr) => {{
        let mut host = GuiHost {
            core: $core,
            ctx: $ctx,
            requests: &mut $self.requests,
            manifests: &$self.manifests,
            commands: &$self.commands,
            status: &$self.status,
        };
        #[allow(unused_mut)]
        let mut $frame = Frame { terminal: &$self.terminal, theme: &$self.theme, host: &mut host };
        let $registry = &mut $self.registry;
        $body
    }};
}

impl PluginHost {
    /// App and plugin commands with their enabled state, for the palettes.
    pub fn command_list(&self) -> &[Command] {
        &self.commands
    }

    pub fn new(mut registry: Registry) -> Self {
        registry.set_native_chrome(native_chrome());
        let manifests = registry.manifests();
        Self {
            registry,
            terminal: TerminalContext::default(),
            theme: Theme::default(),
            selected: None,
            requests: Requests::default(),
            manifests,
            commands: Vec::new(),
            plugin_commands: 0,
            app_commands_stale: true,
            panels: Vec::new(),
            published: Vec::new(),
            applied: None,
            status: Vec::new(),
            tabs: HashSet::new(),
            command_seq: 0,
            started: false,
            toasts: Vec::new(),
            disabled: Vec::new(),
        }
    }

    /// The sidebar panel the user picked, if any.
    pub fn selected_panel(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Takes which app actions can run now, for the palette to grey out.
    pub fn set_actions_enabled(&mut self, actions: &[(crate::keys::Action, bool)]) {
        let off = || actions.iter().filter(|(_, on)| !on).map(|(action, _)| action);
        if !off().eq(self.disabled.iter()) {
            self.disabled = off().copied().collect();
            self.app_commands_stale = true;
        }
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub fn terminal(&self) -> &TerminalContext {
        &self.terminal
    }

    /// Follows the model: activates enabled plugins, sends the events since
    /// last frame, runs `update`, then what plugins asked for. Returns
    /// whether the app should read the model again.
    pub fn begin_frame(&mut self, core: &GuiCore, ctx: &egui::Context, ws: &Workspace, _palette: &Palette) -> bool {
        let applied = crate::visuals::current(ctx, core);
        if !self.applied.as_ref().is_some_and(|last| std::sync::Arc::ptr_eq(last, &applied)) {
            self.theme = applied.plugin.clone();
            self.applied = Some(applied);
        }
        let mut events = Vec::new();
        // The usual frame: the same terminal and the same tabs as last frame,
        // found without building either.
        let tab_ids = || ws.panes().values().flat_map(|p| p.tabs().iter().map(|t| t.id));
        let unchanged = self.started
            && ContextView::of(ws).matches(&self.terminal)
            && tab_ids().count() == self.tabs.len()
            && tab_ids().all(|tab| self.tabs.contains(&tab));
        if !unchanged {
            let mut terminal = terminal_context(ws);
            terminal.git_root = if terminal.remote.is_some() {
                None
            } else if terminal.local_cwd == self.terminal.local_cwd && self.started {
                self.terminal.git_root.clone()
            } else {
                git_root(&terminal.local_cwd)
            };
            events = diff(&self.terminal, &terminal);
            let tabs: HashSet<Id> = tab_ids().collect();
            if self.started {
                events.extend(tabs.difference(&self.tabs).map(|&tab| PluginEvent::TerminalCreated { tab }));
                events.extend(self.tabs.difference(&tabs).map(|&tab| PluginEvent::TerminalClosed { tab }));
            }
            self.tabs = tabs;
            self.terminal = terminal;
        }
        for record in core.command_log_since(self.command_seq) {
            self.command_seq = record.seq;
            events.push(match record.end {
                None => PluginEvent::CommandStarted { tab: record.tab, command: record.command },
                Some((exit_code, seconds)) => {
                    let cwd = ws
                        .panes()
                        .values()
                        .find_map(|pane| {
                            pane.index_of(record.tab).map(|i| pane.tabs()[i].state.working_directory.clone())
                        })
                        .unwrap_or_default();
                    PluginEvent::CommandEnded { tab: record.tab, command: record.command, exit_code, seconds, cwd }
                }
            });
        }
        for event in &events {
            if let PluginEvent::TerminalClosed { tab } = event {
                for viewer in self.registry.viewers_mut() {
                    viewer.closed(*tab);
                }
            }
        }
        self.started = true;
        // A plugin's commands can follow its state, so they are asked for
        // each frame; the app commands (the long part) only when `disabled`
        // changed, and the list is replaced only when something differs.
        let plugin_commands = self.registry.commands();
        let panels = self.registry.sidebar_panels(&self.terminal);
        if self.app_commands_stale
            || self.commands[..self.plugin_commands] != plugin_commands[..]
            || panels != self.panels
        {
            let disabled = &self.disabled;
            self.plugin_commands = plugin_commands.len();
            self.commands = plugin_commands;
            self.commands.extend(crate::app_commands::command_table().iter().map(|command| {
                let off = crate::app_commands::action(&command.id).is_some_and(|action| disabled.contains(&action));
                command.clone().enabled(!off)
            }));
            self.commands.extend(
                panels
                    .iter()
                    .map(|m| Command::new(format!("{ISLAND_COMMAND}{}", m.id), format!("Open {} as Island", m.name))),
            );
            self.panels = panels;
            self.app_commands_stale = false;
        }
        // What a tab can show: the sidebar panels and the island windows.
        let info = |id: &str, name: &str, icon: &str| PanelInfo { id: id.into(), name: name.into(), icon: icon.into() };
        let published: Vec<PanelInfo> = (self.panels.iter().map(|m| info(m.id, m.name, m.icon)))
            .chain(self.registry.island_windows().into_iter().map(|(id, title, icon)| info(id, title, icon)))
            .collect();
        if published != self.published {
            core.set_panels(published.clone());
            self.published = published;
        }

        with_frame!(self, core, ctx, |registry, frame| {
            registry.sync_enabled(&mut frame);
            for event in &events {
                registry.broadcast(event, &mut frame);
            }
            registry.update(&mut frame);
        });
        self.run_requests(core, ctx);
        std::mem::take(&mut self.requests.refresh)
    }

    /// Runs the windows, panels and commands plugins asked for. Commands may
    /// ask for more; a few rounds settle any sane chain.
    fn run_requests(&mut self, core: &GuiCore, ctx: &egui::Context) {
        for _ in 0..4 {
            let windows = std::mem::take(&mut self.requests.windows);
            let (app, commands): (Vec<String>, Vec<String>) = std::mem::take(&mut self.requests.commands)
                .into_iter()
                .partition(|id| crate::app_commands::action(id).is_some());
            self.requests.app_actions.extend(app.iter().filter_map(|id| crate::app_commands::action(id)));
            if windows.is_empty() && commands.is_empty() {
                break;
            }
            with_frame!(self, core, ctx, |registry, frame| {
                for id in &windows {
                    registry.open_window(id, &mut frame);
                }
                for id in &commands {
                    registry.run_command(id, &mut frame);
                }
            });
        }
        if let Some(panel) = self.requests.panel.take() {
            self.selected = Some(panel);
        }
        for (tab, state) in std::mem::take(&mut self.requests.contents) {
            core.set_content(tab, state);
        }
    }

    /// The plugins' own commands (no `app.*` ones), for the keymap.
    pub fn plugin_commands(&self) -> &[Command] {
        &self.commands[..self.plugin_commands]
    }

    /// The command bound to `key` with `mods`, if a plugin or window binds it.
    pub fn command_for(
        &self,
        key: egui::Key,
        physical: Option<egui::Key>,
        mods: egui::Modifiers,
        mac: bool,
    ) -> Option<String> {
        let keymap = crate::keymap::current();
        self.commands.iter().find_map(|command| {
            let over = keymap.override_for(&command.id);
            let spec = effective_spec(&command.id, command.shortcut.as_deref(), over)?;
            let shortcut = boo_plugin::Shortcut::parse(spec)?;
            shortcut.matches(key, physical, mods, mac).then(|| command.id.clone())
        })
    }

    /// Runs command `id` (palette, status bar, shortcuts). Returns whether
    /// anything took it and whether the model should be read again.
    pub fn run_command(&mut self, id: &str, core: &GuiCore, ctx: &egui::Context) -> (bool, bool) {
        if crate::rule_effects::run_command(id, core) {
            return (true, false);
        }
        if let Some(panel) = id.strip_prefix(ISLAND_COMMAND) {
            self.open_island(core, panel);
            return (true, std::mem::take(&mut self.requests.refresh));
        }
        if let Some(action) = crate::app_commands::action(id) {
            self.requests.app_actions.push(action);
            return (true, false);
        }
        let ran = with_frame!(self, core, ctx, |registry, frame| registry.run_command(id, &mut frame));
        self.run_requests(core, ctx);
        (ran, std::mem::take(&mut self.requests.refresh))
    }

    /// Shows `text` in a toast, like a plugin's.
    pub fn toast(&mut self, text: &str) {
        self.requests.toasts.push(Toast::plain(text));
    }

    /// Shows `text` in a toast with a button `label` that runs the app
    /// action `action`, as Undo after a close.
    pub fn toast_with_action(&mut self, text: &str, label: &str, action: crate::keys::Action) {
        self.requests.toasts.push(Toast { text: text.to_string(), action: Some((label.to_string(), action)) });
    }

    /// Opens `confirm` unless a dialog is open already; then its title shows
    /// as a toast instead.
    pub fn ask(&mut self, confirm: boo_plugin::Confirm) {
        if self.requests.confirm.is_some() {
            self.toast(&confirm.title);
        } else {
            self.requests.confirm = Some(confirm);
        }
    }

    /// The app actions commands asked for since the last call, in order.
    pub fn take_app_actions(&mut self) -> Vec<crate::keys::Action> {
        std::mem::take(&mut self.requests.app_actions)
    }

    /// Opens window `id`.
    pub fn open_window(&mut self, id: &str, core: &GuiCore, ctx: &egui::Context) {
        with_frame!(self, core, ctx, |registry, frame| registry.open_window(id, &mut frame));
    }

    /// Whether any window is open: keys go to it, not the terminal.
    pub fn has_open_window(&self) -> bool {
        !self.registry.open_windows().is_empty()
    }

    /// The sidebar panels for this frame.
    /// The sidebar panels, as of this frame.
    pub fn panels(&self) -> &[Manifest] {
        &self.panels
    }

    /// Selects the sidebar panel `id`.
    pub fn select_panel(&mut self, id: &str) {
        self.selected = Some(id.to_string());
    }

    /// Draws the sidebar into `rect`: a tab strip of the panels' icons, then
    /// the selected panel. `builtin` lists the host's own panels (id, name,
    /// icon); when one of them is selected the host draws it into the body
    /// rect returned.
    pub fn draw_sidebar(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        core: &GuiCore,
        builtin: &[(&'static str, &'static str, &'static str)],
    ) -> SidebarOutcome {
        let ctx = ui.ctx().clone();
        let mut tabs: Vec<(String, String, Icon)> =
            builtin.iter().map(|(id, name, icon)| (id.to_string(), name.to_string(), icons::icon(icon))).collect();
        tabs.extend(self.panels.iter().map(|m| (m.id.to_string(), m.name.to_string(), icons::icon(m.icon))));
        let saved = core.read_settings(|s| s.sidebar_tab_order());
        crate::chrome::sidebar_strip::sort_by_saved(&mut tabs, |t| t.0.as_str(), &saved);
        // Nothing picked yet: the first panel that is not the agents list
        // (an agent starting must not take the sidebar over).
        let selected = match &self.selected {
            Some(id) if tabs.iter().any(|t| &t.0 == id) => id.clone(),
            _ => tabs
                .iter()
                .find(|t| t.0 != crate::chrome::sidebar::AGENTS_PANEL)
                .or(tabs.first())
                .map(|t| t.0.clone())
                .unwrap_or_default(),
        };

        // The panel switcher always sits at the bottom of the sidebar.
        let strip = egui::Rect::from_min_max(pos2(rect.left(), rect.bottom() - STRIP_HEIGHT), rect.max);
        let painter = ui.painter().clone();
        painter.hline(strip.x_range(), strip.top() + 0.5, Stroke::new(1.0, self.theme.border));
        let layout =
            switcher(strip.width() - 2.0 * Space::XS, tabs.len(), tabs.iter().position(|(id, _, _)| *id == selected));
        let cell_at = |slot: usize| {
            egui::Rect::from_min_size(
                pos2(strip.left() + Space::XS + slot as f32 * layout.cell, strip.top()),
                vec2(layout.cell, STRIP_HEIGHT),
            )
        };
        let mut drawn: Vec<(usize, egui::Rect)> = Vec::new();
        for (slot, &index) in layout.shown.iter().enumerate() {
            let (id, name, icon) = &tabs[index];
            let r = cell_at(slot);
            let response = ui
                .interact(r, egui::Id::unique(("sidebar-tab", id)), Sense::click())
                .on_hover_text(Type::Body.rich(name));
            crate::chrome::sidebar_strip::drag().arm(&response, id.clone());
            crate::chrome::sidebar_strip::context_menu(&ctx, &response, id, name);
            drawn.push((index, r));
            let active = *id == selected;
            if active || response.hovered() {
                painter.rect_filled(r.shrink(Space::XS), Radius::CONTROL, self.theme.highlight);
            }
            let color = if active { self.theme.foreground } else { self.theme.muted };
            paint_icon(&painter, r.center(), *icon, IconSize::STANDARD, color);
            if response.clicked() && crate::chrome::sidebar_strip::drag().dragged(&ctx).is_none() {
                self.selected = Some(id.clone());
            }
        }
        let order: Vec<String> = tabs.iter().map(|t| t.0.clone()).collect();
        crate::chrome::sidebar_strip::finish(&ctx, core, strip, &order, &drawn, self.theme.accent, |p, r, id| {
            if let Some((_, _, icon)) = tabs.iter().find(|t| t.0 == id) {
                paint_icon(p, r.center(), *icon, IconSize::STANDARD, self.theme.foreground);
            }
        });
        if let Some(id) = crate::chrome::sidebar_strip::take_choice(&ctx, core) {
            self.open_island(core, &id);
        }
        // The tabs without a cell, in a native menu behind "…".
        let more = egui::Id::unique("boo.sidebar.more");
        if layout.overflow {
            let r = cell_at(layout.shown.len());
            let response = ui.interact(r, more, Sense::click()).on_hover_text(Type::Body.rich("More Panels"));
            if response.hovered() {
                painter.rect_filled(r.shrink(Space::XS), Radius::CONTROL, self.theme.highlight);
            }
            let color = if response.hovered() { self.theme.foreground } else { self.theme.muted };
            paint_icon(&painter, r.center(), Icon::Ellipsis, IconSize::STANDARD, color);
            if response.clicked() {
                let mut menu = boo_plugin::menu::ActionMenu::new();
                for (index, (id, name, icon)) in tabs.iter().enumerate() {
                    if !layout.shown.contains(&index) {
                        menu.add(boo_plugin::menu::MenuItem::new("", name.clone()).icon(*icon), id.clone());
                    }
                }
                menu.show_for(&ctx, more, &response);
            }
        }
        if let Some(id) = boo_plugin::menu::ActionMenu::<String>::take(&ctx, more) {
            self.selected = Some(id);
        }

        let body = egui::Rect::from_min_max(rect.min, pos2(rect.right(), strip.top()));
        if let Some((id, _, _)) = builtin.iter().find(|(id, _, _)| *id == selected) {
            return SidebarOutcome { builtin: Some((id, body)), refresh: false };
        }
        let refresh = self.draw_panel(ui, body, core, &selected, None);
        SidebarOutcome { builtin: None, refresh }
    }

    /// Draws the plugin panel `panel` in `body`: its pinned header, then its
    /// body scrolling under it. The sidebar and panel tabs ("islands") share
    /// it; `salt` keeps two copies of one panel apart (none for the sidebar).
    /// True when the panel asked for a refresh.
    pub fn draw_panel(
        &mut self,
        ui: &mut egui::Ui,
        body: egui::Rect,
        core: &GuiCore,
        panel: &str,
        salt: Option<Id>,
    ) -> bool {
        let ctx = ui.ctx().clone();
        let clip = body.intersect(ui.clip_rect());
        // An island window fills the card; closing it closes its tab.
        let mut window = ui.new_child(egui::UiBuilder::new().max_rect(body).id_salt(("island", &panel, salt)));
        window.set_clip_rect(clip);
        if let Some(open) =
            with_frame!(self, core, &ctx, |registry, frame| registry.show_island(panel, &mut window, &mut frame))
        {
            if let (false, Some(tab)) = (open, salt) {
                core.close_tab(tab);
                self.requests.refresh = true;
            }
            self.run_requests(core, &ctx);
            return std::mem::take(&mut self.requests.refresh);
        }
        // The header sits a small step below the card edge, so its title does
        // not crowd the top.
        let inner =
            egui::Rect::from_min_max(body.min + vec2(Space::MD, Space::SM), body.max - vec2(Space::MD, Space::SM));
        // The pinned top (header, toolbars) stays; the body scrolls under it.
        let mut head = ui.new_child(egui::UiBuilder::new().max_rect(inner).id_salt(("panel-head", &panel, salt)));
        head.set_clip_rect(clip);
        with_frame!(self, core, &ctx, |registry, frame| registry.show_sidebar_header(panel, &mut head, &mut frame));
        let drawn = head.min_rect();
        let top = if drawn.is_positive() { drawn.bottom().min(inner.bottom()) } else { inner.top() };
        let scroll_rect = egui::Rect::from_min_max(pos2(inner.left(), top), inner.max);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(scroll_rect).id_salt(("panel", &panel, salt)));
        child.set_clip_rect(egui::Rect::from_min_max(pos2(clip.left(), top), clip.max).intersect(clip));
        let scrolled = egui::ScrollArea::vertical()
            .id_salt(("panel-scroll", &panel, salt))
            .auto_shrink([false, false])
            .show(&mut child, |ui| {
                with_frame!(self, core, &ctx, |registry, frame| registry.show_sidebar(panel, ui, &mut frame));
            })
            .state
            .clamped_offset()
            .y
            > 0.0;
        // A hairline under the pinned top once content slides under it.
        if scrolled && drawn.is_positive() {
            ui.painter().hline(body.x_range(), top - 0.5, Stroke::new(1.0, self.theme.border));
        }
        self.run_requests(core, &ctx);
        std::mem::take(&mut self.requests.refresh)
    }

    /// Shows the panel `id` as a tab of its own in a new split beside the
    /// focused pane (or focuses the one that already shows it).
    pub fn open_island(&mut self, core: &GuiCore, id: &str) {
        core.control("open_panel", serde_json::json!({ "panel": id, "direction": "auto" }));
        self.requests.refresh = true;
    }

    /// Remembers the items on the bar, for [`Host::status_items`].
    pub fn set_status_items(&mut self, items: Vec<(String, String, bool)>) {
        self.status = items;
    }

    /// The plugins' status items for this frame, sorted per side.
    pub fn status_items(&mut self, core: &GuiCore, ctx: &egui::Context) -> Vec<StatusItem> {
        with_frame!(self, core, ctx, |registry, frame| registry.status_items(&mut frame))
    }

    /// Draws `plugin`'s status popover `key` into `ui`. Returns whether the
    /// model should be read again.
    pub fn status_popover(&mut self, plugin: &str, key: &str, ui: &mut egui::Ui, core: &GuiCore) -> bool {
        let ctx = ui.ctx().clone();
        with_frame!(self, core, &ctx, |registry, frame| registry.show_status_popover(plugin, key, ui, &mut frame));
        self.run_requests(core, &ctx);
        std::mem::take(&mut self.requests.refresh)
    }

    /// Runs a status item's `command`. Returns whether the model should be
    /// read again.
    pub fn run_status_command(&mut self, command: &str, core: &GuiCore, ctx: &egui::Context) -> bool {
        let refresh = self.run_command(command, core, ctx).1;
        refresh | std::mem::take(&mut self.requests.refresh)
    }

    /// Whether a plugin asked for the model to be read again since the
    /// last call.
    /// Sets up a host for a snapshot: `terminal` as the focused terminal,
    /// `theme` as the plugins' theme, and the enabled plugins activated.
    #[cfg(test)]
    pub(crate) fn prime(&mut self, terminal: TerminalContext, theme: Theme, core: &GuiCore, ctx: &egui::Context) {
        self.terminal = terminal;
        self.theme = theme;
        self.started = true;
        with_frame!(self, core, ctx, |registry, frame| registry.sync_enabled(&mut frame));
    }

    pub fn take_refresh(&mut self) -> bool {
        std::mem::take(&mut self.requests.refresh)
    }

    /// Whether a registered viewer draws `kind`.
    pub fn has_viewer(&mut self, kind: ContentType) -> bool {
        self.registry.viewer_for(kind).is_some()
    }

    /// Draws tab `tab`'s content with its viewer. Returns whether one drew it.
    pub fn show_content(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        tab: Id,
        state: &ContentState,
        core: &GuiCore,
    ) -> bool {
        let ctx = ui.ctx().clone();
        let kind = state.content_type();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(("viewer", tab.to_string())));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        let drawn = with_frame!(self, core, &ctx, |registry, frame| {
            let Some(viewer) = registry.viewer_for(kind) else { return false };
            let terminal = frame.terminal;
            let theme = frame.theme;
            let mut cx = boo_plugin::PluginContext::new(viewer.id(), terminal, theme, &mut *frame.host);
            viewer.show(&mut child, tab, state, &mut cx);
            true
        });
        self.run_requests(core, &ctx);
        drawn
    }

    /// Whether the viewer of tab `tab` (of type `kind`) holds unsaved changes.
    pub fn is_dirty(&mut self, kind: ContentType, tab: Id) -> bool {
        self.registry.viewer_for(kind).is_some_and(|v| v.is_dirty(tab))
    }

    /// Gives every open native window (Settings) the window material: adds
    /// or removes its system blur, and tells it how much of its backdrop and
    /// islands to let through. `window` finds a viewport's OS window.
    pub fn sync_native_materials<W>(
        &mut self,
        ctx: &egui::Context,
        wanted: crate::native::vibrancy::Material,
        window: impl Fn(egui::ViewportId) -> Option<W>,
    ) where
        W: raw_window_handle::HasWindowHandle,
    {
        use crate::native::vibrancy::{self, Material};
        for id in self.registry.open_native_windows() {
            let viewport = boo_plugin::window::viewport_id(id);
            let material = match window(viewport) {
                Some(os) => {
                    // The traffic lights center in the taller title band.
                    let band = crate::native::window::NATIVE_TITLE_BAR_HEIGHT;
                    let header = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(band, band));
                    crate::native::window::set_header(ctx, viewport, header);
                    crate::native::window::hold_still(ctx, viewport, &os);
                    vibrancy::sync_viewport(ctx, viewport, &os, wanted)
                }
                None => Material::OPAQUE,
            };
            self.registry.set_native_material(id, material.backdrop_alpha(), material.island_alpha());
        }
    }

    /// Draws the open windows. Returns whether the model should be read again.
    pub fn show_windows(&mut self, ctx: &egui::Context, core: &GuiCore) -> bool {
        with_frame!(self, core, ctx, |registry, frame| registry.show_windows(ctx, &mut frame));
        self.run_requests(core, ctx);
        self.show_toasts(ctx);
        if let Some(command) = self.show_confirm(ctx) {
            self.run_command(&command, core, ctx);
        }
        std::mem::take(&mut self.requests.refresh)
    }

    /// Draws the plugins' toasts stacked at the bottom right, newest last.
    /// Draws the open confirm dialog; returns the command to run on yes.
    fn show_confirm(&mut self, ctx: &egui::Context) -> Option<String> {
        let confirm = self.requests.confirm.as_mut()?;
        let (title, message, action) = (confirm.title.clone(), confirm.message.clone(), confirm.action.clone());
        let icon = if confirm.destructive { Icon::TriangleAlert } else { Icon::CircleHelp };
        let dialog = Dialog::alert("plugin-confirm", &title)
            .icon(icon)
            .message(&message)
            .primary(&action)
            .destructive(confirm.destructive)
            .enabled(confirm.can_confirm());
        let outcome = match &mut confirm.input {
            Some(input) => dialog.show(ctx, |ui, _theme| {
                let field = text_field(ui, &mut input.value, &input.hint);
                if !field.has_focus() && !field.lost_focus() {
                    field.request_focus();
                }
            }),
            None => dialog.ask(ctx),
        };
        match outcome {
            DialogOutcome::Open => None,
            DialogOutcome::Confirm => self.requests.confirm.take().map(|confirm| confirm.answer()),
            DialogOutcome::Alternate | DialogOutcome::Cancel => {
                self.requests.confirm = None;
                None
            }
        }
    }

    fn show_toasts(&mut self, ctx: &egui::Context) {
        let now = std::time::Instant::now();
        self.toasts.extend(self.requests.toasts.drain(..).map(|toast| (toast, now)));
        self.toasts.retain(|(toast, at)| now.duration_since(*at) < toast.lifetime());
        let Some(next) =
            self.toasts.iter().map(|(toast, at)| toast.lifetime().saturating_sub(now.duration_since(*at))).min()
        else {
            return;
        };
        ctx.request_repaint_after(next);
        let theme = &self.theme;
        // Only toasts with a button take the pointer; plain ones let clicks through.
        let buttons = self.toasts.iter().any(|(toast, _)| toast.action.is_some());
        let mut clicked = None;
        egui::Area::new(egui::Id::unique("plugin-toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-Space::LG, -(STATUS_BAR_HEIGHT + Space::LG)))
            .order(egui::Order::Tooltip)
            .interactable(buttons)
            .show(ctx, |ui| {
                for (index, (toast, _)) in self.toasts.iter().enumerate() {
                    egui::Frame::new()
                        .fill(theme.surface)
                        .stroke(egui::Stroke::new(1.0, theme.border))
                        .corner_radius(Radius::CONTROL)
                        .inner_margin(Space::margin_xy(Space::LG, Space::SM))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(Type::Body.rich(&toast.text).color(theme.foreground));
                                if let Some((label, action)) = &toast.action {
                                    ui.label(Type::Body.rich("·").color(theme.muted));
                                    let button = ui.add(
                                        egui::Label::new(Type::Body.rich(label).color(theme.accent).strong())
                                            .sense(egui::Sense::click()),
                                    );
                                    if button.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                        clicked = Some((index, *action));
                                    }
                                }
                            });
                        });
                    ui.add_space(Space::SM);
                }
            });
        if let Some((index, action)) = clicked {
            self.toasts.remove(index);
            self.requests.app_actions.push(action);
        }
    }
}

/// The frame plugin windows that open natively get: on macOS the main
/// window's transparent, full-size title bar, which the content draws under
/// and which moves the window.
fn native_chrome() -> boo_plugin::window::NativeChrome {
    use crate::native::window::{self as win, DragArea};
    let custom = win::custom_title_bar();
    boo_plugin::window::NativeChrome {
        frame: boo_plugin::NativeFrame {
            title_bar: if custom { win::NATIVE_TITLE_BAR_HEIGHT } else { 0.0 },
            leading_inset: if custom { win::TRAFFIC_LIGHT_INSET } else { 0.0 },
            ..Default::default()
        },
        style: |builder| {
            let builder = win::frame(builder, crate::native::fonts::Os::current());
            // Created transparent, as the main window, so the window material
            // (vibrancy) can show through the backdrop.
            if crate::native::vibrancy::Backend::current().transparent_surface() {
                builder.with_transparent(true)
            } else {
                builder
            }
        },
        drag: |ui, rect| DragArea::new(ui, rect, egui::Id::unique("boo.native.window.drag")).finish(ui, &[]),
    }
}

/// The focused terminal of `ws`, borrowed from it: what [`terminal_context`]
/// copies, so a frame can tell nothing changed without allocating.
struct ContextView<'a> {
    folder: &'a str,
    workspace_id: Id,
    name: &'a str,
    pane: Id,
    tab: Option<Id>,
    title: &'a str,
    process: &'a str,
    remote: Option<&'a boo_core::remote::RemoteSessionType>,
    local_cwd: &'a str,
    remote_cwd: Option<&'a str>,
    cwd: &'a str,
}

impl<'a> ContextView<'a> {
    fn of(ws: &'a Workspace) -> Self {
        let pane = ws.active_pane_id();
        let mut view = ContextView {
            folder: &ws.folder_path,
            workspace_id: ws.id,
            name: ws.custom_name.as_deref().unwrap_or_else(|| boo_core::path::last_path_component(&ws.folder_path)),
            pane,
            tab: None,
            title: "",
            process: "",
            remote: None,
            local_cwd: "",
            remote_cwd: None,
            cwd: "",
        };
        let Some(tab) = ws.pane(pane).and_then(|p| p.active_tab()) else { return view };
        let state = &tab.state;
        view.tab = Some(tab.id);
        view.title = &state.title;
        view.process = &state.foreground_process;
        view.remote = state.remote_session.as_ref();
        view.local_cwd = &state.working_directory;
        view.remote_cwd = state.remote_session.as_ref().and(state.remote_working_directory.as_deref());
        view.cwd = match (&state.remote_session, &state.remote_working_directory) {
            (Some(_), Some(remote)) => remote,
            _ => &state.working_directory,
        };
        view
    }

    /// Whether `context` already holds exactly this (its `git_root` and
    /// `last_exit_code` are not part of the view).
    fn matches(&self, context: &TerminalContext) -> bool {
        context.tab == self.tab
            && context.pane == Some(self.pane)
            && context.workspace_id == Some(self.workspace_id)
            && context.workspace_folder == self.folder
            && context.workspace_name == self.name
            && context.title == self.title
            && context.process == self.process
            && context.remote.as_ref() == self.remote
            && context.local_cwd == self.local_cwd
            && context.remote_cwd.as_deref() == self.remote_cwd
            && context.cwd == self.cwd
    }

    fn to_context(&self) -> TerminalContext {
        TerminalContext {
            workspace_folder: self.folder.to_owned(),
            workspace_id: Some(self.workspace_id),
            workspace_name: self.name.to_owned(),
            pane: Some(self.pane),
            tab: self.tab,
            title: self.title.to_owned(),
            process: self.process.to_owned(),
            remote: self.remote.cloned(),
            local_cwd: self.local_cwd.to_owned(),
            remote_cwd: self.remote_cwd.map(str::to_owned),
            cwd: self.cwd.to_owned(),
            ..TerminalContext::default()
        }
    }
}

/// The focused terminal of `ws`.
pub fn terminal_context(ws: &Workspace) -> TerminalContext {
    ContextView::of(ws).to_context()
}

/// The events that lead from `old` to `new`.
pub fn diff(old: &TerminalContext, new: &TerminalContext) -> Vec<PluginEvent> {
    let mut events = Vec::new();
    if old.workspace_folder != new.workspace_folder {
        events.push(PluginEvent::WorkspaceChanged { folder: new.workspace_folder.clone() });
    }
    let Some(tab) = new.tab else { return events };
    if old.tab != new.tab {
        events.push(PluginEvent::FocusChanged { tab });
    }
    if old.cwd != new.cwd || old.tab != new.tab {
        events.push(PluginEvent::CwdChanged { tab, cwd: new.cwd.clone() });
    }
    if old.remote != new.remote {
        events.push(PluginEvent::RemoteSessionChanged { tab, session: new.remote.clone() });
    }
    if old.process != new.process {
        events.push(PluginEvent::ProcessChanged { tab, process: new.process.clone() });
    }
    events
}

/// The nearest folder at or above `cwd` holding `.git` (a folder, or a file
/// in a linked worktree).
fn git_root(cwd: &str) -> Option<String> {
    if cwd.is_empty() {
        return None;
    }
    std::path::Path::new(cwd)
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(|dir| dir.to_string_lossy().into_owned())
}

#[cfg(test)]
fn to_color(rgb: alacritty_terminal::vte::ansi::Rgb) -> egui::Color32 {
    egui::Color32::from_rgb(rgb.r, rgb.g, rgb.b)
}

/// The plugin theme for a bare terminal palette, with no theme selected:
/// its chrome is generated from the palette's own colors. The app uses
/// [`crate::visuals::current`], which also knows the theme's accent.
pub fn theme_from(palette: &Palette) -> Theme {
    use boo_app::themes::{ChromeContrast, Color, TerminalTheme};
    let rgb = |c: alacritty_terminal::vte::ansi::Rgb| (c.r, c.g, c.b);
    let theme = TerminalTheme {
        name: String::new(),
        foreground: rgb(palette.foreground()),
        background: rgb(palette.background()),
        cursor: rgb(palette.cursor()),
        selection: Color::from_rgb8(rgb(palette.foreground())).with_alpha(0.25),
        ansi: std::array::from_fn(|i| rgb(palette.get(i))),
        accent_override: None,
        is_custom: false,
        contrast: ChromeContrast::Balanced,
    };
    crate::visuals::plugin_theme(&theme, &theme.chrome(), false)
}

/// Shows `path` in the system file manager.
pub(crate) fn reveal(path: &str) -> std::io::Result<()> {
    use std::process::Command;
    #[cfg(target_os = "macos")]
    let child = Command::new("open").args(["-R", path]).spawn();
    #[cfg(target_os = "windows")]
    let child = Command::new("explorer").arg(format!("/select,{path}")).spawn();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let child = {
        let folder = std::path::Path::new(path).parent().map_or(path.to_string(), |p| p.to_string_lossy().into_owned());
        Command::new("xdg-open").arg(folder).spawn()
    };
    child.map(|_| ())
}

/// A desktop notification.
pub(crate) fn notify(title: &str, body: &str) -> std::io::Result<()> {
    use std::process::Command;
    #[cfg(target_os = "macos")]
    let child = {
        let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("display notification \"{}\" with title \"{}\"", quote(body), quote(title));
        Command::new("osascript").args(["-e", &script]).spawn()
    };
    #[cfg(target_os = "windows")]
    let child: std::io::Result<std::process::Child> = {
        let _ = (title, body);
        return Ok(());
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let child = Command::new("notify-send").args([title, body]).spawn();
    child.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::style::Size;

    #[test]
    fn plugin_shortcuts_honour_overrides() {
        assert_eq!(effective_spec("git.pull", Some("Primary+L"), None), Some("Primary+L"));
        assert_eq!(effective_spec("git.pull", Some("Primary+L"), Some("Primary+K")), Some("Primary+K"));
        assert_eq!(effective_spec("git.pull", Some("Primary+L"), Some("")), None);
        assert_eq!(effective_spec("git.pull", None, Some("Primary+K")), Some("Primary+K"));
        assert_eq!(effective_spec("git.pull", None, None), None);
        // The keymap owns app.* overrides.
        assert_eq!(effective_spec("app.x", Some("Primary+L"), Some("")), Some("Primary+L"));
    }

    #[test]
    fn switcher_tabs_shrink_before_they_overflow() {
        // Room for all at full width.
        let wide = switcher(300.0, 9, Some(0));
        assert_eq!(wide, Switcher { shown: (0..9).collect(), cell: TAB_CELL_WIDTH, overflow: false });
        // Narrower: every tab still has a cell, a smaller one.
        let snug = switcher(9.0 * TAB_CELL_MIN, 9, Some(0));
        assert!(!snug.overflow && snug.shown.len() == 9);
        assert_eq!(snug.cell, TAB_CELL_MIN);
        // The narrowest sidebar: the rest goes behind "…", nothing spills.
        let narrow = switcher(Size::SIDEBAR_MIN - 2.0 * Space::XS, 9, Some(0));
        assert!(narrow.overflow);
        assert_eq!(narrow.shown, (0..7).collect::<Vec<_>>());
        assert!(narrow.cell >= TAB_CELL_MIN);
        assert!((narrow.shown.len() + 1) as f32 * narrow.cell <= Size::SIDEBAR_MIN - 2.0 * Space::XS);
    }

    #[test]
    fn the_selected_tab_keeps_its_cell() {
        let layout = switcher(4.0 * TAB_CELL_MIN, 9, Some(7));
        assert_eq!(layout.shown, vec![0, 1, 7]);
        assert!(layout.overflow);
        // A selected tab that fits stays where it is.
        assert_eq!(switcher(4.0 * TAB_CELL_MIN, 9, Some(1)).shown, vec![0, 1, 2]);
        // No room at all: one tab and the "…".
        assert_eq!(switcher(0.0, 3, Some(2)).shown, vec![2]);
        assert_eq!(switcher(100.0, 0, None).shown, Vec::<usize>::new());
    }

    /// The chrome metrics (Swift's `IslandMetrics`) and the style scale
    /// name the same numbers; one must not drift from the other.
    #[test]
    fn chrome_metrics_match_the_style_scale() {
        use boo_app::themes::chrome::metrics as m;
        use boo_plugin::style::Size;
        assert_eq!(m::GAP, Space::GAP);
        assert_eq!(m::BAR_GAP, Space::BAR_GAP);
        assert_eq!(m::HEADER_BOTTOM_GAP, Space::HEADER_BOTTOM_GAP);
        assert_eq!(m::FOOTER_TOP_GAP, Space::FOOTER_TOP_GAP);
        assert_eq!(m::FOOTER_BOTTOM_GAP, Space::FOOTER_BOTTOM_GAP);
        assert_eq!(m::CONTENT_INSET, Space::CONTENT_INSET);
        assert_eq!(m::RADIUS, Radius::ISLAND);
        assert_eq!(m::INNER_RADIUS, Radius::INNER);
        assert_eq!(m::CONTROL_RADIUS, Radius::CONTROL);
        assert_eq!(m::CLOSE_BUTTON_SIZE, Size::CLOSE);
    }

    #[test]
    fn diff_reports_focus_cwd_and_process() {
        let a = TerminalContext::local("/a");
        let mut b = a.clone();
        assert!(diff(&a, &b).is_empty());
        b.cwd = "/b".into();
        b.process = "vim".into();
        let tab = a.tab.unwrap();
        assert_eq!(
            diff(&a, &b),
            vec![
                PluginEvent::CwdChanged { tab, cwd: "/b".into() },
                PluginEvent::ProcessChanged { tab, process: "vim".into() }
            ]
        );
        let c = TerminalContext::local("/b");
        let events = diff(&b, &c);
        assert!(events.iter().any(|e| matches!(e, PluginEvent::FocusChanged { .. })));
    }

    #[test]
    fn theme_follows_the_palette() {
        let theme = theme_from(&Palette::dark());
        assert!(theme.dark);
        assert_eq!(theme.red, to_color(Palette::dark().get(1)));
        assert_eq!(theme.background, to_color(Palette::dark().background()));
        assert_ne!(theme.text, theme.background);
        let light = Palette::from_theme(boo_app::themes::find("Boo Light"));
        assert!(!theme_from(&light).dark);
    }
}
