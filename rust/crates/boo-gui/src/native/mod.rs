//! Platform look: the window frame each OS expects and its system UI font.
//!
//! - [`window`]: viewport options per OS, the macOS title bar inset for the
//!   traffic lights, and window dragging from the top bar.
//! - [`fonts`]: the system UI font for egui's proportional family.
//! - [`vibrancy`]: the window material, a blur behind a translucent window.
//! - [`menu`]: the native menu bar on macOS and Windows.
//! - [`context_menu`]: right-click menus, native where the platform has them.
//! - [`motion`]: the system's Reduce Motion setting.
//! - [`beep`]: the system alert sound.
//! - [`dock`]: the dock icon badge.
//! - [`os_window`]: native handles of non-root viewports, session frames.

pub mod beep;
pub mod context_menu;
pub mod dock;
pub mod fonts;
pub mod menu;
pub mod motion;
pub mod os_window;
pub mod vibrancy;
pub mod window;
