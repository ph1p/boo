//! Native handles of the windows eframe gives no handle for, and the screen
//! coordinates the session stores window frames in.
//!
//! eframe hands out the root window's handle only (`eframe::Frame`). Every
//! other viewport (a second main window, a detached pane, the quick
//! terminal) has none. [`ViewportWindows`] fills the gap: as soon as a
//! viewport has a place on screen, the app window at that frame is its
//! window (macOS); while a viewport has the keyboard, the OS's key window
//! is. The handle is kept per viewport (retained on macOS) until the
//! viewport closes. Embedded web pages use it as their parent, and
//! [`super::window::hold_still`] as the window it holds.

use std::collections::HashMap;

use eframe::egui::{self, ViewportId};
use raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, WindowHandle};

/// An OS window, kept alive (macOS) for as long as this value lives.
pub struct OsWindow {
    raw: RawWindowHandle,
    #[cfg(target_os = "macos")]
    _view: objc2::rc::Retained<objc2_app_kit::NSView>,
}

impl OsWindow {
    /// The window that has the keyboard, if one of this app's has it.
    pub fn key() -> Option<Self> {
        platform::key()
    }

    /// This app's visible windows with their frames (egui screen points,
    /// top-left origin), where the platform can list them.
    fn all() -> Vec<(Self, egui::Rect)> {
        platform::all()
    }

    /// Whether `self` is `other`'s window.
    pub fn is(&self, other: &impl HasWindowHandle) -> bool {
        other.window_handle().is_ok_and(|handle| handle.as_raw() == self.raw)
    }
}

impl HasWindowHandle for OsWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: the view is retained by `self` (macOS); the HWND (Windows)
        // is only used while its viewport lives (see `ViewportWindows`).
        Ok(unsafe { WindowHandle::borrow_raw(self.raw) })
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::OsWindow;
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use raw_window_handle::{AppKitWindowHandle, RawWindowHandle};
    use std::ptr::NonNull;

    pub fn key() -> Option<OsWindow> {
        let mtm = MainThreadMarker::new()?;
        let window = NSApplication::sharedApplication(mtm).keyWindow()?;
        let view = window.contentView()?;
        let ptr = NonNull::from(&*view).cast();
        Some(OsWindow { raw: RawWindowHandle::AppKit(AppKitWindowHandle::new(ptr)), _view: view })
    }

    pub fn all() -> Vec<(OsWindow, eframe::egui::Rect)> {
        let Some(mtm) = MainThreadMarker::new() else { return Vec::new() };
        let Some(screen) = primary_screen_height() else { return Vec::new() };
        let mut out = Vec::new();
        for window in NSApplication::sharedApplication(mtm).windows() {
            if !window.isVisible() {
                continue;
            }
            let Some(view) = window.contentView() else { continue };
            let frame = window.frame();
            let rect = super::from_session(
                [frame.origin.x, frame.origin.y, frame.size.width, frame.size.height],
                Some(screen),
            );
            let ptr = NonNull::from(&*view).cast();
            out.push((OsWindow { raw: RawWindowHandle::AppKit(AppKitWindowHandle::new(ptr)), _view: view }, rect));
        }
        out
    }

    /// The primary screen's height in points: Cocoa's screen coordinates
    /// grow up from its bottom edge.
    pub fn primary_screen_height() -> Option<f64> {
        let mtm = MainThreadMarker::new()?;
        let screens = objc2_app_kit::NSScreen::screens(mtm);
        let first = screens.firstObject()?;
        Some(first.frame().size.height)
    }
}

#[cfg(windows)]
mod platform {
    use super::OsWindow;
    use raw_window_handle::{RawWindowHandle, Win32WindowHandle};
    use std::num::NonZeroIsize;

    pub fn key() -> Option<OsWindow> {
        // SAFETY: no arguments; returns the calling thread's active window or null.
        let hwnd = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow() };
        let hwnd = NonZeroIsize::new(hwnd as isize)?;
        Some(OsWindow { raw: RawWindowHandle::Win32(Win32WindowHandle::new(hwnd)) })
    }

    pub fn all() -> Vec<(OsWindow, eframe::egui::Rect)> {
        Vec::new()
    }

    pub fn primary_screen_height() -> Option<f64> {
        None
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    use super::OsWindow;

    pub fn key() -> Option<OsWindow> {
        None
    }

    pub fn all() -> Vec<(OsWindow, eframe::egui::Rect)> {
        Vec::new()
    }

    pub fn primary_screen_height() -> Option<f64> {
        None
    }
}

/// Each non-root viewport's OS window, found by its frame or taken while it
/// has the keyboard.
#[derive(Default)]
pub struct ViewportWindows {
    windows: HashMap<ViewportId, OsWindow>,
}

