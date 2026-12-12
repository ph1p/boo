//! The dock icon's badge: a count of agents waiting for the user.

/// Shows `count` on the dock icon (macOS); 0 clears it. Main thread only.
/// A no-op elsewhere.
pub fn set_badge(count: usize) {
    #[cfg(target_os = "macos")]
    {
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSApplication;
        use objc2_foundation::NSString;

        let Some(mtm) = MainThreadMarker::new() else { return };
        let tile = NSApplication::sharedApplication(mtm).dockTile();
        if count == 0 {
            tile.setBadgeLabel(None);
        } else {
            tile.setBadgeLabel(Some(&NSString::from_str(&count.to_string())));
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = count;
}
