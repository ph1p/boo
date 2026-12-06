//! The window material: Swift's `WindowMaterial` and `WindowMaterialStyler`.
//!
//! With `windowMaterial` set to Vibrancy the desktop shows through the
//! window background, the sidebar and the bars. Terminals keep the theme's
//! background, at [`material::TERMINAL_OPACITY`] while `translucentTerminals`
//! is on too. Both settings follow live: [`sync`] reads them every frame and
//! adds or removes the native blur when they change.
//!
//! - macOS: an `NSVisualEffectView` (`underWindowBackground`, behind the
//!   window) under egui's transparent surface, in the theme's light or dark
//!   appearance.
//! - Windows: Mica on Windows 11, Acrylic on Windows 10, through the
//!   `window-vibrancy` crate. Without either the window stays opaque.
//! - Linux: no blur. The window is plain translucent when the compositor
//!   allows it, with a stronger tint so the desktop behind stays quiet.
//!
//! The pure part, [`Material`], maps the settings to alphas; the platform
//! part only adds or removes the blur. Without the `vibrancy` feature the
//! window is opaque on every OS.

use boo_app::themes::chrome::material;
use boo_core::settings::{AppSettings, SettingsStore, WindowMaterial};
use eframe::egui::{self, Color32};

use super::fonts::Os;

/// Opacity of the backdrop tint where nothing blurs the desktop (Linux):
/// the unblurred desktop is busy, so more of the theme stays.
pub const PLAIN_BACKDROP_TINT: f32 = 0.85;

/// What the platform puts behind a translucent window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// No translucency: the `vibrancy` feature is off.
    None,
    /// A system blur (macOS vibrancy, Windows Mica or Acrylic).
    Blur,
    /// The desktop, unblurred (Linux, with a compositor).
    Plain,
}

impl Backend {
    /// This build's backend.
    pub fn current() -> Self {
        if cfg!(feature = "vibrancy") {
            Self::for_os(Os::current())
        } else {
            Backend::None
        }
    }

    pub fn for_os(os: Os) -> Self {
        match os {
            Os::MacOs | Os::Windows => Backend::Blur,
            Os::Linux => Backend::Plain,
        }
    }

    /// Whether the window needs a surface with an alpha channel. It is asked
    /// for at start, whatever the setting: the window is created transparent,
    /// and eframe gives its wgpu surface a premultiplied (or postmultiplied)
    /// alpha mode, which an opaque material simply clears to an opaque color.
    pub fn transparent_surface(self) -> bool {
        self != Backend::None
    }
}

/// The window material in effect, from the settings and the backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Material {
    /// The window background, sidebar and bars let the desktop through.
    pub translucent: bool,
    /// The terminals do too (`translucentTerminals`, only with `translucent`).
    pub terminals: bool,
    /// A system blur sits behind the window.
    pub blur: bool,
}

impl Material {
    /// Opaque everywhere: the default, and what an unsupported window gets.
    pub const OPAQUE: Material = Material { translucent: false, terminals: false, blur: false };

    pub fn resolve(window_material: WindowMaterial, translucent_terminals: bool, backend: Backend) -> Self {
        let translucent = window_material.is_translucent() && backend != Backend::None;
        Material {
            translucent,
            terminals: translucent && translucent_terminals,
            blur: translucent && backend == Backend::Blur,
        }
    }

    /// The material these settings select, on this build.
    pub fn of<S: SettingsStore>(settings: &AppSettings<S>) -> Self {
        Self::resolve(settings.window_material(), settings.translucent_terminals(), Backend::current())
    }

    /// Opacity of the theme backdrop behind everything (Swift's `backdropTint`).
    pub fn backdrop_alpha(self) -> f32 {
        match (self.translucent, self.blur) {
            (false, _) => 1.0,
            (true, true) => material::BACKDROP_TINT as f32,
            (true, false) => PLAIN_BACKDROP_TINT,
        }
    }

    /// Opacity of the sidebar's and the bars' own fill, stacked on the
    /// backdrop (Swift's `sidebarTint`).
    pub fn island_alpha(self) -> f32 {
        if self.translucent {
            material::SIDEBAR_TINT as f32
        } else {
            1.0
        }
    }

