//! The mouse pointer as the OS sees it. winit 0.30 reports no pointer
//! position while files from another app are dragged over a window, so
//! egui's pointer is stale (or gone) during and right after such a drop.

use eframe::egui;

/// The pointer in `ctx`'s viewport, in egui points. `None` where the OS is
/// not asked (anything but macOS) or the viewport has no known frame.
pub fn in_viewport(ctx: &egui::Context) -> Option<egui::Pos2> {
    let inner = ctx.input(|i| i.viewport().inner_rect)?;
    let screen = screen_pos()?;
    Some((screen / ctx.zoom_factor() - inner.min.to_vec2()).to_pos2())
}

/// The pointer in screen points, origin at the top left of the main screen
/// (winit's window frames use the same space).
#[cfg(target_os = "macos")]
fn screen_pos() -> Option<egui::Vec2> {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::{NSPoint, NSRect};
    // SAFETY: `+[NSEvent mouseLocation]` returns an NSPoint; `+[NSScreen
    // screens]` an NSArray whose first entry (nil when empty) is the main
    // screen, whose `frame` is an NSRect.
    unsafe {
        let mouse: NSPoint = msg_send![class!(NSEvent), mouseLocation];
        let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
        if screens.is_null() {
            return None;
        }
        let main: *mut AnyObject = msg_send![screens, firstObject];
        if main.is_null() {
            return None;
        }
        let frame: NSRect = msg_send![main, frame];
        // AppKit counts y up from the bottom of the main screen.
        Some(egui::vec2(mouse.x as f32, (frame.size.height - mouse.y) as f32))
    }
}

#[cfg(not(target_os = "macos"))]
fn screen_pos() -> Option<egui::Vec2> {
    None
}
