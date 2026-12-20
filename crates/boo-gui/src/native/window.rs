//! The window frame each OS expects.
//!
//! On macOS the content fills the whole window, the title bar is transparent
//! and the title hidden. The top bar draws under the traffic lights, leaves them
//! [`TRAFFIC_LIGHT_INSET`] on its left, and moves the window: a drag on its
//! empty space moves it, a double click zooms (or minimizes, per the
//! system's "double-click a window's title bar" setting).
//!
//! Windows and Linux keep the native title bar and borders.
//!
//! With the `vibrancy` feature the main window gets a surface with an alpha
//! channel, so the window material can show through the chrome; see
//! [`super::vibrancy`]. Without it the window stays opaque on every OS.

use std::sync::OnceLock;

use eframe::egui::{self, Rect, Sense, ViewportBuilder, ViewportCommand};

use super::fonts::Os;
use crate::chrome::{ChromeAction, Cx, Part, Slot};
use crate::plugin_host::PluginHost;

/// Room left of the top bar's content for the close, minimize and zoom
/// buttons.
pub const TRAFFIC_LIGHT_INSET: f32 = 78.0;
/// A standard macOS title bar's height; the traffic lights center in it.
pub const TITLE_BAR_HEIGHT: f32 = 28.0;
/// Height of the title band of a plugin window (Settings, Agents, Review):
/// taller than the main window's bar, with the traffic lights centered in it.
pub const NATIVE_TITLE_BAR_HEIGHT: f32 = 40.0;
/// The main window: 1000 x 700 at first, no smaller than 600 x 400.
pub const START_SIZE: [f32; 2] = [1000.0, 700.0];
pub const MIN_SIZE: [f32; 2] = [600.0, 400.0];

/// Whether the app draws the title bar area itself (macOS only).
pub fn custom_title_bar() -> bool {
    custom_title_bar_on(Os::current())
}

fn custom_title_bar_on(os: Os) -> bool {
    os == Os::MacOs
}

/// The main window's viewport for this OS.
pub fn viewport(title: &str) -> ViewportBuilder {
    let mut builder =
        ViewportBuilder::default().with_title(title).with_inner_size(START_SIZE).with_min_inner_size(MIN_SIZE);
    if let Some(icon) = super::app_icon::window_icon() {
        builder = builder.with_icon(icon);
    }
    let builder = frame(builder, Os::current());
    // The window (and its wgpu surface alpha mode) is set up at creation, so ask for it
    // whatever the setting: an opaque material clears to an opaque color.
    if super::vibrancy::Backend::current().transparent_surface() {
        builder.with_transparent(true)
    } else {
        builder
    }
}

/// `builder` with the window frame `os` expects.
pub fn frame(builder: ViewportBuilder, os: Os) -> ViewportBuilder {
    if custom_title_bar_on(os) {
        builder
            .with_fullsize_content_view(true)
            // `titlebar_shown(false)` is winit's transparent title bar: the
            // traffic lights stay, the bar's background goes.
            .with_titlebar_shown(false)
            .with_title_shown(false)
            // Only the top bar moves the window, as in Swift (`isMovable = false`
            // there, with the bar calling `performDrag`). Not movable by
            // background is not enough: see `hold_still`.
            .with_movable_by_background(false)
    } else {
        builder.with_decorations(true)
    }
}

