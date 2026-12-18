//! Windows and overlays: settings, palette, review, timeline, about.
//!
//! A window draws inside the main window by default (`egui::Window`,
//! `egui::Modal`). One that returns [`Window::native`] gets its own OS
//! window instead: the host opens an egui viewport with the frame the OS
//! expects and calls [`Window::show_native`] in it each frame.

use crate::context::PluginContext;

/// How a native window opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NativeWindow {
    /// The size it opens at, in points.
    pub size: [f32; 2],
    /// The smallest it can be resized to.
    pub min_size: [f32; 2],
    /// Whether the user can resize it.
    pub resizable: bool,
}

impl NativeWindow {
    pub fn new(size: [f32; 2], min_size: [f32; 2]) -> Self {
        Self { size, min_size, resizable: true }
    }
}

/// What the host tells a native window's content about the OS frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NativeFrame {
    /// The title bar band at the top the content draws under (macOS: a
    /// transparent title bar with the window buttons); 0 when the OS draws
    /// its own title bar. The host makes it drag the window.
    pub title_bar: f32,
    /// Room the window buttons take on the left of that band.
    pub leading_inset: f32,
    /// How opaque the window background may be: below 1 a system blur
    /// (macOS vibrancy, Windows Mica) sits behind the window and shows
    /// through the backdrop. 1 is opaque.
    pub backdrop_alpha: f32,
    /// How opaque a sidebar or bar fill may be over that backdrop.
    pub island_alpha: f32,
}

impl Default for NativeFrame {
    /// No title bar band, opaque.
    fn default() -> Self {
        Self { title_bar: 0.0, leading_inset: 0.0, backdrop_alpha: 1.0, island_alpha: 1.0 }
    }
}

impl NativeFrame {
    /// Whether the desktop shows through the backdrop.
    pub fn translucent(&self) -> bool {
        self.backdrop_alpha < 1.0
    }
}

pub trait Window {
    /// Stable id, what [`crate::Host::open_window`] takes.
    fn id(&self) -> &'static str;

    fn title(&self) -> &'static str;

    /// A command title that opens it from the palette; `None`: not listed.
    fn command_title(&self) -> Option<&'static str> {
        Some(self.title())
    }

    /// The shortcut that opens it ([`crate::Shortcut`] syntax).
    fn shortcut(&self) -> Option<&'static str> {
        None
    }

    /// The menu its command appears under; `None`: palette only.
    fn menu(&self) -> Option<&'static str> {
        None
    }

    /// `Some`: the window opens as its own OS window, drawn by
    /// [`Window::show_native`]; `show` is not called. Opening it again
    /// focuses it; Cmd/Ctrl+W and the close button close it.
    fn native(&self) -> Option<NativeWindow> {
        None
    }

    /// `true`: the window opens as a tab in the workspace (an "island"), in
    /// a new split beside the focused pane, instead of an OS window.
    /// [`Window::show_native`] draws it there with no title bar band and a
    /// clear backdrop. Opening it again focuses its tab; closing the tab
    /// closes it. Needs [`Window::native`].
    fn island(&self) -> bool {
        false
    }

    /// The icon of its island tab (an SF Symbol or Lucide name).
    fn icon(&self) -> &'static str {
        "macwindow"
    }

    /// Makes the window show `page`, a part of it it names itself (a
    /// settings section, say): called before it opens, or while it is open.
    fn open_page(&mut self, _page: &str) {}

    /// Called when the window is opened, before its first `show`.
    fn opened(&mut self, _cx: &mut PluginContext) {}

    /// Draws the window for one frame. Set `*open = false` to close it. Use
    /// `egui::Window`, `egui::Modal` or a viewport, as the window needs.
    fn show(&mut self, _ctx: &egui::Context, _open: &mut bool, _cx: &mut PluginContext) {}

    /// Draws a native window's content for one frame: `ui` fills the OS
    /// window (use `egui::Panel` / `egui::CentralPanel` on it). Set
    /// `*open = false` to close it.
    fn show_native(&mut self, _ui: &mut egui::Ui, _frame: NativeFrame, _open: &mut bool, _cx: &mut PluginContext) {}
}

/// How the host frames native windows on its OS; see
/// [`crate::Registry::set_native_chrome`].
#[derive(Clone, Copy, Debug)]
pub struct NativeChrome {
    /// The title bar band, as the windows' content sees it.
    pub frame: NativeFrame,
    /// Adds the OS frame (title bar style, decorations) to a window's viewport.
    pub style: fn(egui::ViewportBuilder) -> egui::ViewportBuilder,
    /// Makes `rect` (the title bar band) move and zoom the window. Called
    /// before the content draws, so widgets over the band take its clicks.
    pub drag: fn(&mut egui::Ui, egui::Rect),
}

/// The chrome the host set last, for windows the registry does not own
/// (dialogs, see [`crate::ui::Dialog`]).
static CHROME: std::sync::RwLock<Option<NativeChrome>> = std::sync::RwLock::new(None);

impl NativeChrome {
    /// The chrome the host set with [`crate::Registry::set_native_chrome`],
    /// or the default.
    pub fn current() -> Self {
        CHROME.read().ok().and_then(|chrome| *chrome).unwrap_or_default()
    }

    pub(crate) fn install(self) {
        if let Ok(mut chrome) = CHROME.write() {
            *chrome = Some(self);
        }
    }
}

impl Default for NativeChrome {
    /// The OS draws the title bar; nothing to add.
    fn default() -> Self {
        Self { frame: NativeFrame::default(), style: |builder| builder, drag: |_, _| {} }
    }
}

/// The viewport of native window `id`.
pub fn viewport_id(id: &str) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("boo-window", id))
}

/// Draws `window` in its own viewport for one frame. Returns whether it
/// stays open: false after its close button, Cmd/Ctrl+W, or `show_native`
/// closing it.
pub(crate) fn show_native(
    ctx: &egui::Context,
    window: &mut dyn Window,
    spec: NativeWindow,
    chrome: NativeChrome,
    frame: NativeFrame,
    raise: bool,
    cx: &mut PluginContext,
) -> bool {
    let builder = (chrome.style)(
        egui::ViewportBuilder::default()
            .with_title(window.title())
            .with_inner_size(spec.size)
            .with_min_inner_size(spec.min_size)
            .with_resizable(spec.resizable),
    );
    ctx.show_viewport_immediate(viewport_id(window.id()), builder, |ui, class| {
        let ctx = ui.ctx().clone();
        if raise {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        let close = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::W);
        let mut open = !ui.input_mut(|i| i.consume_shortcut(&close));
        open &= !ctx.input(|i| i.viewport().close_requested());
        // Embedded (a backend without multiple windows, or tests): egui's
        // own window frame, no title bar band.
        let frame = if class == egui::ViewportClass::EmbeddedWindow { NativeFrame::default() } else { frame };
        if frame.title_bar > 0.0 {
            let full = ui.max_rect();
            (chrome.drag)(ui, egui::Rect::from_min_size(full.min, egui::vec2(full.width(), frame.title_bar)));
        }
        window.show_native(ui, frame, &mut open, cx);
        if class != egui::ViewportClass::EmbeddedWindow {
            // A context menu of this window, where no native one exists.
            crate::menu::popup::draw(&ctx);
        }
        open
    })
}
