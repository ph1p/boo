//! The eframe app: a thin coordinator. It owns the state ([`Model`]), runs the
//! frame loop and calls into the chrome's parts (`crate::chrome`), which draw
//! and answer with [`ChromeAction`]s that this file applies.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use boo_core::content::ContentType;
use boo_core::Id;
use eframe::egui::{self, FontId, Key, Modifiers, ViewportCommand};
use serde_json::json;

use crate::actions;
use crate::chrome::input::{resolve_key, Gate, InputCx, InputRouter};
use crate::chrome::modes::ModeStep;
use crate::chrome::panes::{self, divider_cursor, to_core, to_egui, FloatEdit};
use crate::chrome::{islands, panel_drop, Chrome, ChromeAction, Cx, Keyboard, Model, PaneArea, TermMode, Tokens};
use crate::content_view::{self, Block, Body, EditorView};
use crate::core::GuiCore;
use crate::digits;
use crate::keys::Action;
use crate::layout::{grid_size, CellMetrics};
use crate::palette::Palette;
use crate::plugin_host::PluginHost;
use crate::term_view::{paint, paint_message, TabView, TermStyle};

mod apply;
mod draw;
mod frame;
mod input;
mod run;
mod windows;

use draw::keep_tab_for_terminal;

const FONT_SIZE: f32 = 14.0;
/// How long the window size must stay put before terminals are resized to it.
const WINDOW_RESIZE_SETTLE: std::time::Duration = std::time::Duration::from_millis(100);
pub(crate) const FONT_MIN: f32 = 6.0;
pub(crate) const FONT_MAX: f32 = 72.0;
const FONT_STEP: f32 = 1.0;

/// Key or typed text for the running terminal mode.
enum ModeInput {
    Key(Key, Modifiers),
    /// `bool`: Shift held.
    Text(String, bool),
}

pub struct BooApp {
    core: Arc<GuiCore>,
    /// What the chrome reads; refreshed from the core.
    model: Model,
    /// The parts, tab strip, pane layout and terminal modes.
    chrome: Chrome,
    /// The chrome's colors, from the plugin theme, once a frame.
    tokens: Tokens,
    /// The plugins: sidebar panels, status items, content viewers, windows.
    plugins: PluginHost,
    /// Agent notifications: banner, sound and dock badge.
    notifier: crate::notifications::Notifier,
    input: InputRouter,
    /// Copy mode or quick select, while one runs.
    mode: Option<Box<dyn TermMode>>,
    /// Open editor tabs, by tab; kept across workspace switches so edits survive.
    editors: HashMap<Id, EditorView>,
    /// Parsed Markdown previews, by tab.
    previews: HashMap<Id, Option<(PathBuf, Vec<Block>)>>,
    /// Profile colors and cursors of terminal tabs.
    looks: crate::profile_look::ProfileLooks,
    palette: Palette,
    font: FontId,
    /// The terminal font size from the settings; `font` is this plus zoom.
    font_base: f32,
    title: String,
    closing: bool,
    /// An editor of another window the quit asks about; that window takes the
    /// question in its next pass.
    quit_prompt: Option<Id>,
    /// Clipboard reads (OSC 52) no window asks about yet, oldest first: the
    /// tab and the clipboard text when it was asked. The window that holds
    /// the tab takes the next one in its pass.
    clipboard_reads: std::collections::VecDeque<(Id, Option<String>)>,
    /// SSH hosts that lack Boo Server, to ask about installing it, in order.
    remote_installs: std::collections::VecDeque<String>,
    /// Detached panes' windows and the quick terminal.
    windows: crate::windows::Windows,
    /// The frame-time HUD and `BOO_FRAME_LOG`.
    frame_hud: crate::frame_hud::FrameHud,
    /// The native menu bar (macOS, Windows) and the items chosen in it.
    menu: crate::native::menu::MenuBar,
    /// Right-click menus: native ones kept alive, and their ids.
    context_menus: crate::native::context_menu::ContextMenus,
    /// Live session recordings and their "saved" notice.
    recordings: crate::recording::Recordings,
    /// Undo Close, focus history, Broadcast Input and Pick Pane.
    nav: crate::chrome::nav::Nav,
    /// The workspace list when it sits in a pane of panels, not the sidebar.
    pane_workspaces: crate::chrome::workspace_section::WorkspaceSection,
    /// The main window this pass draws (see `crate::main_windows`).
    window: Option<Id>,
    /// That window is the key window: the menu bar, the palette and the
    /// core's untargeted commands act on it.
    key: bool,
    /// The window size last frame and when it last changed, to hold terminal
    /// resizes while the window edge is dragged.
    window_size: Option<(egui::Vec2, std::time::Instant)>,
    /// This pass draws another main window, not the root viewport.
    secondary: bool,
    /// The other main windows, each in its own viewport.
    main_windows: crate::main_windows::MainWindows,
    /// The system fallback fonts, while a worker still reads them.
    fallback_fonts: Option<std::sync::mpsc::Receiver<egui::FontDefinitions>>,
    /// Frames left to drop measured fonts after the fallbacks went in (egui
    /// takes a new font set in on the next frame).
    font_reset: u8,
}