/// Keeps AppKit from moving the main window on its own
/// (`isMovable = false`). Under a transparent title bar with full-size content,
/// AppKit treats a press in the title bar band (the top 28pt) as a window
/// drag whenever the view under it does not refuse `mouseDownCanMoveWindow`,
/// and winit's view does not: dragging a workspace pill moved the window
/// before egui saw a drag. Only [`DragArea`] moves the window then, from the
/// bar's empty space. Call once a frame with the main window: winit makes
/// the window movable again when it leaves simple full screen.
///
/// It also centers the traffic lights in the top bar last recorded with
/// [`set_header`] for `viewport`.
pub fn hold_still(ctx: &egui::Context, viewport: egui::ViewportId, window: &impl raw_window_handle::HasWindowHandle) {
    #[cfg(target_os = "macos")]
    if custom_title_bar() {
        mac::hold_still(window);
        let fullscreen = ctx.input_for(viewport, |i| i.viewport().fullscreen.unwrap_or(false));
        let header = header(ctx, viewport).filter(|_| !fullscreen);
        let moved = mac::place_traffic_lights(window, header, ctx.zoom_factor());
        if header.is_some() {
            // The buttons put themselves back when AppKit moves them; a
            // frame soon after a move, focus or size change checks anyway.
            let (focus, size) = ctx.input_for(viewport, |i| {
                let focus = i.raw.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(_)));
                (focus, i.viewport().inner_rect.map(|r| r.size()))
            });
            let key = egui::Id::unique("boo.traffic-lights.size").with(viewport);
            let resized = ctx.data_mut(|d| {
                let last = d.get_temp::<Option<egui::Vec2>>(key);
                d.insert_temp(key, size);
                last != Some(size)
            });
            let changed = focus || resized;
            if moved || changed {
                ctx.request_repaint_after_for(std::time::Duration::from_millis(50), viewport);
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (ctx, viewport, window);
}

/// Sets `viewport`'s window title. On macOS with the custom title bar it
/// goes to AppKit directly and the traffic lights are put back in the same
/// turn: a new title lays the title bar out again, which puts the zoom
/// button back at AppKit's spot, and waiting for the next frame showed it
/// there. Agent tabs retitle often (a spinner), so it flickered.
pub fn set_title(ctx: &egui::Context, window: Option<&dyn raw_window_handle::HasWindowHandle>, title: &str) {
    #[cfg(target_os = "macos")]
    if custom_title_bar() && window.is_some_and(|window| mac::set_title(window, title)) {
        return;
    }
    let _ = window;
    ctx.send_viewport_cmd(ViewportCommand::Title(title.to_string()));
}

fn header_key(viewport: egui::ViewportId) -> egui::Id {
    egui::Id::unique("boo.header-rect").with(viewport)
}

/// Records where `viewport`'s top bar landed this frame.
pub fn set_header(ctx: &egui::Context, viewport: egui::ViewportId, header: Rect) {
    ctx.data_mut(|data| data.insert_temp(header_key(viewport), header));
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn header(ctx: &egui::Context, viewport: egui::ViewportId) -> Option<Rect> {
    ctx.data(|data| data.get_temp(header_key(viewport)))
}

/// Where the close button's top-left goes for a top bar `header` (points
/// from the content's top-left):
/// centered on the bar's height and inset from its left edge by the same
/// margin. `button` is the button's size.
pub fn traffic_light_origin(header: Rect, button: egui::Vec2) -> egui::Pos2 {
    let inset = ((header.height() - button.y) / 2.0).max(0.0);
    egui::pos2(header.left() + inset, header.center().y - button.y / 2.0)
}

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2::rc::{Retained, Weak};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, MainThreadMarker};
    use objc2_app_kit::{NSButton, NSView, NSWindow, NSWindowButton};
    use objc2_foundation::{NSObject, NSPoint, NSString};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    pub fn hold_still(window: &impl HasWindowHandle) {
        if MainThreadMarker::new().is_none() {
            return;
        }
        let Ok(handle) = window.window_handle() else { return };
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return };
        // SAFETY: the handle is winit's live content view, borrowed for this
        // call on the main thread.
        let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
        if let Some(window) = view.window() {
            if window.isMovable() {
                window.setMovable(false);
            }
        }
    }

    /// Moves the close, minimize and zoom buttons so they center in the top
    /// bar `header` (egui points, times `zoom` for AppKit points), keeping
    /// AppKit's spacing. AppKit lays them out again on its own (focus, size
    /// and title changes), so each button, and the window on resize, reports
    /// the change and they are put back at once, before the window draws: waiting for the next
    /// frame showed them at AppKit's spot for a frame or two. `None` (full
    /// screen) leaves them where AppKit puts them.
    /// Returns whether the buttons had to move.
    pub fn place_traffic_lights(window: &impl HasWindowHandle, header: Option<egui::Rect>, zoom: f32) -> bool {
        if MainThreadMarker::new().is_none() {
            return false;
        }
        let Ok(handle) = window.window_handle() else { return false };
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return false };
        // SAFETY: as in `hold_still`.
        let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
        let Some(window) = view.window() else { return false };
        let key = Retained::as_ptr(&window) as usize;
        let buttons = buttons(&window);
        LIGHTS.with(|lights| {
            let mut lights = lights.borrow_mut();
            // Windows that closed take their observers with them.
            lights.retain(|_, entry| {
                let live = entry.view.load().is_some();
                if !live {
                    entry.unobserve();
                }
                live
            });
            let entry = lights.entry(key).or_insert_with(|| Lights::new(view));
            entry.target = header.map(|h| (h, zoom));
            let ids = buttons.as_ref().map(|b| b.each_ref().map(|b| Retained::as_ptr(b) as usize));
            if entry.buttons != ids {
                entry.unobserve();
                entry.buttons = ids;
                if let Some(buttons) = &buttons {
                    // AppKit's own layout: the buttons have not been moved yet.
                    let close = buttons[0].frame().origin;
                    entry.offsets = buttons.each_ref().map(|b| {
                        let origin = b.frame().origin;
                        (origin.x - close.x, origin.y - close.y)
                    });
                    entry.observers =
                        buttons.iter().filter_map(|b| observe(b, "NSViewFrameDidChangeNotification", key)).collect();
                    entry.observers.extend(observe(&window, "NSWindowDidResizeNotification", key));
                }
            }
        });
        place(key)
    }

    /// Per window: where its buttons go and the observers that keep them there.
    struct Lights {
        view: Weak<NSView>,
        target: Option<(egui::Rect, f32)>,
        buttons: Option<[usize; 3]>,
        /// Each button's origin relative to the close button, as AppKit spaces them.
        offsets: [(f64, f64); 3],
        observers: Vec<Retained<AnyObject>>,
    }

    impl Lights {
        fn new(view: &NSView) -> Self {
            Self { view: Weak::new(view), target: None, buttons: None, offsets: [(0.0, 0.0); 3], observers: Vec::new() }
        }

        fn unobserve(&mut self) {
            for observer in self.observers.drain(..) {
                // SAFETY: removing an observer this module added, on the main thread.
                unsafe {
                    let center: Retained<AnyObject> = msg_send![class!(NSNotificationCenter), defaultCenter];
                    let _: () = msg_send![&center, removeObserver: &*observer];
                }
            }
        }
    }

    thread_local! {
        static LIGHTS: RefCell<HashMap<usize, Lights>> = RefCell::new(HashMap::new());
        /// Inside `place`: the moves it makes report back, and need nothing.
        static PLACING: Cell<bool> = const { Cell::new(false) };
    }

    fn buttons(window: &NSWindow) -> Option<[Retained<NSButton>; 3]> {
        Some([
            window.standardWindowButton(NSWindowButton::CloseButton)?,
            window.standardWindowButton(NSWindowButton::MiniaturizeButton)?,
            window.standardWindowButton(NSWindowButton::ZoomButton)?,
        ])
    }

    /// Calls `place` for window `key` whenever `object` posts notification
    /// `name`, and once more on the next turn of the run loop. A frame
    /// change alone is not enough: in a live resize AppKit moves the zoom
    /// button back again without reporting it, so the window's own resize
    /// notification and a deferred pass put it back too.
    fn observe(object: &NSObject, name: &str, key: usize) -> Option<Retained<AnyObject>> {
        if let Some(view) = object.downcast_ref::<NSView>() {
            view.setPostsFrameChangedNotifications(true);
        }
        let name = NSString::from_str(name);
        let block = RcBlock::new(move |_note: NonNull<AnyObject>| {
            place(key);
            let later = RcBlock::new(move || {
                place(key);
            });
            // SAFETY: a documented NSRunLoop call on the main thread; the
            // run loop copies the block.
            unsafe {
                let run_loop: Retained<AnyObject> = msg_send![class!(NSRunLoop), mainRunLoop];
                let _: () = msg_send![&run_loop, performBlock: &*later];
            }
        });
        // SAFETY: a documented NSNotificationCenter call on the main thread;
        // the block lives as long as the observer the center returns.
        unsafe {
            let center: Retained<AnyObject> = msg_send![class!(NSNotificationCenter), defaultCenter];
            let queue: *const AnyObject = std::ptr::null();
            msg_send![&center, addObserverForName: &*name, object: object, queue: queue, usingBlock: &*block]
        }
    }

    /// Retitles the window and lays its title bar out now, then puts the
    /// buttons back before the window draws. Returns whether it could.
    pub fn set_title(window: &dyn HasWindowHandle, title: &str) -> bool {
        if MainThreadMarker::new().is_none() {
            return false;
        }
        let Ok(handle) = window.window_handle() else { return false };
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return false };
        // SAFETY: as in `hold_still`.
        let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
        let Some(window) = view.window() else { return false };
        window.setTitle(&NSString::from_str(title));
        // SAFETY: a documented NSWindow call on the main thread.
        unsafe {
            let _: () = msg_send![&window, layoutIfNeeded];
        }
        place(Retained::as_ptr(&window) as usize);
        true
    }

    /// Puts window `key`'s buttons where its last target says.
    fn place(key: usize) -> bool {
        if PLACING.with(|p| p.replace(true)) {
            return false;
        }
        let moved = place_now(key);
        PLACING.with(|p| p.set(false));
        moved
    }

    fn place_now(key: usize) -> bool {
        let Some((view, (header, zoom), offsets)) = LIGHTS.with(|lights| {
            let lights = lights.borrow();
            let entry = lights.get(&key)?;
            Some((entry.view.load()?, entry.target?, entry.offsets))
        }) else {
            return false;
        };
        let Some(window) = view.window() else { return false };
        let Some(buttons) = buttons(&window) else { return false };
        // SAFETY: reading the button's superview on the main thread.
        let Some(parent) = (unsafe { buttons[0].superview() }) else { return false };
        let frame = buttons[0].frame();
        let size = egui::vec2(frame.size.width as f32, frame.size.height as f32);
        let header = egui::Rect::from_min_max(header.min * zoom, header.max * zoom);
        let top_left = super::traffic_light_origin(header, size);
        // Measured from the buttons' own parent, the title bar view pinned to
        // the window's top-left, not through the content view: in a live
        // resize the two change size at different moments, and a conversion
        // through the content view put the buttons off by the difference.
        let bounds = parent.bounds();
        let y = if parent.isFlipped() {
            bounds.origin.y + f64::from(top_left.y)
        } else {
            bounds.origin.y + bounds.size.height - f64::from(top_left.y) - frame.size.height
        };
        let close = NSPoint::new(bounds.origin.x + f64::from(top_left.x), y);
        let mut moved = false;
        for (button, (dx, dy)) in buttons.iter().zip(offsets) {
            let target = NSPoint::new(close.x + dx, close.y + dy);
            let origin = button.frame().origin;
            if (target.x - origin.x).abs() >= 0.5 || (target.y - origin.y).abs() >= 0.5 {
                button.setFrameOrigin(target);
                moved = true;
            }
        }
        moved
    }
}