    /// Opacity of a terminal's default background (Swift's `terminalOpacity`).
    pub fn terminal_alpha(self) -> f32 {
        if self.terminals {
            material::TERMINAL_OPACITY as f32
        } else {
            1.0
        }
    }

    /// The color the frame is cleared to: clear while translucent, so the
    /// material shows where the chrome's fills let it.
    pub fn clear_color(self, opaque: [f32; 4]) -> [f32; 4] {
        if self.translucent {
            [0.0; 4]
        } else {
            opaque
        }
    }
}

/// `color` at `alpha` of its opacity.
pub fn tint(color: Color32, alpha: f32) -> Color32 {
    if alpha >= 1.0 {
        color
    } else {
        color.gamma_multiply(alpha.max(0.0))
    }
}

/// What was last applied to the window, kept in egui's memory.
#[cfg(feature = "vibrancy")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Applied {
    blur: bool,
    dark: bool,
    /// The platform took the blur; when it refused, the window stays opaque.
    ok: bool,
    /// The native window it went to: a viewport that gets a new window
    /// (closed and opened again) gets the blur again.
    window: usize,
}

/// What was applied to the current viewport's window: each window has its
/// own blur.
#[cfg(feature = "vibrancy")]
fn state_id(viewport: egui::ViewportId) -> egui::Id {
    egui::Id::unique("boo.native.vibrancy").with(viewport)
}

/// A number naming `window`'s native window, `0` when there is none.
#[cfg(feature = "vibrancy")]
fn window_key(window: &impl raw_window_handle::HasWindowHandle) -> usize {
    use raw_window_handle::RawWindowHandle;
    match window.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::AppKit(handle)) => handle.ns_view.as_ptr() as usize,
        Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get() as usize,
        _ => 0,
    }
}

/// The material the window shows this frame. Reads the settings, and adds,
/// updates or removes the platform blur when they (or the theme's
/// darkness) changed. Call once a frame in each main window's pass (the
/// current viewport), with its native window.
#[cfg(feature = "vibrancy")]
pub fn sync(ctx: &egui::Context, window: &impl raw_window_handle::HasWindowHandle, wanted: Material) -> Material {
    sync_viewport(ctx, ctx.viewport_id(), window, wanted)
}

/// [`sync`] for `viewport`'s window, from any viewport's pass: the host
/// syncs its plugin windows (Settings) from the root's.
#[cfg(feature = "vibrancy")]
pub fn sync_viewport(
    ctx: &egui::Context,
    viewport: egui::ViewportId,
    window: &impl raw_window_handle::HasWindowHandle,
    wanted: Material,
) -> Material {
    let dark = ctx.global_style().visuals.dark_mode;
    let key = window_key(window);
    let want = (wanted.blur, dark, key);
    let id = state_id(viewport);
    let last: Option<Applied> = ctx.data(|d| d.get_temp(id));
    let applied = match last {
        Some(last) if (last.blur, last.dark, last.window) == want => last,
        _ => {
            let ok = platform::apply(window, wanted.blur, dark);
            let applied = Applied { blur: wanted.blur, dark, ok, window: key };
            ctx.data_mut(|d| d.insert_temp(id, applied));
            applied
        }
    };
    if applied.ok {
        wanted
    } else {
        Material::OPAQUE
    }
}

/// Without the `vibrancy` feature the window stays opaque.
#[cfg(not(feature = "vibrancy"))]
pub fn sync<W>(_ctx: &egui::Context, _window: &W, _wanted: Material) -> Material {
    Material::OPAQUE
}

#[cfg(not(feature = "vibrancy"))]
pub fn sync_viewport<W>(_ctx: &egui::Context, _viewport: egui::ViewportId, _window: &W, _wanted: Material) -> Material {
    Material::OPAQUE
}

#[cfg(all(feature = "vibrancy", target_os = "macos"))]
mod platform {
    //! An `NSVisualEffectView` behind the window's content view, as Swift's
    //! `WindowMaterialStyler.installEffect` adds it. Swift puts it inside the
    //! content view, under the other subviews; here the content view is
    //! winit's view, which draws its own (Metal) layer, and a subview of it would
    //! cover egui's output. So the blur is the content view's sibling, below
    //! it in the window's frame view.

