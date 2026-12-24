//! Hosts the plugins of `boo-plugin`: turns the core's state into a
//! [`TerminalContext`] and events each frame, implements [`Host`] over the
//! core, and draws the sidebar tab strip, the status bar, content viewers
//! and windows from the [`Registry`].

use std::collections::HashSet;

use boo_core::content::{ContentState, ContentType, PanelInfo};
use boo_core::workspace::Workspace;
use boo_core::Id;
use boo_ipc::Message;
use boo_plugin::registry::Frame;
use boo_plugin::style::{Icon, Space};
use boo_plugin::ui::{text_field, well, Dialog, Outcome as DialogOutcome};
use boo_plugin::{Command, Host, Manifest, PluginEvent, Registry, StatusItem, TerminalContext, Theme};
use eframe::egui::{self, pos2, vec2, Stroke};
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
    /// Plugins that got an island in the column: their pane tabs close, so
    /// a plugin shows in one place.
    placed: Vec<String>,
}

/// [`Host`] over the core for one dispatch.
struct GuiHost<'a> {
    core: &'a GuiCore,
    ctx: &'a egui::Context,
    requests: &'a mut Requests,
    manifests: &'a [Manifest],
    commands: &'a [Command],
    status: &'a [boo_plugin::StatusEntry],
}

/// The workspace list's card, in the column or a pane: its header, with an
/// island's title, is drawn; the app fills the rest.
#[derive(Clone, Copy, Debug)]
pub struct WorkspacesCard {
    /// The header: a drag on it lifts the list.
    pub head: egui::Rect,
    /// Room in the header, right of the title, for actions.
    pub row: egui::Rect,
    /// Under the header: the list.
    pub body: egui::Rect,
}

/// What [`PluginHost::draw_sidebar`] left to the app.
pub struct SidebarOutcome {
    /// A built-in panel is selected: draw it into this rect.
    pub builtin: Option<(&'static str, egui::Rect)>,
    /// The workspace list is in the column, on a card of its own.
    pub workspaces: Option<WorkspacesCard>,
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
    /// The plugins' other islands as of this frame: full id
    /// (`plugin/island`), "Plugin · Island" name and icon.
    islands: Vec<(String, String, &'static str)>,
    /// A sidebar island being resized: its id and height so far.
    resize: Option<(String, f64)>,
    /// The frame the island drag last advanced in: the sidebar and the
    /// aside both advance it, once a frame.
    drag_pass: Option<u64>,
    /// The app's own sidebar panels (id, name, icon) as of this frame.
    builtin: Vec<(&'static str, &'static str, &'static str)>,
    /// Where the sidebar column and switcher drew last, for drops.
    targets: column::Targets,
    /// The panels last given to the core, for `open_panel`.
    published: Vec<PanelInfo>,
    /// The theme `theme` was cloned from.
    applied: Option<std::sync::Arc<crate::visuals::Applied>>,
    /// Every item the status bar can show, for Settings › Status Bar.
    status: Vec<boo_plugin::StatusEntry>,
    /// Every plugin and script item the bar showed this session, with its
    /// order, so the catalog keeps it while it shows nothing.
    status_seen: Vec<(boo_plugin::StatusEntry, i32)>,
    /// The tabs of the active workspace last frame.
    tabs: HashSet<Id>,
    command_seq: u64,
    started: bool,
    /// Toasts on screen, oldest first.
    toasts: Vec<toasts::LiveToast>,
    /// App actions that cannot run now (as the menus show them).
    disabled: Vec<crate::keys::Action>,
}

/// The id prefix of the "Open … as Island" command of each island.
const ISLAND_COMMAND: &str = "boo.island.";
/// The id prefix of the "Keep … in Sidebar" command of each island.
const PIN_COMMAND: &str = "boo.pin.";

mod column;
mod toasts;

pub use column::column_drag;
pub use column::switcher_grip_shown;
use toasts::Toast;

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

mod context;
mod frame;
mod host;
mod panels;
#[cfg(test)]
mod tests;

pub(crate) use context::reveal;
pub use context::{diff, terminal_context, theme_from};
use context::{git_root, ContextView};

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
            islands: Vec::new(),
            resize: None,
            drag_pass: None,
            builtin: Vec::new(),
            targets: column::Targets::default(),
            published: Vec::new(),
            applied: None,
            status: Vec::new(),
            status_seen: Vec::new(),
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

/// The step between a line above a panel (an island head, a tab bar) and its
/// header, so the header does not crowd it.
pub const PANEL_TOP: f32 = Space::SM;