/// Room the top bar leaves on its left: for the traffic lights on macOS
/// (none in full screen, where they are hidden), for the menu button on
/// Windows, none on Linux.
pub fn leading_inset(ctx: &egui::Context) -> f32 {
    if cfg!(windows) {
        return super::caption::MENU_BUTTON_INSET;
    }
    let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
    if custom_title_bar() && !fullscreen {
        TRAFFIC_LIGHT_INSET
    } else {
        0.0
    }
}

/// What a double click on the title bar does (System Settings → Desktop &
/// Dock → "Double-click a window's title bar to").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoubleClick {
    Zoom,
    Minimize,
    Nothing,
}

impl DoubleClick {
    /// From the `AppleActionOnDoubleClick` global default; unset means zoom.
    pub fn from_default(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("Minimize") => DoubleClick::Minimize,
            Some("None") | Some("Do Nothing") => DoubleClick::Nothing,
            _ => DoubleClick::Zoom,
        }
    }

    /// The user's choice, read once.
    pub fn system() -> Self {
        static CHOICE: OnceLock<DoubleClick> = OnceLock::new();
        *CHOICE.get_or_init(|| {
            let read = boo_core::process::command("defaults")
                .args(["read", "-g", "AppleActionOnDoubleClick"])
                .stderr(std::process::Stdio::null())
                .output()
                .ok()
                .filter(|out| out.status.success())
                .map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
            DoubleClick::from_default(read.as_deref())
        })
    }
}

