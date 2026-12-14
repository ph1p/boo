//! The app icon: the `appIcon` setting's style, in the Dock on macOS and on
//! the window elsewhere. Without one eframe puts the egui logo there, over
//! the app bundle's icon. The images keep the margin macOS draws its icons
//! with; elsewhere the window gets the Linux icon.

use std::cell::Cell;

use boo_core::settings::AppIconStyle;
use eframe::egui;

/// The window icon of a new viewport: the Linux icon, or on macOS the
/// default style (the Dock follows the setting through [`sync`]).
pub fn window_icon() -> Option<egui::IconData> {
    let png: &[u8] = if cfg!(target_os = "macos") {
        png(AppIconStyle::Dark)
    } else {
        include_bytes!("../../../../packaging/linux/icons/hicolor/256x256/apps/boo.png")
    };
    eframe::icon_data::from_png_bytes(png).ok()
}

/// The image of `style`: a 512 px PNG with the macOS icon margin.
pub fn png(style: AppIconStyle) -> &'static [u8] {
    match style {
        AppIconStyle::Dark => include_bytes!("../../assets/app-icon/dark.png"),
        AppIconStyle::Light => include_bytes!("../../assets/app-icon/light.png"),
        AppIconStyle::Orange => include_bytes!("../../assets/app-icon/orange.png"),
        AppIconStyle::Yellow => include_bytes!("../../assets/app-icon/yellow.png"),
        AppIconStyle::Blue => include_bytes!("../../assets/app-icon/blue.png"),
    }
}

thread_local! {
    /// The style the Dock shows, once set.
    static SHOWN: Cell<Option<AppIconStyle>> = const { Cell::new(None) };
}

/// Shows `style` in the Dock when it changed (macOS; a no-op elsewhere).
/// Call every frame from the main thread: eframe sets its own icon before
/// the first frame, and the setting can change at any time.
pub fn sync(style: AppIconStyle) {
    if SHOWN.with(Cell::get) == Some(style) {
        return;
    }
    if set_dock_icon(png(style)) {
        SHOWN.with(|shown| shown.set(Some(style)));
    }
}

#[cfg(target_os = "macos")]
fn set_dock_icon(png: &[u8]) -> bool {
    use objc2::{AnyThread as _, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let Some(mtm) = MainThreadMarker::new() else { return false };
    let data = NSData::with_bytes(png);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else { return false };
    // SAFETY: on the main thread (`mtm`), with an image AppKit made.
    unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&image)) };
    true
}

#[cfg(not(target_os = "macos"))]
fn set_dock_icon(_png: &[u8]) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_style_has_a_decodable_image() {
        for style in
            [AppIconStyle::Dark, AppIconStyle::Light, AppIconStyle::Orange, AppIconStyle::Yellow, AppIconStyle::Blue]
        {
            let icon = eframe::icon_data::from_png_bytes(png(style)).expect("png");
            assert_eq!((icon.width, icon.height), (512, 512));
        }
        assert!(window_icon().is_some());
    }
}
