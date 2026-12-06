//! The system's double-click speed (System Settings > Accessibility >
//! Pointer Control on macOS). egui pairs two clicks only within 0.3 s, far
//! below macOS's default of 0.5 s, so a double-click at the pace the user set
//! read as two single clicks.

use eframe::egui;

/// Pairs clicks as the system does, from now on.
pub fn install(ctx: &egui::Context) {
    if let Some(delay) = interval() {
        ctx.options_mut(|o| o.input_options.max_double_click_delay = delay);
    }
}

/// The longest gap between the clicks of a double-click, in seconds.
#[cfg(target_os = "macos")]
fn interval() -> Option<f64> {
    use objc2::{class, msg_send};
    // SAFETY: `+[NSEvent doubleClickInterval]` takes nothing and returns an
    // NSTimeInterval.
    let seconds: f64 = unsafe { msg_send![class!(NSEvent), doubleClickInterval] };
    (seconds.is_finite() && seconds > 0.0).then_some(seconds.min(2.0))
}

#[cfg(not(target_os = "macos"))]
fn interval() -> Option<f64> {
    None
}