/// The empty space of a top bar, as the window's drag area. Make it before
/// the bar's widgets, so they take clicks over it; then call [`Self::finish`]
/// with the rects the widgets cover.
pub struct DragArea {
    response: Option<egui::Response>,
}

impl DragArea {
    /// Senses drags and double clicks on `rect`; does nothing outside macOS.
    pub fn new(ui: &mut egui::Ui, rect: Rect, id: egui::Id) -> Self {
        let response = custom_title_bar().then(|| ui.interact(rect, id, Sense::click_and_drag()));
        DragArea { response }
    }

    /// Moves or zooms the window when the press was on none of `occupied`.
    pub fn finish(self, ui: &egui::Ui, occupied: &[Rect]) {
        let Some(response) = self.response else { return };
        let origin = ui.input(|i| i.pointer.press_origin());
        let empty = origin.is_none_or(|pos| !occupied.iter().any(|rect| rect.contains(pos)));
        if !empty {
            return;
        }
        let ctx = ui.ctx();
        if response.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        } else if response.double_clicked() {
            match DoubleClick::system() {
                DoubleClick::Zoom => {
                    let zoomed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(!zoomed));
                }
                DoubleClick::Minimize => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                DoubleClick::Nothing => {}
            }
        }
    }
}

/// An empty title bar strip for builds without the workspace bar: on macOS
/// it keeps the panes out from under the traffic lights and moves the
/// window. Elsewhere it takes no room.
#[derive(Debug, Default)]
pub struct TitleBar;

