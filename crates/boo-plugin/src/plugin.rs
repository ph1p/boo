//! The plugin trait. Every method but
//! `manifest` has a default, so a plugin implements only what it shows.

use egui::Ui;

use crate::context::{PluginContext, TerminalContext};
use crate::event::PluginEvent;
use crate::settings::SettingField;

/// A system a plugin names: an operating system, a CPU architecture or both,
/// as `std::env::consts` spells them (`windows`, `aarch64`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Platform {
    /// Empty: any.
    pub os: &'static str,
    /// Empty: any.
    pub arch: &'static str,
}

impl Platform {
    /// `os` on every architecture.
    pub const fn os(os: &'static str) -> Self {
        Self { os, arch: "" }
    }

    /// `arch` on every operating system.
    pub const fn arch(arch: &'static str) -> Self {
        Self { os: "", arch }
    }

    pub const fn new(os: &'static str, arch: &'static str) -> Self {
        Self { os, arch }
    }

    fn matches(&self, os: &str, arch: &str) -> bool {
        (self.os.is_empty() || self.os == os) && (self.arch.is_empty() || self.arch == arch)
    }
}

/// What a plugin is, independent of its state.
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    /// Stable id: the key of its settings and of the enabled list (`git`,
    /// `docker`, `file-tree-local`, ...). Matches the Swift plugin ids.
    pub id: &'static str,
    pub name: &'static str,
    /// One glyph shown on the sidebar tab strip.
    pub icon: &'static str,
    pub description: &'static str,
    /// Enabled until the user turns it off (`false`: opt-in, like kube).
    pub default_enabled: bool,
    /// Has a sidebar panel ([`Plugin::sidebar`]).
    pub sidebar: bool,
    /// Sort key on the tab strip; lower first.
    pub order: i32,
    /// Plain settings the settings window draws for it.
    pub settings: &'static [SettingField],
    /// The systems it runs on; empty: all of them.
    pub only_on: &'static [Platform],
    /// The systems it is off on, whatever `only_on` says.
    pub not_on: &'static [Platform],
}

impl Manifest {
    pub const fn new(id: &'static str, name: &'static str, icon: &'static str) -> Self {
        Self {
            id,
            name,
            icon,
            description: "",
            default_enabled: true,
            sidebar: true,
            order: 100,
            settings: &[],
            only_on: &[],
            not_on: &[],
        }
    }

    pub const fn description(mut self, description: &'static str) -> Self {
        self.description = description;
        self
    }

    pub const fn order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    pub const fn off_by_default(mut self) -> Self {
        self.default_enabled = false;
        self
    }

    pub const fn no_sidebar(mut self) -> Self {
        self.sidebar = false;
        self
    }

    pub const fn settings(mut self, settings: &'static [SettingField]) -> Self {
        self.settings = settings;
        self
    }

    /// Runs only on these systems. Elsewhere it stays off, and Settings says so.
    pub const fn only_on(mut self, platforms: &'static [Platform]) -> Self {
        self.only_on = platforms;
        self
    }

    /// Stays off on these systems.
    pub const fn not_on(mut self, platforms: &'static [Platform]) -> Self {
        self.not_on = platforms;
        self
    }

    /// Whether it runs on `os` and `arch`, named as in `std::env::consts`.
    pub fn runs_on(&self, os: &str, arch: &str) -> bool {
        let named = |list: &[Platform]| list.iter().any(|p| p.matches(os, arch));
        (self.only_on.is_empty() || named(self.only_on)) && !named(self.not_on)
    }

    /// Whether it runs on the system this Boo was built for.
    pub fn runs_here(&self) -> bool {
        self.runs_on(std::env::consts::OS, std::env::consts::ARCH)
    }
}

/// Which end of the status bar an item sits at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusSide {
    Left,
    Right,
}

