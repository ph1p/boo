//! Cross-platform Boo frontend: terminal tabs and splits drawn with egui.
//!
//! `core` runs Boo's app model behind the window and serves the Boo socket, so
//! the `boo` CLI and boo-mcp drive the window's panes; it runs without a window
//! in the tests. Everything but `app` and `term_view` is pure and unit-tested:
//! color mapping, key encoding, layout math, draw runs and workspace operations.

pub mod actions;
pub mod app;
pub mod app_commands;
pub mod chrome;
pub mod content_view;
#[cfg(feature = "copy-mode")]
pub mod copy_mode;
pub mod core;
pub mod digits;
pub mod file_dialog;
pub mod folder_picker;
pub mod fonts;
pub mod frame_hud;
pub mod frame_stats;
pub mod keymap;
pub mod keys;
pub mod layout;
pub mod main_windows;
pub mod mouse;
pub mod native;
pub mod native_dialog;
pub mod notifications;
pub mod palette;
pub mod plugin_host;
pub mod plugins;
pub mod port_scan;
pub mod profile_look;
#[cfg(feature = "quick-select")]
pub mod quick_select;
pub mod recording;
pub mod remote_control;
pub mod render;
pub mod rule_effects;
pub mod secure_input;
pub mod term_view;
pub mod visuals;
pub mod windows;
pub mod workspaces;
