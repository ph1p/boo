//! The plugin API of the Boo egui frontend.
//!
//! Every feature beyond the terminal itself is a plugin crate that depends on
//! this one only, never on `boo-gui`. A feature crate exports
//! `pub fn register(registry: &mut Registry)` and adds what it contributes:
//!
//! - a [`Plugin`]: a sidebar panel, status bar items, commands for the
//!   palette and menus, declared settings, and reactions to terminal events;
//! - a [`ContentViewer`]: draws the body of a tab with a content type other
//!   than the terminal (editor, image, markdown, browser, ...);
//! - a [`Window`]: a floating window or overlay (settings, palette, review).
//!
//! The host (`boo-gui`) owns the registry, builds a [`PluginContext`] each
//! frame and calls into the contributions. Plugins reach the app only through
//! [`Host`], whose default methods are thin wrappers over the Boo control
//! protocol, so a test host needs to implement little more than `control`.
//!
//! Slow work (git, docker, kubectl, file system walks) never runs on the UI
//! thread: use [`Poller`] or [`Task`] from [`poll`], and [`process::run`] for
//! commands with a timeout.

pub mod content;
pub mod context;
pub mod dialog;
pub mod dnd;
pub mod event;
pub mod favicon;
pub mod file_icons;
pub mod files;
pub mod fuzzy;
pub mod hooks;
pub mod host;
pub mod icons;
pub mod menu;
pub mod picker;
pub mod plugin;
pub mod poll;
pub mod process;
pub mod registry;
pub mod settings;
pub mod shortcut;
pub mod style;
pub mod theme;
pub mod tree_row;
pub mod ui;
pub mod window;

pub use boo_core::content::{ContentState, ContentType};
pub use boo_core::id::Id;
/// Remote session types (`RemoteSessionType`, `ContainerTool`, ...).
pub use boo_core::remote;
pub use content::ContentViewer;
pub use context::{PluginContext, TerminalContext};
pub use dialog::FilePick;
pub use egui;
pub use event::PluginEvent;
pub use hooks::{Hooks, NativeWindowEvent};
pub use host::{Capture, Confirm, ConfirmInput, ToastKind};
pub use host::{Host, RecordingHost};
pub use plugin::{
    Command, IslandSpec, Manifest, MenuItem, Platform, Plugin, StatusEntry, StatusItem, StatusSide, Tone,
};
pub use poll::{Poller, Task};
pub use registry::Registry;
pub use serde_json;
pub use settings::{FieldKind, SettingField};
pub use shortcut::Shortcut;
pub use theme::{Theme, ThemePreview};
pub use window::{NativeFrame, NativeWindow, Window};