/// One status bar segment.
#[derive(Clone, Debug, PartialEq)]
pub struct StatusItem {
    /// Names the item among its plugin's items, so the saved layout finds
    /// it whatever the plugin shows now (`branch`, `cpu`). Empty: its
    /// position among the plugin's items.
    pub id: String,
    /// What Settings › Status Bar and the bar's menu call it (`Git Branch`).
    /// Empty: the plugin's name.
    pub name: String,
    pub text: String,
    pub tooltip: String,
    pub side: StatusSide,
    /// Sort key within its side; lower first.
    pub order: i32,
    /// The text color: a warning, a dirty repo, a failure.
    pub tone: Tone,
    /// The command a click runs, a [`Command::id`] of any plugin.
    pub command: Option<String>,
    /// A popup menu a click opens instead of running `command`.
    pub menu: Vec<MenuItem>,
    /// A glyph before the text.
    pub icon: Option<crate::style::Icon>,
    /// A popover a click opens instead: the key the owning plugin's
    /// [`Plugin::status_popover`] draws.
    pub popover: Option<String>,
    /// The plugin that made it, stamped by the registry.
    pub plugin: String,
}

/// One item the status bar can show, as [`crate::Host::status_items`] lists
/// it for Settings.
#[derive(Clone, Debug, PartialEq)]
pub struct StatusEntry {
    /// The key the saved status bar layout uses.
    pub key: String,
    pub name: String,
    /// Its icon, when it has one; the text never carries a glyph.
    pub icon: Option<crate::style::Icon>,
    /// On the left side by default.
    pub left: bool,
}

/// The color of a status item's text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Normal,
    /// Notable but fine: a dirty repo, an active context.
    Accent,
    Warning,
    Error,
    Success,
}

/// One entry of a status item's popup menu.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuItem {
    /// Runs `command` (a [`Command::id`]); `checked` draws a check mark.
    Action {
        title: String,
        command: String,
        checked: bool,
    },
    /// A title that does nothing.
    Label(String),
    Separator,
}

impl MenuItem {
    pub fn action(title: impl Into<String>, command: impl Into<String>) -> Self {
        Self::Action { title: title.into(), command: command.into(), checked: false }
    }

    pub fn checked(title: impl Into<String>, command: impl Into<String>, checked: bool) -> Self {
        Self::Action { title: title.into(), command: command.into(), checked }
    }
}

impl StatusItem {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            text: text.into(),
            tooltip: String::new(),
            side: StatusSide::Left,
            order: 100,
            tone: Tone::Normal,
            command: None,
            menu: Vec::new(),
            icon: None,
            popover: None,
            plugin: String::new(),
        }
    }

    pub fn icon(mut self, icon: crate::style::Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Its stable id and its name in Settings: see [`StatusItem::id`].
    pub fn named(mut self, id: impl Into<String>, name: impl Into<String>) -> Self {
        self.id = id.into();
        self.name = name.into();
        self
    }

    /// Opens the plugin's [`Plugin::status_popover`] for `key` on click.
    pub fn popover(mut self, key: impl Into<String>) -> Self {
        self.popover = Some(key.into());
        self
    }

    pub fn tooltip(mut self, tooltip: impl Into<String>) -> Self {
        self.tooltip = tooltip.into();
        self
    }

    pub fn right(mut self) -> Self {
        self.side = StatusSide::Right;
        self
    }

    pub fn order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    /// Shorthand for [`Tone::Warning`] when `highlight` is true.
    pub fn highlight(mut self, highlight: bool) -> Self {
        self.tone = if highlight { Tone::Warning } else { Tone::Normal };
        self
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    /// Opens `items` as a popup menu on click.
    pub fn menu(mut self, items: Vec<MenuItem>) -> Self {
        self.menu = items;
        self
    }

    pub fn on_click(mut self, command: impl Into<String>) -> Self {
        self.command = Some(command.into());
        self
    }
}

/// A command for the palette and the menus.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    /// Unique over all plugins: prefix it with the plugin id (`git.refresh`).
    pub id: String,
    pub title: String,
    /// The menu it appears under (`View`, `Git`, ...); `None`: palette only.
    pub menu: Option<String>,
    /// Its shortcut, as [`crate::Shortcut`] parses it (`"Primary+Shift+P"`);
    /// the host binds it.
    pub shortcut: Option<String>,
    /// Whether it can run now; the palette greys it out when not.
    pub enabled: bool,
}

