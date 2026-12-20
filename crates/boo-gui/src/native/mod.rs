//! Platform look: the window frame each OS expects and its system UI font.
//!
//! - [`app_icon`]: the app icon, in the style the settings pick.
//! - [`window`]: viewport options per OS, the macOS title bar inset for the
//!   traffic lights, and window dragging from the top bar.
//! - [`fonts`]: the system UI font for egui's proportional family.
//! - [`vibrancy`]: the window material, a blur behind a translucent window.
//! - [`menu`]: the native menu bar on macOS, the menu button's menu on Windows.
//! - [`caption`]: the Windows title bar in theme colors, and its menu button.
//! - [`context_menu`]: right-click menus, native where the platform has them.
//! - [`motion`]: the system's Reduce Motion setting.
//! - [`beep`]: the system alert sound.
//! - [`dock`]: the dock icon badge.
//! - [`notify`]: desktop notifications, under Boo's name on macOS.
//! - [`os_window`]: native handles of non-root viewports, session frames.
//! - [`text_input`]: text macOS inserts without a key press, such as emoji.
//! - [`clicks`]: the system double-click speed.
//! - [`pointer`]: the pointer position read from the OS, for file drops.

pub mod app_icon;
pub mod beep;
#[cfg_attr(not(windows), allow(dead_code))]
pub mod caption;
pub mod clicks;
pub mod context_menu;
pub mod dock;
pub mod fonts;
pub mod menu;
pub mod motion;
pub mod notify;
pub mod os_window;
pub mod pointer;
pub mod text_input;
pub mod vibrancy;
pub mod window;