    use std::cell::RefCell;
    use std::collections::HashMap;

    use objc2::rc::Retained;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
        NSAutoresizingMaskOptions, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
        NSVisualEffectView, NSWindowOrderingMode,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    thread_local! {
        /// Each window's blur, by its content view's address.
        static BLUR: RefCell<HashMap<usize, Retained<NSVisualEffectView>>> = RefCell::new(HashMap::new());
    }

    pub fn apply(window: &impl HasWindowHandle, blur: bool, dark: bool) -> bool {
        let handle = window.window_handle().ok().map(|handle| handle.as_raw());
        let Some(RawWindowHandle::AppKit(handle)) = handle else {
            // No window: no blur to take away, none to add.
            return !blur;
        };
        let key = handle.ns_view.as_ptr() as usize;
        if !blur {
            // Only the main thread ever holds a blur to take away.
            if let Some(effect) = BLUR.with_borrow_mut(|blurs| blurs.remove(&key)) {
                effect.removeFromSuperview();
            }
            return true;
        }
        let Some(mtm) = MainThreadMarker::new() else { return false };
        // SAFETY: the handle is a live content view (winit's, or one
        // `os_window` retains), borrowed for this call on the main thread.
        let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
        BLUR.with_borrow_mut(|blurs| {
            // Blurs of closed windows: their frame view let go of them.
            // SAFETY: main thread; the superview is only checked.
            blurs.retain(|_, effect| unsafe { effect.superview() }.is_some());
            // SAFETY: main thread; the frame view outlives this call.
            let Some(host) = (unsafe { view.superview() }) else { return false };
            let effect = blurs.entry(key).or_insert_with(|| {
                let effect = NSVisualEffectView::initWithFrame(mtm.alloc(), view.frame());
                effect.setMaterial(NSVisualEffectMaterial::UnderWindowBackground);
                effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
                // Active when the window is not key too: the inactive material
                // is a flat grey that drops the theme tint.
                effect.setState(NSVisualEffectState::Active);
                effect.setAutoresizingMask(
                    NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
                );
                effect
            });
            // SAFETY: main thread; the superview is only compared, not kept.
            let parent = unsafe { effect.superview() };
            if !parent.is_some_and(|parent| std::ptr::eq(&*parent, &*host)) {
                effect.removeFromSuperview();
                effect.setFrame(view.frame());
                host.addSubview_positioned_relativeTo(effect, NSWindowOrderingMode::Below, Some(view));
            }
            // The blur follows the theme, not the system: a dark theme on a
            // light desktop still gets the dark material.
            // SAFETY: AppKit's appearance name constants are immutable statics.
            let name = unsafe {
                if dark {
                    NSAppearanceNameDarkAqua
                } else {
                    NSAppearanceNameAqua
                }
            };
            effect.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
            true
        })
    }
}

#[cfg(all(feature = "vibrancy", windows))]
mod platform {
    //! Mica on Windows 11, Acrylic on Windows 10 (1809 and later).

    use raw_window_handle::HasWindowHandle;

    pub fn apply(window: &impl HasWindowHandle, blur: bool, dark: bool) -> bool {
        if blur {
            window_vibrancy::apply_mica(window, Some(dark)).is_ok()
                || window_vibrancy::apply_acrylic(window, None).is_ok()
        } else {
            let _ = window_vibrancy::clear_mica(window);
            let _ = window_vibrancy::clear_acrylic(window);
            true
        }
    }
}

#[cfg(all(feature = "vibrancy", not(any(target_os = "macos", windows))))]
mod platform {
    //! No blur: the transparent surface is all there is. Whether the desktop
    //! shows through is the compositor's call.