impl Command {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self { id: id.into(), title: title.into(), menu: None, shortcut: None, enabled: true }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn menu(mut self, menu: impl Into<String>) -> Self {
        self.menu = Some(menu.into());
        self
    }

    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }
}

/// One more island a plugin offers beside its main panel (the
/// [`Plugin::sidebar`]): a part of it to keep open on its own, in the sidebar
/// column or as a pane tab. Its full id is `plugin/id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IslandSpec {
    /// Unique within the plugin; no `/`.
    pub id: &'static str,
    pub title: String,
    /// An SF Symbol name; empty uses the plugin's icon.
    pub icon: &'static str,
}

impl IslandSpec {
    pub fn new(id: &'static str, title: impl Into<String>) -> Self {
        Self { id, title: title.into(), icon: "" }
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = icon;
        self
    }
}

pub trait Plugin {
    fn manifest(&self) -> Manifest;

    /// Whether the plugin applies to this terminal:
    /// hidden from the sidebar and the status bar when not.
    fn is_available(&self, _terminal: &TerminalContext) -> bool {
        true
    }

    /// The plugin was enabled (or the app started with it enabled).
    fn activate(&mut self, _cx: &mut PluginContext) {}

    /// The plugin was disabled; stop background work.
    fn deactivate(&mut self) {}

    fn on_event(&mut self, _event: &PluginEvent, _cx: &mut PluginContext) {}

    /// Called every frame, before drawing, while enabled: the place to start
    /// or restart pollers for the current terminal.
    fn update(&mut self, _cx: &mut PluginContext) {}

    /// Draws the panel's pinned top into `ui`, above [`Plugin::sidebar`]:
    /// its [`crate::ui::Header`] (see its rules) and any
    /// [`crate::ui::toolbar`] rows. It stays put while the body scrolls.
    /// Called every frame the panel shows, before `sidebar`.
    fn sidebar_header(&mut self, _ui: &mut Ui, _cx: &mut PluginContext) {}

    /// Draws the sidebar panel's body into `ui` (full width, scrolls),
    /// under [`Plugin::sidebar_header`].
    fn sidebar(&mut self, _ui: &mut Ui, _cx: &mut PluginContext) {}

    /// A short title above the panel; the manifest name when `None`.
    fn sidebar_title(&self, _cx: &PluginContext) -> Option<String> {
        None
    }

    /// The islands this plugin offers beside its main panel, for the
    /// "+ Island" menu and the palette. The main panel is always one.
    fn islands(&self) -> Vec<IslandSpec> {
        Vec::new()
    }

    /// Draws island `id` (one of [`Plugin::islands`]) into `ui`: full width,
    /// under a header the host draws, scrolling.
    fn island(&mut self, _id: &str, _ui: &mut Ui, _cx: &mut PluginContext) {}

    fn status(&mut self, _cx: &mut PluginContext) -> Vec<StatusItem> {
        Vec::new()
    }

    /// Draws the popover of a [`StatusItem::popover`] item, `key` naming
    /// which. Call `ui.close()` to dismiss it.
    fn status_popover(&mut self, _key: &str, _ui: &mut Ui, _cx: &mut PluginContext) {}

    fn commands(&self) -> Vec<Command> {
        Vec::new()
    }

    /// Runs one of this plugin's [`Plugin::commands`]. Returns whether the
    /// id was one of them.
    fn run_command(&mut self, _id: &str, _cx: &mut PluginContext) -> bool {
        false
    }

    /// Extra settings UI beyond the declared fields, drawn under them.
    fn settings_ui(&mut self, _ui: &mut Ui, _cx: &mut PluginContext) {}
}
