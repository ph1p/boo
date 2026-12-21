//! The status bar along the bottom: the focused pane's folder and process,
//! the plugins' status items and the segments scripts set over IPC.
//!
//! Each segment is a small rounded chip, an icon and a caption, all one
//! height: bare at rest, filled on hover when it does something. The folder
//! opens a menu (copy, reveal, file tree, new tab); plugin items run a
//! command, open a menu, or open the plugin's own popover above them.
//!
//! Chips drag to a new place, on either side. A right-click lists every
//! segment to hide or show, and opens Settings › Status Bar.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use boo_app::status::Segment as IpcSegment;
use boo_core::remote::RemoteSessionType;
use boo_core::settings::{StatusBarClockFormat, StatusBarPathStyle};
use boo_core::status_layout::{self, Arrangement, Layout};
use boo_ipc::command::StatusBarPosition;
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::{paint_icon, Icon, IconSize, Motion, Radius, Size, Space, Type};
use boo_plugin::{StatusEntry, StatusItem, StatusSide, Theme, Tone};
use eframe::egui::{self, pos2, vec2, Color32, CursorIcon, Frame, Sense, Stroke};

use super::drag::{paint_ghost, DragController, Step};
use super::{ChromeAction, Cx, Keyboard, Part, Slot};
use crate::keys::Action;
use crate::plugin_host::{PluginHost, STATUS_BAR_HEIGHT};

mod arrange;
mod bar;
mod segments;
#[cfg(test)]
mod tests;
mod text;

use arrange::{arranged, bar_action, bar_menu, catalog, finish_drag, names, paint_chip, Drawn};
pub(super) use segments::popover_frame;
use segments::{
    connection_segment, entry, external_segments, folder_action, folder_menu, lift, listening, plugin_menu,
    plugin_segment, port_action, ports_menu,
};
use text::{
    clock_text, display_path, fit_end, fit_left, fit_middle, pane_info_text, shown_process, styled_path, until_tick,
    Look,
};

use crate::core::TerminalShell;
use crate::port_scan::{self, PortServer};
use boo_core::Id;

/// A segment's chip.
const CHIP_HEIGHT: f32 = Size::CONTROL_SM - Space::XS;
/// Space inside a chip, either side.
const CHIP_PAD: f32 = Space::SM;
/// Space between chips.
const CHIP_GAP: f32 = Space::XXS;
/// Space between the bar's ends and the first chip.
const EDGE: f32 = Space::SM;
/// The folder's text never gets narrower than this (unless it is shorter).
const MIN_PATH: f32 = 120.0;
/// Other left chips (the branch) shrink to this before the folder does.
const MIN_OTHER: f32 = 56.0;
/// Where the folder and the process sort among plugin items (Swift's
/// segment order: branch 10, path 20, process 30).
const PATH_ORDER: i32 = 20;
const PROCESS_ORDER: i32 = 30;
/// The clock and the pane count on the right (Swift: time 38, pane info 40).
const TIME_ORDER: i32 = 38;
const PANE_INFO_ORDER: i32 = 40;
/// Shells and connections: a prompt, not a process worth showing.
const QUIET: &[&str] = &[
    "zsh", "bash", "fish", "sh", "nu", "dash", "tcsh", "ksh", "login", "ssh", "mosh", "et", "telnet", "docker",
    "kubectl", "podman",
];
/// The connection chip leads the left side, the ports chip sits on the right
/// above the clock and the pane count (Swift: environment 0, ports 55).
const ENVIRONMENT_ORDER: i32 = 0;
const PORTS_ORDER: i32 = 55;

/// The status bar. It remembers which popover is open, so the keyboard
/// goes to its search field.
#[derive(Clone, Copy, Debug, Default)]
pub struct StatusBar {
    popover: Option<egui::Id>,
}

/// What clicking a segment does.
#[derive(Clone, Debug, PartialEq)]
enum Click {
    None,
    /// The folder menu.
    Folder,
    Command(String),
    Menu(Vec<boo_plugin::MenuItem>),
    /// The ports menu: show, open, copy or stop each listening server.
    Ports(Vec<Listening>),
    Popover {
        plugin: String,
        key: String,
    },
}

/// One chip, before layout.
#[derive(Clone, Debug)]
struct Segment {
    key: String,
    icon: Option<Icon>,
    text: String,
    tooltip: String,
    color: Color32,
    side: StatusSide,
    order: i32,
    click: Click,
}

/// A server and the terminal it was started in.
#[derive(Clone, Debug, PartialEq)]
struct Listening {
    server: PortServer,
    shell: TerminalShell,
}

/// The ports menu's choices.
#[derive(Clone, Debug, PartialEq)]
enum PortAction {
    /// Go to the tab the server runs in.
    Show(Id),
    Open(PortServer),
    Copy(PortServer),
    Stop(PortServer),
}

/// The folder menu's choices.
#[derive(Clone, Debug, PartialEq)]
enum FolderAction {
    Copy,
    Reveal,
    FileTree,
    NewTab,
}

/// The bar's right-click menu: hide or show a segment, or open Settings.
#[derive(Clone, Debug, PartialEq)]
enum BarAction {
    Toggle(String),
    Customize,
}

/// The drag of one chip, by segment key.
fn drag() -> DragController<String> {
    DragController::new("status-bar")
}

/// The owner of the bar's right-click menu.
fn menu_owner() -> egui::Id {
    egui::Id::unique("boo.status-bar.menu")
}