impl ViewportWindows {
    /// Call once a frame from the root viewport, with the root's window:
    /// finds the window of each new viewport (by its frame, else once it has
    /// the keyboard) and drops the windows of viewports that are gone.
    pub fn sync(&mut self, ctx: &egui::Context, root: &impl HasWindowHandle) {
        if self.windows.is_empty() && ctx.input(|i| i.raw.viewports.len() <= 1) {
            return;
        }
        let zoom = ctx.zoom_factor();
        let (focused, live) = ctx.input(|i| {
            let focused = i.raw.viewports.iter().find(|(_, info)| info.focused == Some(true)).map(|(id, _)| *id);
            let live: Vec<(ViewportId, Option<egui::Rect>)> =
                i.raw.viewports.iter().map(|(id, info)| (*id, info.outer_rect.map(|r| r * zoom))).collect();
            (focused, live)
        });
        let gone: Vec<ViewportId> =
            self.windows.keys().filter(|id| !live.iter().any(|(live, _)| live == *id)).copied().collect();
        for id in gone {
            self.forget(id);
        }
        // New viewports: the app window at the viewport's frame. Embedded
        // web pages need it before the window ever had the keyboard.
        let unbound: Vec<(ViewportId, egui::Rect)> = live
            .iter()
            .filter(|(id, _)| *id != ViewportId::ROOT && !self.windows.contains_key(id))
            .filter_map(|(id, rect)| rect.map(|rect| (*id, rect)))
            .collect();
        if !unbound.is_empty() {
            let mut candidates: Vec<(OsWindow, egui::Rect)> = OsWindow::all()
                .into_iter()
                .filter(|(window, _)| !window.is(root) && !self.windows.values().any(|known| known.raw == window.raw))
                .collect();
            for (id, rect) in unbound {
                let frames: Vec<egui::Rect> = candidates.iter().map(|(_, frame)| *frame).collect();
                if let Some(index) = matching(rect, &frames) {
                    let (window, _) = candidates.swap_remove(index);
                    self.bind(id, window);
                }
            }
        }
        let Some(id) = focused.filter(|id| *id != ViewportId::ROOT && !self.windows.contains_key(id)) else {
            return;
        };
        let Some(window) = OsWindow::key()
            .filter(|window| !window.is(root) && !self.windows.values().any(|known| known.raw == window.raw))
        else {
            return;
        };
        self.bind(id, window);
    }

    fn bind(&mut self, id: ViewportId, window: OsWindow) {
        #[cfg(feature = "viewer-browser")]
        boo_plugin_viewer_browser::set_viewport_window(id, &window);
        self.windows.insert(id, window);
    }

    /// The window of `viewport`, once it had the keyboard.
    pub fn get(&self, viewport: ViewportId) -> Option<&OsWindow> {
        self.windows.get(&viewport)
    }

    /// Drops `viewport`'s window; call before the viewport closes.
    pub fn forget(&mut self, viewport: ViewportId) {
        #[cfg(feature = "viewer-browser")]
        boo_plugin_viewer_browser::forget_viewport_window(viewport);
        self.windows.remove(&viewport);
    }
}

/// How far a window's frame may be off the viewport's, in points: the two
/// round differently.
const FRAME_SLACK: f32 = 2.0;

/// The one frame in `frames` that is `target`, give or take [`FRAME_SLACK`];
/// `None` when none or several are (two windows stacked exactly).
fn matching(target: egui::Rect, frames: &[egui::Rect]) -> Option<usize> {
    let close = |frame: &egui::Rect| {
        (frame.min - target.min).abs().max_elem() <= FRAME_SLACK
            && (frame.max - target.max).abs().max_elem() <= FRAME_SLACK
    };
    let mut found = frames.iter().enumerate().filter(|(_, frame)| close(frame)).map(|(index, _)| index);
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// The primary screen's height, where the session's coordinates need it.
pub fn primary_screen_height() -> Option<f64> {
    platform::primary_screen_height()
}

/// An egui window rect (top-left origin, points) as the session stores it:
/// Cocoa's bottom-left origin when the primary screen's height is known
/// (`flip`), as Swift writes `NSWindow.frame`; else as is.
pub fn to_session(rect: egui::Rect, flip: Option<f64>) -> [f64; 4] {
    let (x, top) = (f64::from(rect.min.x), f64::from(rect.min.y));
    let (width, height) = (f64::from(rect.width()), f64::from(rect.height()));
    let y = flip.map_or(top, |screen| screen - (top + height));
    [x, y, width, height]
}

/// [`to_session`] reversed: a session frame as an egui window rect.
pub fn from_session(frame: [f64; 4], flip: Option<f64>) -> egui::Rect {
    let [x, y, width, height] = frame;
    let top = flip.map_or(y, |screen| screen - (y + height));
    egui::Rect::from_min_size(egui::pos2(x as f32, top as f32), egui::vec2(width as f32, height as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_viewport_matches_the_one_window_at_its_frame() {
        let at = |x: f32, y: f32| egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(800.0, 600.0));
        let frames = [at(0.0, 0.0), at(100.0, 50.0), at(300.0, 50.0)];
        assert_eq!(matching(at(100.5, 51.0), &frames), Some(1));
        assert_eq!(matching(at(200.0, 50.0), &frames), None);
        // Two windows at one frame: neither is taken for sure.
        assert_eq!(matching(at(0.0, 0.0), &[at(0.0, 0.0), at(1.0, 0.0)]), None);
        assert_eq!(matching(at(0.0, 0.0), &[]), None);
    }

    #[test]
    fn session_frames_use_cocoa_coordinates() {
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(800.0, 600.0));
        // A 1000pt high primary screen: the window's bottom is 650pt down,
        // 350pt up from the bottom edge.
        assert_eq!(to_session(rect, Some(1000.0)), [100.0, 350.0, 800.0, 600.0]);
        assert_eq!(from_session([100.0, 350.0, 800.0, 600.0], Some(1000.0)), rect);
        assert_eq!(to_session(rect, None), [100.0, 50.0, 800.0, 600.0]);
        assert_eq!(from_session(to_session(rect, None), None), rect);
    }
}