/// The settings a frame reads, taken in one pass over the core's state.
struct FrameSettings {
    app_font: String,
    font_name: String,
    sidebar_font: boo_core::settings::Font,
    editor_font: boo_core::settings::Font,
    cursor_style: boo_core::settings::CursorStyle,
    cursor_blink: bool,
    font_size: f32,
}

/// Where new shells start when nothing better is known: the launch folder, or home.
pub fn start_folder() -> String {
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).ok();
    let cwd = std::env::current_dir().ok().map(|p| p.to_string_lossy().into_owned());
    match cwd {
        Some(dir) if dir != "/" => dir,
        _ => home.unwrap_or_else(|| ".".to_string()),
    }
}

impl BooApp {
    /// A window on `core` with the standard chrome.
    pub fn new(cc: &eframe::CreationContext<'_>, core: Arc<GuiCore>) -> Self {
        Self::with_chrome(cc, core, Chrome::standard())
    }

    /// A window on `core` with the given chrome: its output and model changes
    /// repaint the window.
    pub fn with_chrome(cc: &eframe::CreationContext<'_>, core: Arc<GuiCore>, chrome: Chrome) -> Self {
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        // The interface size from the first frame on, not one frame late.
        boo_plugin::style::Scale::apply(&cc.egui_ctx, core.read_settings(|s| s.interface_size()));
        // The system appearance from the start; the theme itself follows on
        // the first frame, before the window is shown.
        cc.egui_ctx.set_visuals(match cc.egui_ctx.system_theme() {
            Some(egui::Theme::Light) => egui::Visuals::light(),
            _ => egui::Visuals::dark(),
        });
        // egui's fonts now; the system fallbacks (tens of MB) are read on a
        // worker and join a few frames later.
        crate::fonts::install_base_fonts(&cc.egui_ctx);
        crate::native::text_input::install(&cc.egui_ctx);
        crate::native::clicks::install(&cc.egui_ctx);
        let fallback_fonts = crate::fonts::start_fallbacks(&cc.egui_ctx);
        let ctx = cc.egui_ctx.clone();
        core.set_repaint(move |delay| ctx.request_repaint_after(delay));
        // The settings font fields list every family; scan them early.
        crate::fonts::warm_system_families();
        let plugins = PluginHost::new(crate::plugins::registry(&core));
        let mut app = BooApp {
            core,
            model: Model::new(actions::new_workspace(&start_folder()), start_folder()),
            chrome,
            tokens: Tokens::default(),
            plugins,
            notifier: crate::notifications::Notifier::default(),
            input: InputRouter::default(),
            mode: None,
            editors: HashMap::new(),
            previews: HashMap::new(),
            looks: Default::default(),
            palette: Palette::dark(),
            font: FontId::monospace(FONT_SIZE),
            font_base: FONT_SIZE,
            title: String::new(),
            closing: false,
            quit_prompt: None,
            clipboard_reads: Default::default(),
            remote_installs: Default::default(),
            windows: crate::windows::Windows::default(),
            frame_hud: crate::frame_hud::FrameHud::from_env(),
            menu: crate::native::menu::MenuBar::install(cc),
            context_menus: Default::default(),
            recordings: Default::default(),
            nav: Default::default(),
            pane_workspaces: Default::default(),
            window: None,
            key: true,
            window_size: None,
            secondary: false,
            main_windows: Default::default(),
            fallback_fonts,
            font_reset: 0,
        };
        app.refresh();
        app
    }