    pub fn apply(_window: &impl raw_window_handle::HasWindowHandle, _blur: bool, _dark: bool) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_is_opaque_everywhere() {
        for backend in [Backend::None, Backend::Blur, Backend::Plain] {
            for terminals in [false, true] {
                let m = Material::resolve(WindowMaterial::Off, terminals, backend);
                assert_eq!(m, Material::OPAQUE);
                assert_eq!(m.backdrop_alpha(), 1.0);
                assert_eq!(m.island_alpha(), 1.0);
                assert_eq!(m.terminal_alpha(), 1.0);
                assert_eq!(m.clear_color([0.1, 0.2, 0.3, 1.0]), [0.1, 0.2, 0.3, 1.0]);
            }
        }
    }

    #[test]
    fn vibrancy_with_a_blur_uses_swift_tints() {
        let m = Material::resolve(WindowMaterial::Vibrancy, false, Backend::Blur);
        assert!(m.translucent && m.blur && !m.terminals);
        assert_eq!(m.backdrop_alpha(), 0.65);
        assert_eq!(m.island_alpha(), 0.6);
        assert_eq!(m.terminal_alpha(), 1.0, "terminals stay opaque by default");
        assert_eq!(m.clear_color([1.0; 4]), [0.0; 4]);
    }

    #[test]
    fn translucent_terminals_need_the_material() {
        let m = Material::resolve(WindowMaterial::Vibrancy, true, Backend::Blur);
        assert!(m.terminals);
        assert_eq!(m.terminal_alpha(), 0.75);
        assert!(!Material::resolve(WindowMaterial::Off, true, Backend::Blur).terminals);
    }

    #[test]
    fn plain_translucency_tints_more() {
        let m = Material::resolve(WindowMaterial::Vibrancy, true, Backend::Plain);
        assert!(m.translucent && !m.blur && m.terminals);
        assert_eq!(m.backdrop_alpha(), PLAIN_BACKDROP_TINT);
        assert!(
            m.backdrop_alpha() > Material::resolve(WindowMaterial::Vibrancy, false, Backend::Blur).backdrop_alpha()
        );
    }

    #[test]
    fn no_backend_stays_opaque() {
        assert_eq!(Material::resolve(WindowMaterial::Vibrancy, true, Backend::None), Material::OPAQUE);
        assert!(!Backend::None.transparent_surface());
        assert!(Backend::Blur.transparent_surface() && Backend::Plain.transparent_surface());
    }

    #[test]
    fn backends_per_os() {
        assert_eq!(Backend::for_os(Os::MacOs), Backend::Blur);
        assert_eq!(Backend::for_os(Os::Windows), Backend::Blur);
        assert_eq!(Backend::for_os(Os::Linux), Backend::Plain);
        assert_eq!(Backend::current() != Backend::None, cfg!(feature = "vibrancy"));
    }

    #[test]
    fn settings_select_the_material() {
        let mut settings = AppSettings::new(boo_core::settings::MemoryStore::new(), None, "/tmp");
        assert_eq!(Material::of(&settings), Material::OPAQUE);
        settings.set_window_material(WindowMaterial::Vibrancy);
        settings.set_translucent_terminals(true);
        let m = Material::of(&settings);
        assert_eq!(m.translucent, cfg!(feature = "vibrancy"));
        assert_eq!(m.terminals, cfg!(feature = "vibrancy"));
    }

    #[test]
    fn tint_scales_opacity() {
        let c = Color32::from_rgb(200, 100, 50);
        assert_eq!(tint(c, 1.0), c);
        assert_eq!(tint(c, 0.5).a(), 128);
        assert_eq!(tint(c, 0.0), Color32::TRANSPARENT);
    }

    #[cfg(feature = "vibrancy")]
    #[test]
    fn sync_without_a_change_keeps_the_last_result() {
        // A window handle that fails: the platform cannot apply a blur.
        struct NoWindow;
        impl raw_window_handle::HasWindowHandle for NoWindow {
            fn window_handle(&self) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
                Err(raw_window_handle::HandleError::Unavailable)
            }
        }
        let ctx = egui::Context::default();
        assert_eq!(sync(&ctx, &NoWindow, Material::OPAQUE), Material::OPAQUE);
        let wanted = Material::resolve(WindowMaterial::Vibrancy, false, Backend::Plain);
        // Plain translucency asks the platform for no blur, so it holds.
        assert_eq!(sync(&ctx, &NoWindow, wanted), wanted);
    }
}