impl Part for TitleBar {
    fn id(&self) -> &'static str {
        "title-bar"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Top
    }

    fn extent(&self, _cx: &Cx) -> f32 {
        if custom_title_bar() {
            TITLE_BAR_HEIGHT
        } else {
            0.0
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, bar: Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let area = DragArea::new(ui, bar, egui::Id::unique("boo.title-bar"));
        let painter = ui.painter();
        painter.rect_filled(bar, 0.0, cx.tokens.bar);
        painter.hline(bar.x_range(), bar.bottom() - 0.5, egui::Stroke::new(1.0, cx.tokens.border));
        area.finish(ui, &[]);
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_draws_under_a_transparent_title_bar() {
        let mac = frame(ViewportBuilder::default(), Os::MacOs);
        assert_eq!(mac.fullsize_content_view, Some(true));
        assert_eq!(mac.titlebar_shown, Some(false));
        assert_eq!(mac.title_shown, Some(false));
        assert_eq!(mac.movable_by_window_background, Some(false));
        assert_eq!(mac.transparent, None, "the window stays opaque");
    }

    #[test]
    fn windows_and_linux_keep_native_decorations() {
        for os in [Os::Windows, Os::Linux] {
            let builder = frame(ViewportBuilder::default(), os);
            assert_eq!(builder.decorations, Some(true));
            assert_eq!(builder.fullsize_content_view, None);
            assert_eq!(builder.titlebar_shown, None);
            assert!(!custom_title_bar_on(os));
        }
    }

    #[test]
    fn viewport_has_swift_sizes() {
        let builder = viewport("Boo");
        assert_eq!(builder.title.as_deref(), Some("Boo"));
        assert_eq!(builder.inner_size, Some(egui::vec2(1000.0, 700.0)));
        assert_eq!(builder.min_inner_size, Some(egui::vec2(600.0, 400.0)));
    }

    #[test]
    fn double_click_follows_the_system_setting() {
        assert_eq!(DoubleClick::from_default(None), DoubleClick::Zoom);
        assert_eq!(DoubleClick::from_default(Some("Maximize\n")), DoubleClick::Zoom);
        assert_eq!(DoubleClick::from_default(Some("Minimize\n")), DoubleClick::Minimize);
        assert_eq!(DoubleClick::from_default(Some("None")), DoubleClick::Nothing);
        assert_eq!(DoubleClick::from_default(Some("Fill")), DoubleClick::Zoom);
    }

    /// Presses at `from`, drags 40pt right and releases, over a bar with a
    /// [`DragArea`] and a draggable pill on top of it, as the workspace bar
    /// lays them out. Returns whether any frame asked to move the window.
    fn press_drag_moves_window(from: egui::Pos2) -> bool {
        let ctx = egui::Context::default();
        let bar = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 36.0));
        let pill = Rect::from_min_size(egui::pos2(100.0, 4.0), egui::vec2(80.0, 28.0));
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let to = from + egui::vec2(40.0, 0.0);
        let steps = [
            vec![egui::Event::PointerMoved(from)],
            vec![button(from, true)],
            vec![egui::Event::PointerMoved(from + egui::vec2(10.0, 0.0))],
            vec![egui::Event::PointerMoved(to)],
            vec![button(to, false)],
        ];
        let mut moved = false;
        for (frame, events) in steps.into_iter().enumerate() {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))),
                time: Some(frame as f64 * 0.05),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let area = DragArea::new(ui, bar, egui::Id::unique("test-bar"));
                let response = ui.interact(pill, egui::Id::unique("test-pill"), Sense::click_and_drag());
                let _ = response.dragged();
                area.finish(ui, &[pill]);
            });
            output.textures_delta.clear();
            moved |= output
                .viewport_output
                .values()
                .flat_map(|viewport| &viewport.commands)
                .any(|command| matches!(command, ViewportCommand::StartDrag));
        }
        moved
    }

    #[test]
    fn dragging_a_pill_never_moves_the_window() {
        assert!(!press_drag_moves_window(egui::pos2(120.0, 18.0)), "a press on a pill");
        assert_eq!(press_drag_moves_window(egui::pos2(300.0, 18.0)), custom_title_bar(), "a press on empty bar space");
    }

    #[test]
    fn the_inset_holds_the_traffic_lights_or_the_menu_button() {
        let ctx = egui::Context::default();
        let inset = leading_inset(&ctx);
        let expected = if cfg!(windows) {
            crate::native::caption::MENU_BUTTON_INSET
        } else if custom_title_bar() {
            TRAFFIC_LIGHT_INSET
        } else {
            0.0
        };
        assert_eq!(inset, expected);
    }
}