    /// Takes the active workspace and its terminals from the core.
    fn refresh(&mut self) {
        let snapshot = self.core.snapshot_of(self.window);
        self.key = snapshot.key;
        let model = &mut self.model;
        if let Some(ws) = snapshot.workspace {
            model.ws = ws;
            self.windows.reduce(&mut model.ws);
        }
        model.views = snapshot.sessions.into_iter().map(|(tab, session)| (tab, TabView::new(session))).collect();
        model.workspaces = snapshot.workspaces;
        model.active = snapshot.active;
        model.sidebar_visible = snapshot.sidebar_visible;
        model.sidebar_width = snapshot.sidebar_width;
        model.sidebar_left = snapshot.sidebar_left;
        model.workspaces_slot = snapshot.workspaces_slot;
        model.default_folder = snapshot.default_folder;
        model.agents = self.core.agent_rows();
        // Focus history and the window count follow the key window only.
        if self.key {
            self.nav.observe(model, &self.core);
        } else {
            model.broadcast = self.nav.members(model);
        }
    }

    /// After a close that went to Recently Closed (`recorded`), toasts
    /// "Closed <name> · Undo", whose button reopens it.
    fn toast_closed(&mut self, recorded: bool) {
        if !recorded {
            return;
        }
        let Some((_, name, _)) = self.core.recently_closed().into_iter().next() else { return };
        self.plugins.toast_with_action(&format!("Closed {name}"), "Undo", Action::UndoClose);
    }

    /// Runs a control command, then shows its result.
    fn control(&mut self, cmd: &str, args: serde_json::Value) {
        self.core.control(cmd, args);
        self.refresh();
    }

    /// The settings this frame needs, read once; the notifier takes its own
    /// from the same pass (`self.secondary` is only known later in the frame,
    /// and an unchanged config costs nothing).
    fn frame_settings(&mut self) -> FrameSettings {
        let notifier = &mut self.notifier;
        self.core.read_settings(|s| {
            notifier.update_config(s);
            FrameSettings {
                app_font: s.effective_app_font_name(),
                font_name: s.font_name(),
                sidebar_font: s.sidebar_font(),
                editor_font: s.editor_font(),
                cursor_style: s.cursor_style(),
                cursor_blink: s.cursor_blink(),
                font_size: s.font_size() as f32,
            }
        })
    }

    fn style(&self, ctx: &egui::Context, cfg: &FrameSettings) -> TermStyle {
        // The interface size zooms the chrome, not the terminal: its font
        // keeps the user's size on screen.
        let size = boo_plugin::style::Scale::unscaled(ctx, self.font.size);
        // The family comes from the settings; the size from zoom and resets.
        let font = FontId::new(size, crate::fonts::terminal_family(ctx, &cfg.font_name));
        // `measure` keeps a bold face only when the family has one.
        let with_bold = true;
        let parts = crate::profile_look::FontParts::measure(ctx, font, with_bold);
        TermStyle {
            font: parts.font,
            bold: parts.bold,
            cell: parts.cell,
            palette: self.palette.clone(),
            text_dy: parts.text_dy,
            pixel: 1.0 / ctx.pixels_per_point(),
            letter_spacing: parts.letter_spacing,
            background_alpha: 1.0,
            cursor_shape: cfg.cursor_style,
            cursor_blink: cfg.cursor_blink,
        }
    }
}

/// Hands the sidebar and editor font settings to the plugins. An empty
/// sidebar name keeps the interface font, at the chosen size.
fn set_user_fonts(ctx: &egui::Context, cfg: &FrameSettings) {
    use boo_plugin::style::{Type, UserFont};
    let sidebar = &cfg.sidebar_font;
    let family = crate::fonts::family_or(ctx, &sidebar.name, &Type::Body.family());
    UserFont::set_sidebar(ctx, Some(FontId::new(sidebar.size as f32, family)));
    let editor = &cfg.editor_font;
    let family = crate::fonts::family_or(ctx, &editor.name, &egui::FontFamily::Monospace);
    UserFont::set_editor(ctx, Some(FontId::new(editor.size as f32, family)));
}
