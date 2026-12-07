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
use crate::keys::{encode_key, Action};
use crate::layout::{grid_size, CellMetrics};
use crate::palette::Palette;
use crate::plugin_host::PluginHost;
use crate::term_view::{paint, paint_message, TabView, TermStyle};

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
    /// Agent notifications: banner, sound, dock badge and ntfy.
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
    title: String,
    closing: bool,
    /// An editor of another window the quit asks about; that window takes the
    /// question in its next pass.
    quit_prompt: Option<Id>,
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
        core.set_repaint(move || ctx.request_repaint());
        // The settings font fields list every family; scan them early.
        crate::fonts::warm_system_families();
        let mut app = BooApp {
            core,
            model: Model::new(actions::new_workspace(&start_folder()), start_folder()),
            chrome,
            tokens: Tokens::default(),
            plugins: PluginHost::new(crate::plugins::registry()),
            notifier: crate::notifications::Notifier::default(),
            input: InputRouter::default(),
            mode: None,
            editors: HashMap::new(),
            previews: HashMap::new(),
            looks: Default::default(),
            palette: Palette::dark(),
            font: FontId::monospace(FONT_SIZE),
            title: String::new(),
            closing: false,
            quit_prompt: None,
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

    /// The editor tab asking to discard its changes, and its name.
    fn discard(&self) -> Option<(Id, String)> {
        self.model.confirm_discard.and_then(|tab| self.editors.get(&tab).map(|editor| (tab, editor.name())))
    }

    /// Closes a tab; the last one closes the window. An editor with unsaved
    /// changes asks first.
    fn close(&mut self, ctx: &egui::Context, tab: Id) {
        // Answered for a quit: the editor goes, then the next one is asked about.
        if self.model.quitting && self.model.confirm_discard == Some(tab) {
            self.model.confirm_discard = None;
            self.model.quitting = false;
            self.editors.remove(&tab);
            self.previews.remove(&tab);
            self.quit_asking(ctx);
            return;
        }
        // Answered for a window close: the editor goes, the window asks about
        // the next one or closes.
        if self.model.closing_window && self.model.confirm_discard == Some(tab) {
            self.model.confirm_discard = None;
            self.editors.remove(&tab);
            self.previews.remove(&tab);
            if let Some(window) = self.window {
                self.close_window_asking(ctx, window);
            }
            return;
        }
        if self.editors.get(&tab).is_some_and(EditorView::dirty) && self.model.confirm_discard != Some(tab) {
            self.model.confirm_discard = Some(tab);
            return;
        }
        self.model.confirm_discard = None;
        self.editors.remove(&tab);
        self.previews.remove(&tab);
        // The window's last tab closes the window; the app's last quits.
        let window = self.window.filter(|id| self.core.window_tab_count(*id) <= 1);
        if let Some(window) = window.filter(|_| self.core.windows().windows.len() > 1) {
            self.core.close_window(window);
            self.refresh();
            return;
        }
        if self.core.tab_count() <= 1 {
            self.quit(ctx);
            return;
        }
        let undoable = self.nav.closing_tab(&self.model, &self.core, tab);
        self.core.keep_for_undo(&undoable);
        self.core.close_tab(tab);
        self.toast_closed(!undoable.is_empty());
        self.refresh();
    }

    /// Closes window `id`, as its close button asks; with an editor holding
    /// unsaved changes in it, asks about that first (Swift's
    /// `confirmUnsavedEditorClose`): Cancel keeps the window open, the other
    /// answers come back through [`Self::close`]. The last window quits
    /// instead, asking about every window's editors ([`Self::quit_asking`]).
    fn close_window_asking(&mut self, ctx: &egui::Context, id: Id) {
        if self.core.windows().windows.len() <= 1 {
            self.model.closing_window = false;
            self.quit_asking(ctx);
            return;
        }
        let dirty = crate::main_windows::unsaved_editor(&self.core.window_tabs(id), |tab| {
            self.editors.get(&tab).is_some_and(EditorView::dirty)
        });
        if let Some(tab) = dirty {
            self.core.focus_tab(tab);
            self.refresh();
            self.model.confirm_discard = Some(tab);
            self.model.closing_window = true;
            ctx.request_repaint();
            return;
        }
        self.model.closing_window = false;
        self.core.close_window(id);
        self.refresh();
    }

    /// Quits, but first asks about the editors with unsaved changes in any
    /// window, one at a time. The editor's workspace is shown first, in its
    /// window. Each Save / Don't Save answer comes back through
    /// [`Self::close`], which asks about the next one and quits after the
    /// last; Cancel stops the quit.
    fn quit_asking(&mut self, ctx: &egui::Context) {
        if self.closing {
            return;
        }
        let windows: Vec<(Id, Vec<Id>)> =
            self.core.windows().windows.iter().map(|w| (w.id, self.core.window_tabs(w.id))).collect();
        let found = crate::main_windows::unsaved_in_windows(&windows, self.window, |tab| {
            self.editors.get(&tab).is_some_and(EditorView::dirty)
        });
        let Some((window, tab)) = found else {
            self.quit(ctx);
            return;
        };
        self.core.focus_tab(tab);
        self.refresh();
        if Some(window) == self.window {
            self.model.confirm_discard = Some(tab);
            self.model.quitting = true;
        } else {
            // Another window's model: its next pass takes the question.
            self.quit_prompt = Some(tab);
        }
        ctx.request_repaint();
    }

    /// Puts a quit question for an editor of this window on its model; runs
    /// in each window's pass.
    fn claim_quit_prompt(&mut self) {
        let Some(tab) = self.quit_prompt else { return };
        let Some(window) = self.window else { return };
        if self.core.window_tabs(window).contains(&tab) {
            self.quit_prompt = None;
            self.model.confirm_discard = Some(tab);
            self.model.quitting = true;
        }
    }

    /// Quits at once, without asking.
    fn quit(&mut self, ctx: &egui::Context) {
        if !self.closing {
            self.closing = true;
            // The root: closing it quits, whichever window asks.
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close);
        }
    }

    /// Swaps the per-window state (see `crate::main_windows`) with `state`.
    fn swap_window(&mut self, state: &mut crate::main_windows::WindowState) {
        std::mem::swap(&mut self.window, &mut state.window);
        std::mem::swap(&mut self.model, &mut state.model);
        std::mem::swap(&mut self.chrome, &mut state.chrome);
        std::mem::swap(&mut self.input, &mut state.input);
        std::mem::swap(&mut self.mode, &mut state.mode);
        std::mem::swap(&mut self.title, &mut state.title);
    }

    /// Matches the viewports to the core's windows (`crate::main_windows`):
    /// the root's window, a viewport for each other one, the key window and
    /// where each window is. Runs in the root pass.
    fn bind_windows(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        use crate::main_windows::{plan, WindowState};
        self.main_windows.os.sync(ctx, frame);
        let mut list = self.core.windows();
        // The root's close button closes its window while others stay; the
        // root then shows another one.
        if !self.closing && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            match self.window {
                Some(id) => self.close_window_asking(ctx, id),
                None => self.quit_asking(ctx),
            }
            list = self.core.windows();
        }
        let ids: Vec<Id> = list.windows.iter().map(|window| window.id).collect();
        let shown: Vec<Id> = self.main_windows.others.iter().map(|other| other.id).collect();
        let plan = plan(&ids, list.active, self.window, &shown);
        if plan.root != self.window {
            // At launch the root only binds; later it takes the window over
            // from its viewport, or starts fresh.
            if self.window.is_some() {
                let adopted = plan.root.and_then(|id| self.main_windows.remove(id));
                let mut state = adopted.unwrap_or_else(|| WindowState::fresh(plan.root));
                self.end_mode();
                self.swap_window(&mut state);
                self.title.clear();
            }
            // The root moves to the window's place: where its viewport was,
            // else its saved frame (at launch, before the window shows).
            let saved = plan.root.and_then(|id| list.windows.iter().find(|window| window.id == id));
            let rect = plan.root.and_then(|id| self.main_windows.rect(id)).or_else(|| {
                let frame = saved.and_then(|window| window.frame)?;
                Some(crate::native::os_window::from_session(frame, crate::native::os_window::primary_screen_height()))
            });
            if let Some(rect) = rect {
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(rect.min));
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(rect.size()));
            }
            if saved.is_some_and(|window| window.full_screen) {
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
            }
            self.window = plan.root;
            self.main_windows.root = plan.root;
            self.refresh();
        }
        for id in &plan.close {
            self.main_windows.remove(*id);
        }
        let key_rect = list.active.and_then(|id| self.main_windows.rect(id));
        for info in list.windows.iter().filter(|window| plan.open.contains(&window.id)) {
            self.main_windows.open(info, key_rect, list.active == Some(info.id));
        }
        self.main_windows.retain(&ids);
        if let Some(id) = self.window {
            let (focused, pressed) = ctx.input(|i| (i.focused, i.pointer.any_pressed()));
            if self.main_windows.activates(egui::ViewportId::ROOT, focused, pressed) && self.core.activate_window(id) {
                self.refresh();
            }
            self.main_windows.record_frame(ctx, &self.core, id);
        }
        let active = if self.key { self.window } else { list.active };
        self.main_windows.follow(ctx, active, self.window);
        for other in &self.main_windows.others {
            if let Some(window) = self.main_windows.os.get(other.viewport) {
                crate::native::window::hold_still(ctx, other.viewport, window);
            }
        }
    }

    /// Draws the other main windows, each in its viewport with its own state
    /// swapped in. Each gets the window material of the settings on its own
    /// native window, opaque until that window is known.
    fn show_main_windows(&mut self, ctx: &egui::Context, mut style: TermStyle) {
        if self.main_windows.others.is_empty() {
            self.main_windows.queued.clear();
            return;
        }
        use crate::native::vibrancy::{self, Material};
        let wanted = self.core.read_settings(Material::of);
        let root_tokens = self.tokens.clone();
        let root_alpha = style.background_alpha;
        let root_key = self.key;
        let mut queued = std::mem::take(&mut self.main_windows.queued);
        let mut others = std::mem::take(&mut self.main_windows.others);
        for other in &mut others {
            self.swap_window(&mut other.state);
            self.secondary = true;
            ctx.show_viewport_immediate(other.viewport, other.builder.clone(), |ui, _| {
                let material = match self.main_windows.os.get(other.viewport) {
                    Some(window) => vibrancy::sync(ui.ctx(), window, wanted),
                    None => Material::OPAQUE,
                };
                self.tokens = Tokens::from_theme(self.plugins.theme()).with_material(material);
                style.background_alpha = material.terminal_alpha();
                self.window_pass(ui, &style, &mut queued);
            });
            self.secondary = false;
            self.swap_window(&mut other.state);
        }
        others.append(&mut self.main_windows.others);
        self.main_windows.others = others;
        self.tokens = root_tokens;
        style.background_alpha = root_alpha;
        self.key = root_key;
    }

    /// One frame of another main window: its close button, the key window,
    /// its input and its chrome.
    fn window_pass(&mut self, ui: &mut egui::Ui, style: &TermStyle, queued: &mut Vec<crate::main_windows::Queued>) {
        use crate::main_windows::Queued;
        let ctx = ui.ctx().clone();
        keep_tab_for_terminal(&ctx);
        let Some(id) = self.window else { return };
        if ctx.input(|i| i.viewport().close_requested()) {
            // Closing a window closes its terminals; the last window quits.
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.close_window_asking(&ctx, id);
            return;
        }
        let (focused, pressed) = ctx.input(|i| (i.focused, i.pointer.any_pressed()));
        if self.main_windows.activates(ctx.viewport_id(), focused, pressed) {
            self.core.activate_window(id);
        }
        self.refresh();
        self.main_windows.record_frame(&ctx, &self.core, id);
        if self.key {
            for item in std::mem::take(queued) {
                match item {
                    Queued::Run(action) => self.run(&ctx, action, Modifiers::NONE),
                    Queued::Menu(command) => self.menu_command(&ctx, command),
                }
            }
        }
        // Menu choices are scoped to this window (`boo_plugin::menu::scoped`).
        if let Some(action) = crate::chrome::pane_menu::take(&ctx) {
            self.apply(&ctx, action);
        }
        self.claim_quit_prompt();
        self.handle_input(&ctx, style.cell);
        self.input.autoscroll(&ctx, &self.model);
        if self.closing {
            return;
        }
        self.draw(ui, style);
        if let Some(action) = crate::chrome::path_drop::update(&ctx, &self.model) {
            self.apply(&ctx, action);
        }
        crate::chrome::pane_menu::open(&ctx, &self.model);
        // The root shows the menu natively; without a native one, this
        // window draws it.
        boo_plugin::menu::popup::draw(&ctx);
        self.divider_feedback(&ctx);
        let title = actions::window_title(&self.model.ws);
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn run(&mut self, ctx: &egui::Context, action: Action, mods: Modifiers) {
        // Find in a browser tab is find in page: the Edit menu owns Cmd+F, so
        // the page's viewer never sees the key itself.
        if action == Action::Find && crate::chrome::find_bar::browser_focused(&self.model) {
            self.apply(ctx, ChromeAction::Command(crate::chrome::find_bar::BROWSER_FIND.to_string()));
            return;
        }
        // A part may claim the action (the find bar takes Find, the folder
        // picker Open Folder).
        let discard = self.discard();
        let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard };
        if self.chrome.on_action(action, &cx) {
            return;
        }
        // A terminal mode: copy mode keeps its cursor when asked again, quick
        // select relabels.
        if let Some(entry) = self.chrome.modes.iter().find(|entry| entry.action == action).copied() {
            if !entry.restarts && self.mode.as_ref().is_some_and(|mode| mode.action() == action) {
                return;
            }
            self.end_mode();
            let tab = self.model.focused_tab();
            self.mode = tab.and_then(|tab| (entry.start)(tab, self.model.views.get(&tab)?));
            return;
        }
        match action {
            Action::NewTab => {
                let cwd = self.model.next_cwd();
                self.control("new_tab", json!({ "cwd": cwd }));
            }
            Action::CloseTab => {
                if let Some(tab) = self.model.focused_tab() {
                    self.close(ctx, tab);
                }
            }
            Action::SplitRight | Action::SplitDown => {
                let direction = if action == Action::SplitRight { "right" } else { "down" };
                let cwd = self.model.next_cwd();
                self.control("split_pane", json!({ "direction": direction, "cwd": cwd }));
            }
            Action::Paste => ctx.send_viewport_cmd(ViewportCommand::RequestPaste),
            Action::NextTab | Action::PreviousTab => {
                self.core.cycle_tab(if action == Action::NextTab { 1 } else { -1 });
                self.refresh();
            }
            Action::Focus(direction) => {
                self.control("focus_pane", json!({ "direction": direction.name() }));
            }
            Action::Copy => {
                let view = self.model.focused_view();
                let selected = self.mode.as_ref().zip(view).and_then(|(mode, view)| mode.selection_text(view));
                if let Some(text) = selected.or_else(|| view.and_then(TabView::selection_text)) {
                    ctx.copy_text(text);
                }
            }
            Action::ScrollPageUp | Action::ScrollPageDown => {
                let Some(view) = self.model.focused_view() else { return };
                let up = action == Action::ScrollPageUp;
                if view.alt_screen() {
                    // A full-screen program has no history here: it gets Shift+PageUp/Down.
                    let key = if up { Key::PageUp } else { Key::PageDown };
                    if let Some(bytes) = encode_key(key, mods, view.key_mode(self.model.mac)) {
                        view.write(&bytes);
                    }
                } else {
                    view.scroll_pages(if up { 1 } else { -1 });
                }
            }
            Action::CloseWindow => {
                if let Some(window) = self.window {
                    self.close_window_asking(ctx, window);
                }
            }
            Action::ScrollToTop => {
                if let Some(view) = self.model.focused_view() {
                    view.scroll_lines(i32::MAX / 2);
                }
            }
            Action::ScrollToBottom => {
                if let Some(view) = self.model.focused_view() {
                    view.with_terminal(|t| t.scroll_to_bottom());
                }
            }
            Action::FontBigger => self.set_font_size(self.font.size + FONT_STEP),
            Action::FontSmaller => self.set_font_size(self.font.size - FONT_STEP),
            Action::FontReset => self.set_font_size(FONT_SIZE),
            Action::NewWorkspace => self.apply(ctx, ChromeAction::NewWorkspace),
            Action::ToggleSidebar => self.control("toggle_sidebar", json!({})),
            Action::WorkspaceBack => {
                let previous = crate::chrome::quick_switcher::previous_workspace(ctx);
                if let Some(index) = previous.and_then(|id| self.model.workspaces.iter().position(|ws| ws.id == id)) {
                    self.apply(ctx, ChromeAction::Switch(index));
                }
            }
            Action::SwitchWorkspace(digit) => {
                if let Some(index) = crate::chrome::workspace_row::strip_target(ctx, &self.model.workspaces, digit) {
                    self.apply(ctx, ChromeAction::Switch(index));
                }
            }
            // Handled by a part or a mode; nothing to do when that part is
            // left out of the build.
            Action::DetachPane => match self.windows.detach(&self.model.ws) {
                Some(pane) => self.control("focus_pane", json!({ "pane_id": pane.to_string() })),
                None => self.refresh(),
            },
            Action::AttachPane => {
                if let Some(tab) = self.windows.attach_last(&self.core) {
                    self.core.focus_tab(tab);
                }
                self.refresh();
            }
            Action::ToggleQuickTerminal => self.windows.toggle_quick_terminal(ctx, &self.core),
            Action::ToggleFrameHud => self.frame_hud.toggle(ctx),
            Action::MoveWorkspace { down } => {
                let count = self.model.workspaces.len();
                if let Some((from, to)) = crate::chrome::quick_switcher::move_target(self.model.active, count, down) {
                    self.apply(
                        ctx,
                        ChromeAction::Workspace(crate::chrome::workspace_ops::WorkspaceOp::Reorder { from, to }),
                    );
                }
            }
            Action::OpenFolder
            | Action::Find
            | Action::CopyMode
            | Action::QuickSelect
            | Action::QuickSwitcher
            | Action::ToggleCheatsheet
            | Action::CycleWorkspaces { .. }
            | Action::Welcome { .. } => {}
            Action::ToggleRecording => self.recordings.toggle(&self.core),
            Action::RecordAllPanes => self.recordings.record_all(&self.core),
            Action::AddRecordingMarker => self.recordings.add_marker(&self.core),
            Action::StopAllRecordings => self.recordings.stop_all(&self.core),
            Action::ShowRecordingsFolder => crate::recording::Recordings::reveal_folder(&self.core),
            Action::NewBrowserTab => {
                let url = boo_core::content::new_tab_url();
                if let Some(tab) = self.core.new_browser_tab(&url) {
                    self.core.focus_tab(tab);
                }
                self.refresh();
            }
            Action::ClosePane => {
                let undoable = self.nav.closing_pane(&self.model, &self.core);
                self.core.keep_for_undo(&undoable);
                self.control("close_pane", json!({}));
                self.toast_closed(!undoable.is_empty());
            }
            Action::NewWindow
            | Action::MoveWorkspaceToNewWindow
            | Action::MergeAllWindows
            | Action::CycleWindows { .. }
            | Action::UndoClose
            | Action::ToggleBroadcast
            | Action::PickPane
            | Action::CyclePanes { .. }
            | Action::StepWorkspace { .. }
            | Action::FocusHistory { .. }
            | Action::SelectTab(_)
            | Action::SaveAsRecipe
            | Action::SaveLayout { .. }
            | Action::ForgetLayout { .. }
            | Action::RevertLayout
            | Action::ToggleOrchestrator
            | Action::BookmarkFolder
            | Action::JumpToBookmark(_) => {
                if self.nav.run(action, &self.model, &self.core, &mut self.plugins, ctx) {
                    self.refresh();
                }
            }
            Action::ZoomPane => self.control("zoom_pane", json!({})),
            Action::EqualizeSplits => self.control("equalize_splits", json!({})),
            Action::FloatPane => self.control("float_pane", json!({})),
            Action::DockPane => self.control("dock_pane", json!({})),
            Action::MinimisePane => self.control("minimise_pane", json!({})),
            Action::RestoreMinimised => self.control("restore_pane", json!({})),
            Action::ToggleFullScreen => {
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!full));
            }
            Action::ClearScreen | Action::ClearScrollback | Action::JumpToPrompt { .. } | Action::CopyLastOutput => {
                if let Some(view) = self.model.focused_view() {
                    view.run_action(ctx, action);
                }
            }
            Action::ToggleSecureKeyboardEntry => {
                self.core.write_settings(|s| s.set_secure_keyboard_entry(!s.secure_keyboard_entry()));
                // Applied now (the menu was just used, so Boo has focus) to
                // ask the system whether another app holds secure input.
                let on = self.core.read_settings(|s| s.secure_keyboard_entry());
                crate::secure_input::sync(on);
                if let Some(text) = crate::secure_input::notice(on, crate::secure_input::enabled()) {
                    self.plugins.toast(text);
                }
            }
        }
    }

    /// Runs an item chosen in the menu bar. An action goes where its shortcut
    /// would: to the focused detached pane or quick terminal, else to this
    /// window, unless a dialog or rename field holds the keyboard here.
    fn menu_command(&mut self, ctx: &egui::Context, command: crate::native::menu::MenuCommand) {
        use crate::native::menu::MenuCommand;
        match command {
            MenuCommand::Action(action) => {
                let focused = ctx
                    .input(|i| i.raw.viewports.iter().find(|(_, info)| info.focused == Some(true)).map(|(id, _)| *id));
                if let Some(viewport) = focused.filter(|id| *id != egui::ViewportId::ROOT) {
                    if crate::windows::view::post_menu_action(ctx, viewport, action) {
                        return;
                    }
                }
                let discard = self.discard();
                let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard };
                let renaming = self.pane_workspaces.renaming();
                if renaming || self.chrome.keyboard(&cx) == Keyboard::Exclusive || self.chrome.modal(&cx) {
                    return;
                }
                self.run(ctx, action, Modifiers::NONE);
            }
            MenuCommand::Command(id) => self.apply(ctx, ChromeAction::Command(id.to_string())),
            MenuCommand::OpenUrl(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
            MenuCommand::Quit => self.quit_asking(ctx),
            MenuCommand::WorkspacesIn(slot) => {
                self.core.write_settings(|s| s.set_workspaces_slot(slot));
                self.refresh();
            }
            MenuCommand::ReopenClosed(place) => {
                if self.core.reopen_closed(place) {
                    self.refresh();
                }
            }
        }
    }

    /// Leaves the running mode; copy mode scrolls back to where it began.
    fn end_mode(&mut self) {
        if let Some(mode) = self.mode.take() {
            if let Some(view) = self.model.views.get(&mode.tab()) {
                mode.end(view);
            }
        }
    }

    /// Runs a key or text in the running mode; when it leaves, copies its text
    /// or types it into the prompt.
    fn mode_input(&mut self, ctx: &egui::Context, input: ModeInput) {
        let Some(mode) = self.mode.as_mut() else { return };
        let Some(view) = self.model.views.get(&mode.tab()).cloned() else {
            self.mode = None;
            return;
        };
        let step = match input {
            ModeInput::Key(key, mods) => mode.key(key, mods, &view),
            ModeInput::Text(text, shift) => mode.text(&text, shift, &view),
        };
        if step == ModeStep::Stay {
            return;
        }
        self.end_mode();
        match step {
            ModeStep::Copy(text) => ctx.copy_text(text),
            ModeStep::Type(text) => view.write_input(text.as_bytes()),
            ModeStep::Stay | ModeStep::Leave => {}
        }
    }

    /// The resize cursor and grip of the divider under the pointer or dragged.
    fn divider_feedback(&self, ctx: &egui::Context) {
        let layout = self.chrome.layout.as_ref();
        divider_cursor(ctx, self.input.divider_direction(ctx, &self.model, layout));
        if let Some((divider, dragging)) = self.input.active_divider(ctx, &self.model, layout) {
            panes::paint_divider_grip(ctx, &divider, dragging, self.tokens.accent_emphasis);
        }
    }

    /// The grid follows on the next frame: `draw` refits every terminal to its pane.
    fn set_font_size(&mut self, size: f32) {
        self.font.size = size.clamp(FONT_MIN, FONT_MAX);
    }

    /// Sends this frame's keyboard, paste, wheel and mouse input to the terminals.
    fn handle_input(&mut self, ctx: &egui::Context, cell: CellMetrics) {
        let (events, focused, time) = ctx.input(|i| (i.events.clone(), i.focused, i.time));
        // Held while any Boo window (detached pane, quick terminal) has focus.
        let active = focused || ctx.input(|i| i.raw.viewports.values().any(|v| v.focused == Some(true)));
        // The root pass sees every viewport; another window's pass leaves it.
        if !self.secondary {
            crate::secure_input::sync(active && self.core.read_settings(|s| s.secure_keyboard_entry()));
        }
        if !focused {
            return;
        }
        if self.mode.as_ref().is_some_and(|mode| self.model.focused_tab() != Some(mode.tab())) {
            self.end_mode();
        }
        let gate = {
            let discard = self.discard();
            let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard };
            let keyboard = self.chrome.keyboard(&cx);
            let modal = self.chrome.modal(&cx);
            Gate {
                // A rename field or a dialog takes the keyboard; dialogs take the mouse too.
                // So does a drag: Escape cancels it instead of reaching a terminal.
                typing: keyboard == Keyboard::Exclusive
                    || self.pane_workspaces.renaming()
                    || modal
                    || crate::chrome::drag::any_active(ctx)
                    || boo_plugin::menu::popup::is_open(ctx),
                modal,
                // A text field (the editor, the find bar) has the keyboard:
                // shortcuts still work, but nothing goes to a terminal.
                widget: ctx.memory(|m| m.focused().is_some()) || keyboard == Keyboard::Field,
            }
        };
        // Pick Pane takes the keyboard until a pane is picked or Escape.
        if self.nav.pick_input(&events, &self.model, &self.core) {
            if !self.nav.picking {
                self.refresh();
            }
            return;
        }
        for event in events {
            let actions = {
                let cx = InputCx {
                    model: &self.model,
                    layout: self.chrome.layout.as_ref(),
                    mode: self.mode.as_deref(),
                    cell,
                    time,
                };
                self.input.event(ctx, event, gate, &cx)
            };
            for action in actions {
                self.apply(ctx, action);
            }
        }
    }

    fn key(&mut self, ctx: &egui::Context, key: Key, physical: Option<Key>, mods: Modifiers, to_terminal: bool) {
        let mac = self.model.mac;
        if let Some(action) = resolve_key(key, physical, mods, mac) {
            // Smart number keys: Cmd+1..9 reach the live level, tabs or
            // workspaces; Cmd+Shift the other one.
            let action = if digits::routes(mods) && crate::keymap::keymap_for(mac).smart_digits() {
                digits::route(action, digits::live())
            } else {
                action
            };
            self.run(ctx, action, mods);
            return;
        }
        if let Some(id) = self.plugins.command_for(key, physical, mods, mac) {
            if self.plugins.run_command(&id, &self.core, ctx).1 {
                self.refresh();
            }
            return;
        }
        if !to_terminal {
            return;
        }
        if self.mode.is_some() {
            self.mode_input(ctx, ModeInput::Key(key, mods));
            return;
        }
        if let Some(view) = self.model.focused_view() {
            if let Some(bytes) = encode_key(key, mods, view.key_mode(mac)) {
                self.model.write_typed(&bytes);
            }
        }
    }

    /// Reads terminal reports into the model (titles, folders, exits), hands
    /// copied text to the clipboard and takes the model as it is now.
    fn sync(&mut self, ctx: &egui::Context) {
        for text in self.core.take_clipboard() {
            // OSC 52 reads stay unanswered: any program, also one behind ssh, could
            // read the clipboard (Alacritty's default is copy-only too), and egui
            // has no synchronous clipboard read to answer from.
            ctx.copy_text(text);
        }
        self.core.tick();
        for link in crate::rule_effects::apply(&self.core, &mut self.plugins) {
            self.open_link(&link);
        }
        if self.core.should_quit() {
            self.quit(ctx);
        }
        self.refresh();
    }

    /// Opens a link clicked in a terminal: in a browser tab beside it, or in
    /// the system browser when `linkOpenMode` asks for that or Boo cannot
    /// embed pages here.
    /// With `autoDetectContentType` on, local images, PDFs, Markdown and
    /// recordings open in a viewer tab instead.
    fn open_link(&mut self, url: &str) {
        use boo_core::settings::LinkOpenMode;
        if self.core.read_settings(|s| s.auto_detect_content_type()) {
            if let Some((kind, path)) = crate::rule_effects::viewer_for(url) {
                if let Some(tab) = self.core.open_tab(kind, &path) {
                    self.core.focus_tab(tab);
                    self.refresh();
                    return;
                }
            }
        }
        let embeds = cfg!(all(feature = "viewer-browser", any(target_os = "macos", windows)));
        let web = url.starts_with("http://") || url.starts_with("https://") || url.starts_with("file://");
        let in_tab = self.core.read_settings(|s| s.link_open_mode()) == LinkOpenMode::BrowserTab;
        if embeds && web && in_tab {
            if let Some(tab) = self.core.new_browser_tab(url) {
                self.core.focus_tab(tab);
                self.refresh();
                return;
            }
        }
        let _ = crate::content_view::open_externally(url);
    }

    /// Runs what a part asked for, in the window it came from. Core actions
    /// act on the key window; one from a part of another window (a drop, a
    /// menu choice, a timer) borrows the key for the action, and gives it
    /// back unless the action moved it.
    fn apply(&mut self, ctx: &egui::Context, action: ChromeAction) {
        let borrowed = self.window.filter(|_| !self.key && !action.acts_locally());
        let Some(here) = borrowed else {
            self.apply_here(ctx, action);
            return;
        };
        let key = self.core.windows().active;
        if self.core.activate_window(here) {
            self.refresh();
        }
        self.apply_here(ctx, action);
        let still_here = self.core.windows().active == Some(here);
        if let Some(key) = key.filter(|key| *key != here && still_here) {
            self.core.activate_window(key);
            self.refresh();
        }
    }

    /// Runs `action` against the core as it is.
    fn apply_here(&mut self, ctx: &egui::Context, action: ChromeAction) {
        match action {
            ChromeAction::Run(action) => self.run(ctx, action, Modifiers::NONE),
            ChromeAction::Command(id) => {
                if self.plugins.run_command(&id, &self.core, ctx).1 {
                    self.refresh();
                }
            }
            ChromeAction::OpenLink(url) => self.open_link(&url),
            ChromeAction::Refresh => self.refresh(),
            ChromeAction::Switch(index) => self.control("switch_workspace", json!({ "index": index })),
            ChromeAction::NewWorkspace => {
                let path = self.model.default_folder.clone();
                self.control("new_workspace", json!({ "path": path }));
            }
            ChromeAction::OpenWorkspace(path) => {
                self.control("new_workspace", json!({ "path": path.to_string_lossy() }));
            }
            ChromeAction::Rename(id, name) => {
                self.core.rename_workspace(id, &name);
                self.refresh();
            }
            ChromeAction::AskClose(id) => self.model.confirm_close = Some(id),
            ChromeAction::Close(id) => {
                self.model.confirm_close = None;
                // Refused for pinned and last workspaces, which offer no close button.
                if self.core.close_workspace(id).is_ok() {
                    self.toast_closed(true);
                }
                self.refresh();
            }
            ChromeAction::CancelClose => self.model.confirm_close = None,
            ChromeAction::JumpTo(tab) => self.control("agent_jump", json!({ "tab_id": tab.to_string() })),
            ChromeAction::SelectTab { pane, index } => {
                self.core.select_tab(pane, index);
                self.refresh();
            }
            ChromeAction::CloseTab(tab) => self.close(ctx, tab),
            ChromeAction::PinIsland { tab, island, slot } => {
                self.plugins.place_island(&self.core, &island, Some(slot));
                // The workspace list back in the column: its slot follows.
                if island == boo_core::sidebar_layout::WORKSPACES {
                    self.core.write_settings(|s| s.set_workspaces_slot(boo_core::settings::WorkspacesSlot::Sidebar));
                }
                self.close(ctx, tab);
                self.refresh();
            }
            ChromeAction::TuckPanel { tab, panel, edge } => {
                if let Some(edge) = edge {
                    crate::chrome::sidebar_edges::dock(&self.core, edge);
                }
                self.plugins.tuck(&self.core, &panel, None);
                self.close(ctx, tab);
                self.refresh();
            }
            ChromeAction::SaveAndClose(tab) => {
                // A failed save keeps the tab open; the editor shows why.
                if self.editors.get_mut(&tab).is_some_and(EditorView::save) {
                    self.close(ctx, tab);
                } else {
                    self.model.confirm_discard = None;
                    self.model.closing_window = false;
                    self.model.quitting = false;
                }
            }
            ChromeAction::DiscardAndClose(tab) => self.close(ctx, tab),
            ChromeAction::CancelDiscard => {
                // Cancel keeps the window open, too.
                self.model.confirm_discard = None;
                self.model.closing_window = false;
                self.model.quitting = false;
            }
            ChromeAction::FocusPane(pane) => self.control("focus_pane", json!({ "pane_id": pane.to_string() })),
            ChromeAction::SetSplitTree(tree) => {
                self.core.set_split_tree(self.windows.restore(tree.clone()));
                self.model.ws.set_split_tree(tree);
            }
            ChromeAction::Key { key, physical, mods, to_terminal } => self.key(ctx, key, physical, mods, to_terminal),
            ChromeAction::ModeText(text, shift) => self.mode_input(ctx, ModeInput::Text(text, shift)),
            ChromeAction::EndMode => self.end_mode(),
            ChromeAction::Tab(op) => {
                // A drop closing its workspace asks first; the dialog sends
                // the same op back once confirmed.
                let confirmed = self.model.confirm_tab_move.take().as_ref() == Some(&op);
                if !confirmed && crate::chrome::tab_ops::closes_workspace(&self.core, &op).is_some() {
                    self.model.confirm_tab_move = Some(op);
                    return;
                }
                for tab in crate::chrome::tab_ops::apply(&self.core, op) {
                    self.close(ctx, tab);
                }
                self.refresh();
            }
            ChromeAction::CancelTabMove => self.model.confirm_tab_move = None,
            ChromeAction::DetachWorkspace { index, frame } => {
                use crate::native::os_window::{primary_screen_height, to_session};
                let frame = to_session(frame, primary_screen_height());
                self.control("move_workspace_to_new_window", serde_json::json!({ "index": index, "frame": frame }));
            }
            ChromeAction::MoveWorkspaceToWindow { index, viewport, at } => {
                let ids: Vec<Id> = self.core.windows().windows.iter().map(|window| window.id).collect();
                let target = crate::main_windows::window_for(viewport, &ids, self.main_windows.root);
                if let Some(target) = target.filter(|target| Some(*target) != self.window) {
                    self.control(
                        "move_workspace_to_window",
                        serde_json::json!({ "index": index, "window": target.to_string(), "at": at }),
                    );
                }
            }
            ChromeAction::Workspace(op) => {
                if crate::chrome::workspace_ops::apply(&self.core, op) {
                    self.refresh();
                }
            }
        }
    }

    /// The width the sidebar folds to with nothing to show (no workspace
    /// section, no panel, no island), and where the switcher shows. A drag
    /// that can land in the column opens it again once the pointer comes
    /// within its width of its edge.
    fn sidebar_fold(&mut self, ctx: &egui::Context, window: egui::Rect) -> Option<f32> {
        let (switcher, fold) = self.plugins.column_fold(&self.core, &self.model.ws);
        self.model.switcher = switcher;
        if self.model.workspaces_slot == boo_core::settings::WorkspacesSlot::Sidebar && !self.model.workspaces_in_pane()
        {
            return None;
        }
        let fold = fold?;
        let reach = self.model.sidebar_width + boo_plugin::style::Space::XL;
        let near = ctx.pointer_latest_pos().is_some_and(|p| {
            if self.model.sidebar_left {
                p.x < window.left() + reach
            } else {
                p.x > window.right() - reach
            }
        });
        let dragging = crate::plugin_host::column_drag(ctx);
        if dragging && !near && self.model.sidebar_visible {
            self.paint_sidebar_reach(ctx, window, reach);
        }
        (!(near && dragging)).then_some(fold)
    }

    /// While something that can land in a folded sidebar drags elsewhere:
    /// where the sidebar opens, a faint zone at its window edge with a bar
    /// on the edge, so the way back is in sight.
    fn paint_sidebar_reach(&self, ctx: &egui::Context, window: egui::Rect, reach: f32) {
        use boo_plugin::style::{Radius, Space};
        let left = self.model.sidebar_left;
        let x = if left { window.left()..=window.left() + reach } else { window.right() - reach..=window.right() };
        // Under the toolbar, clear of the traffic lights, like the edge bands.
        let top = crate::chrome::sidebar_edges::published(ctx).map_or(window.top(), |e| e.area.top().max(window.top()));
        let zone = egui::Rect::from_x_y_ranges(x, top..=window.bottom());
        let accent = self.tokens.accent;
        let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("boo.sidebar.reach"));
        let painter = ctx.layer_painter(layer);
        painter.rect_filled(zone, 0.0, accent.gamma_multiply(0.04));
        let edge = if left { zone.left() + Space::XS } else { zone.right() - Space::XS };
        let bar =
            egui::Rect::from_center_size(egui::pos2(edge, zone.center().y), egui::vec2(Space::XS, zone.height() / 3.0));
        painter.rect_filled(bar, Radius::CONTROL, accent.gamma_multiply(0.6));
        ctx.request_repaint();
    }

    /// Draws the bars and side panels, then the panes, then the overlays.
    fn draw(&mut self, ui: &mut egui::Ui, style: &TermStyle) {
        let ctx = ui.ctx().clone();
        let full = ui.max_rect();
        let painter = ui.painter().clone();
        painter.rect_filled(full, 0.0, self.tokens.window);
        let discard = self.discard();
        let mut actions = Vec::new();

        // Bars and side panels where the island layout puts them; the panes
        // get what is left. Island cards paint first, the parts over them.
        self.model.sidebar_fold = self.sidebar_fold(&ctx, full);
        let prepared = {
            let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
            self.chrome.prepare(&ctx, &cx)
        };
        // A sidebar edge drag re-ratios the split tree: apply that before the
        // layout, so the panes move in the same frame as the sidebar.
        for action in prepared {
            match action {
                ChromeAction::SetSplitTree(_) => self.apply(&ctx, action),
                other => actions.push(other),
            }
        }
        let arranged = {
            let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
            self.chrome.arrange_islands(full, &cx)
        };
        // A part changing size (a sidebar drag or animation) moves the panes
        // every frame: the terminals keep their grids, clipped to the pane,
        // and get one resize when it settles.
        // A window edge drag does the same: hold the grids until the size has
        // been steady for WINDOW_RESIZE_SETTLE, then fit once. A pane layout
        // change at the same window size fits at once.
        let now = std::time::Instant::now();
        let changed_at = match self.window_size {
            Some((size, at)) if size == full.size() => at,
            Some(_) => now,
            None => now.checked_sub(WINDOW_RESIZE_SETTLE).unwrap_or(now),
        };
        self.window_size = Some((full.size(), changed_at));
        let settle_left = WINDOW_RESIZE_SETTLE.saturating_sub(now.duration_since(changed_at));
        let window_resizing = !settle_left.is_zero();
        if window_resizing {
            ctx.request_repaint_after(settle_left);
        }
        let resizing = self.chrome.resizing() || window_resizing;
        let metrics = islands::Metrics::default();
        for (rect, card) in &arranged.cards {
            islands::paint_island(&painter, *rect, &islands::IslandStyle::of(card, &self.tokens, &metrics, false));
        }
        self.model.sidebar_card = arranged.sidebar_card;
        let (rest, pane_card) = (arranged.panes, arranged.pane_card);
        // Where each bar and side panel landed, for overlays that point at them.
        self.model.regions =
            arranged.slots.iter().map(|&(index, rect)| (self.chrome.parts[index].id(), rect)).collect();
        // The traffic lights center in the top bar that holds them.
        // A workspace bar on a side is a column, not a top bar.
        let top_bar =
            self.model.regions.iter().filter(|(id, rect)| {
                matches!(*id, islands::part::HEADER | "title-bar") && rect.width() > rect.height()
            });
        let header = top_bar.min_by(|a, b| a.1.top().total_cmp(&b.1.top())).map(|(_, rect)| *rect);
        if let Some(rect) = header {
            crate::native::window::set_header(ui.ctx(), ui.ctx().viewport_id(), rect);
        }
        // Where a dragged panel goes back into a shown sidebar: the window
        // edges under the toolbar, clear of the traffic lights.
        if self.model.sidebar_visible {
            let top = header.map_or(full.top(), |rect| rect.bottom());
            let area = egui::Rect::from_min_max(egui::pos2(full.left(), top), full.max);
            let column = self.core.read_settings(|s| s.sidebar_dock_column());
            let side = (column <= 0).then_some(self.model.sidebar_left);
            crate::chrome::sidebar_edges::publish(&ctx, area, side);
        }
        for (index, rect) in arranged.slots {
            let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
            actions.extend(self.chrome.parts[index].show(ui, rect, &cx, &mut self.plugins));
        }

        // Minimised panes wait as chips in a strip under the layout.
        let chips: Vec<(Id, String)> = self
            .model
            .ws
            .minimised_panes()
            .iter()
            .map(|m| {
                let title = self.model.ws.pane(m.id).and_then(|p| p.active_tab()).map_or("Pane", |t| t.title());
                (m.id, title.to_string())
            })
            .collect();
        let mut rest = rest;
        let tray = (!chips.is_empty()).then(|| {
            let tray = egui::Rect::from_min_max(egui::pos2(rest.left(), rest.bottom() - panes::TRAY_HEIGHT), rest.max);
            rest.max.y -= panes::TRAY_HEIGHT;
            tray
        });
        let outer = to_core(rest);
        // The core sizes new panes and terminals of the key window.
        if self.key {
            self.core.set_container_size(boo_core::Size::new(outer.width, outer.height));
        }
        let focused_pane = self.model.ws.active_pane_id();
        // A zoomed pane fills the window: no dividers to drag.
        let tree = self.model.ws.displayed_tree();
        let (rects, dividers) = self.chrome.layout.layout(&tree, outer);
        // Where a plugin dragged out of the switcher, or the workspace list
        // lifted by its grip, can open while it drags (the drop reads the
        // last frame's).
        if crate::plugin_host::column_drag(&ctx) || crate::chrome::workspace_dock::lifted(&ctx) {
            let tiled_rects = rects.iter().map(|(id, frame)| (*id, to_egui(*frame))).collect();
            panel_drop::publish(&ctx, tiled_rects, self.model.ws.panel_pane());
        }
        let padding = self.chrome.layout.padding();
        let window_focused = ctx.input(|i| i.focused);
        let ppp = ctx.pixels_per_point();
        // A profile's font size follows the user's zoom from the default.
        let zoom = self.font.size - FONT_SIZE;
        let mut areas = Vec::new();
        let mut floating_areas = Vec::new();
        let mut float_edits: Vec<FloatEdit> = Vec::new();
        let mut pane_cells = HashMap::new();
        let mut panel_refresh = false;
        let outer_rect = to_egui(outer);

        // Tiled panes first, then the floating ones in stacking order, so
        // they paint (and catch the pointer) above.
        let tiled = rects.into_iter().map(|(id, frame)| (id, frame, false));
        let floats = self
            .model
            .ws
            .floating_panes()
            .iter()
            .map(|f| (f.id, to_core(panes::float_frame(outer_rect, f.rect)), true));
        let items: Vec<(Id, boo_core::Rect, bool)> = tiled.chain(floats).collect();

        for (pane_id, full_frame, floating) in items {
            let Some(pane) = self.model.ws.pane(pane_id) else { continue };
            let pane_focused = pane_id == focused_pane;
            // Each pane is its own island; the focused one takes the focus border.
            let island = pane_card.map(|card| islands::IslandStyle::of(&card, &self.tokens, &metrics, pane_focused));
            // A pane of plugin panels: a stack of island cards like the
            // sidebar's, no tab bar. Each card's header drags its tab.
            if pane.is_panel_pane() && !floating {
                let frame = to_egui(full_frame);
                let cards: Vec<(usize, Id, String)> = pane
                    .tabs()
                    .iter()
                    .enumerate()
                    .filter_map(|(index, tab)| Some((index, tab.id, tab.state.content_state.panel()?.to_string())))
                    .collect();
                let rects = panes::panel_cards(frame, cards.len(), metrics.gap);
                let style = pane_card.map(|card| islands::IslandStyle::of(&card, &self.tokens, &metrics, false));
                for rect in &rects {
                    match &style {
                        Some(style) => islands::paint_island(&painter, *rect, &style.fill_only()),
                        None => {
                            painter.rect_filled(*rect, 0.0, self.tokens.pane);
                        }
                    }
                }
                let mut heads = Vec::new();
                for ((index, tab, panel), rect) in cards.iter().zip(&rects) {
                    // The workspace list as a card: same body as in the
                    // sidebar, its header drags it like any panel.
                    if panel == boo_core::sidebar_layout::WORKSPACES {
                        let (head, card) = self.plugins.workspaces_head(ui, *rect, *tab);
                        let cx =
                            Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
                        self.pane_workspaces.show_card(ui, &card, &cx, &mut actions);
                        heads.push((*index, *tab, head));
                        continue;
                    }
                    let (head, refresh) = self.plugins.draw_panel_card(ui, *rect, &self.core, panel, *tab);
                    panel_refresh |= refresh;
                    if head.clicked() {
                        actions.push(ChromeAction::SelectTab { pane: pane_id, index: *index });
                    }
                    heads.push((*index, *tab, head));
                }
                if let Some(style) = &style {
                    for rect in &rects {
                        islands::paint_island(&painter, *rect, &style.border_only());
                    }
                }
                let bar = egui::Rect::from_min_max(frame.min, egui::pos2(frame.right(), frame.top()));
                #[cfg(feature = "tab-drag")]
                if let Some(pane) = self.model.ws.pane(pane_id) {
                    use crate::chrome::{tab_bar, tab_drag};
                    let cx =
                        Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
                    for (index, tab, head) in &heads {
                        tab_drag::track(head, pane_id, *index, *tab, tab_bar::face(pane, *index, &cx));
                    }
                    tab_drag::record(&ctx, pane, bar, Vec::new(), false);
                }
                #[cfg(not(feature = "tab-drag"))]
                drop(heads);
                areas.push(PaneArea { pane: pane_id, bar, body: frame, inner: frame });
                continue;
            }
            let mut frame = full_frame;
            if floating {
                panes::paint_float_shadow(&ctx, &painter, to_egui(full_frame), metrics.radius);
            }
            if let Some(island) = island {
                islands::paint_island(&painter, to_egui(full_frame), &island.fill_only());
            } else {
                // The tab bar has no fill of its own: it sits on the pane's.
                painter.rect_filled(to_egui(full_frame), 0.0, self.tokens.pane);
            }
            if floating {
                float_edits.extend(panes::float_strip(ui, pane_id, to_egui(full_frame), pane_focused, &self.tokens));
                let below = egui::Rect::from_min_max(
                    egui::pos2(to_egui(full_frame).left(), to_egui(full_frame).top() + panes::STRIP_HEIGHT),
                    to_egui(full_frame).max,
                );
                frame = to_core(below);
            }
            let (bar, body);
            {
                let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
                (bar, body) = self.chrome.tab_bar.split_for(ui, to_egui(frame), pane, &cx);
                actions.extend(self.chrome.tab_bar.show(ui, bar, pane, pane_focused, &cx));
            }

            // The active tab's profile sets the pane's padding and font; the
            // pane's style, cell and grid follow from it.
            let shown_tab = actions::active_tab_of(pane);
            let profile = pane.tabs().iter().find(|t| Some(t.id) == shown_tab).and_then(|t| t.state.profile.as_deref());
            let profiled = self.looks.style(&ctx, &self.core, profile, style, zoom);
            let pane_style = profiled.as_ref().unwrap_or(style);
            let pane_padding = self.looks.fit(&ctx, &self.core, profile, style, zoom, padding).1;
            let inner = body.shrink(pane_padding);
            let area = PaneArea { pane: pane_id, bar, body, inner };
            if floating {
                floating_areas.push(area);
            } else {
                areas.push(area);
            }
            pane_cells.insert(pane_id, pane_style.cell);
            let grid = grid_size(inner.width(), inner.height(), pane_style.cell);
            if pane_focused && !resizing && self.key {
                self.core.set_grid(grid);
            }
            // Every tab of a shown pane gets its grid, so a background tab's program
            // already has the right size when its tab is picked. A tab's own
            // profile gives it its cell and padding.
            for tab in pane.tabs().iter().filter(|_| !resizing) {
                if let Some(view) = self.model.views.get(&tab.id) {
                    let name = tab.state.profile.as_deref();
                    let (cell, pad) = self.looks.fit(&ctx, &self.core, name, style, zoom, padding);
                    let tab_inner = body.shrink(pad);
                    let cell_px = ((cell.width * ppp).round() as u16, (cell.height * ppp).round() as u16);
                    view.fit(grid_size(tab_inner.width(), tab_inner.height(), cell), cell_px);
                }
            }
            // A plugin viewer draws the tab when one handles its type; the
            // built-in views are the fallback.
            let viewer = pane.active_tab().filter(|tab| {
                tab.state.content_state.content_type() != ContentType::Terminal
                    && self.plugins.has_viewer(tab.state.content_state.content_type())
            });
            // A panel tab (an "island") draws its sidebar panel, as the
            // sidebar would.
            let panel_tab =
                pane.active_tab().and_then(|tab| Some((tab.id, tab.state.content_state.panel()?.to_string())));
            if let Some((tab, panel)) = panel_tab {
                panel_refresh |=
                    self.plugins.draw_panel(ui, body, &self.core, &panel, Some(tab), crate::plugin_host::PANEL_TOP);
            } else if let Some(tab) = viewer {
                let (id, state) = (tab.id, tab.state.content_state.clone());
                self.plugins.show_content(ui, inner, id, &state, &self.core);
            } else if let Some((tab, content)) = pane
                .active_tab()
                .and_then(|tab| content_view::body(&tab.state.content_state).map(|body| (tab.id, body)))
            {
                draw_content(ui, inner, tab, content, style, &mut self.editors, &mut self.previews);
            } else {
                let tab = actions::active_tab_of(pane);
                match tab.zip(tab.and_then(|tab| self.model.views.get(&tab))) {
                    Some((tab, view)) => {
                        let painter = if resizing { painter.with_clip_rect(inner) } else { painter.clone() };
                        paint(&painter, inner, view, pane_style, pane_focused && window_focused);
                        if let Some(mode) = self.mode.as_ref().filter(|mode| mode.tab() == tab) {
                            mode.paint(&painter, inner, pane_style.cell, view, &self.tokens);
                        }
                        crate::chrome::ask_agent::show(
                            ui.ctx(),
                            inner,
                            tab,
                            view,
                            pane_style,
                            &self.core,
                            &self.tokens,
                        );
                    }
                    None => paint_message(&painter, inner, "No terminal: the shell did not start.", style),
                }
            }
            if pane_focused {
                self.chrome.layout.paint_focus(&painter, body, tree.leaf_count(), &self.tokens);
            }
            let recording = pane.active_tab().is_some_and(|tab| tab.state.is_recording);
            crate::recording::paint_frame(&painter, body, recording, &self.core, self.tokens.error);
            if floating {
                float_edits.extend(panes::float_handle(ui, pane_id, body, &self.tokens));
            }
            if let Some(island) = island {
                islands::paint_island(&painter, to_egui(full_frame), &island.border_only());
            }
        }
        if panel_refresh {
            self.refresh();
        }
        if let Some(tray) = tray {
            if let Some(pane) = panes::minimised_tray(ui, tray, &chips, &self.tokens) {
                self.control("restore_pane", json!({ "pane_id": pane.to_string() }));
            }
        }
        // Hit tests find the topmost floating pane first.
        floating_areas.reverse();
        floating_areas.extend(areas);
        let areas = floating_areas;
        for edit in float_edits {
            match edit {
                FloatEdit::Raise(id) => self.control("focus_pane", json!({ "pane_id": id.to_string() })),
                FloatEdit::Dock(id) => self.control("dock_pane", json!({ "pane_id": id.to_string() })),
                FloatEdit::Move(id, delta) | FloatEdit::Resize(id, delta) => {
                    let Some(current) = self.model.ws.floating_panes().iter().find(|f| f.id == id).map(|f| f.rect)
                    else {
                        continue;
                    };
                    let resize = matches!(edit, FloatEdit::Resize(..));
                    let rect = panes::float_dragged(outer_rect, current, delta, resize);
                    self.control(
                        "move_floating_pane",
                        json!({ "pane_id": id.to_string(), "x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height }),
                    );
                }
            }
        }
        self.model.panes = areas;
        self.model.pane_cells = pane_cells;
        self.model.dividers = dividers;
        // Pick Pane labels the key window's panes only.
        if self.key || !self.nav.picking {
            self.nav.paint(&ctx, &painter, &self.model, &self.tokens);
        }
        {
            let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard: discard.clone() };
            actions.extend(self.chrome.tab_bar.finish(ui, &cx));
        }

        for action in std::mem::take(&mut actions) {
            self.apply(&ctx, action);
        }
        // Overlays draw over the panes, against the state the bars left.
        let discard = self.discard();
        let cx = Cx { model: &self.model, tokens: &self.tokens, core: &self.core, discard };
        for index in self.chrome.overlays(&cx) {
            actions.extend(self.chrome.parts[index].show(ui, full, &cx, &mut self.plugins));
        }
        for action in actions {
            self.apply(&ctx, action);
        }
        if !self.secondary {
            // Settings and the other native windows wear the window material too.
            let wanted = self.core.read_settings(crate::native::vibrancy::Material::of);
            let os = &self.main_windows.os;
            self.plugins.sync_native_materials(&ctx, wanted, |viewport| os.get(viewport));
        }
        if !self.secondary && self.plugins.show_windows(&ctx, &self.core) {
            self.refresh();
        }
    }
}

/// Tab and Shift+Tab belong to the terminal. egui hands keyboard focus to the
/// first (or last) focusable widget when Tab is pressed and nothing has focus,
/// which would move the keyboard to a sidebar button. Undo that move before
/// any widget asks for focus; a focused field or a dialog keeps Tab navigation.
fn keep_tab_for_terminal(ctx: &egui::Context) {
    ctx.memory_mut(|m| {
        if m.focused().is_none() && m.top_modal_layer().is_none() {
            m.move_focus(egui::FocusDirection::None);
        }
    });
}

/// Draws a non-terminal tab: an editor, a Markdown preview, or a panel that
/// opens the content in the system's default app.
fn draw_content(
    ui: &mut egui::Ui,
    inner: egui::Rect,
    tab: Id,
    body: Body,
    style: &TermStyle,
    editors: &mut HashMap<Id, EditorView>,
    previews: &mut HashMap<Id, Option<(PathBuf, Vec<Block>)>>,
) {
    let background = crate::term_view::color(style.palette.background());
    let foreground = crate::term_view::color(style.palette.foreground());
    let builder = egui::UiBuilder::new().max_rect(inner).id_salt(("content", tab.to_string()));
    let mut child = ui.new_child(builder);
    child.set_clip_rect(inner.intersect(ui.clip_rect()));
    match body {
        Body::Editor(path) => {
            let editor = editors.entry(tab).or_insert_with(|| EditorView::open(path.clone()));
            if editor.path != path {
                *editor = EditorView::open(path);
            }
            editor.show(&mut child, style.font.clone(), background, foreground);
        }
        Body::Markdown(path) => {
            let cache = previews.entry(tab).or_default();
            content_view::show_markdown(&mut child, &path, cache, style.font.clone());
        }
        Body::External { kind, target } => content_view::show_external(&mut child, kind, &target),
        Body::Message(text) => paint_message(ui.painter(), inner, &text, style),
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

impl eframe::App for BooApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        keep_tab_for_terminal(&ctx);
        self.frame_hud.begin(&ctx, frame);
        crate::visuals::sync(&ctx, &self.core, &mut self.palette);
        let cfg = self.frame_settings();
        if crate::keymap::sync(&self.core, self.plugins.plugin_commands()) {
            self.menu.refresh_shortcuts();
        }
        if crate::fonts::poll_fallbacks(&ctx, &mut self.fallback_fonts) {
            self.font_reset = 2;
        }
        if self.font_reset > 0 {
            // Measured faces predate the new fonts.
            self.font_reset -= 1;
            self.looks = Default::default();
            ctx.request_repaint();
        }
        crate::fonts::apply_app_font(&ctx, &cfg.app_font);
        set_user_fonts(&ctx, &cfg);
        let mut style = self.style(&ctx, &cfg);
        self.sync(&ctx);
        self.bind_windows(&ctx, frame);
        // Plugins, the menu bar and the palette follow the key window.
        let key_ws = match self.main_windows.key_state().filter(|_| !self.key) {
            Some(state) => &state.model.ws,
            None => &self.model.ws,
        };
        // A window of only panels has no terminal to follow: plugins keep
        // the main window's.
        let plugin_ws = if key_ws.terminal_pane().is_some() { key_ws } else { &self.model.ws };
        if self.plugins.begin_frame(&self.core, &ctx, plugin_ws, &style.palette) {
            self.refresh();
        }
        // One notifier for the app: the root pass sees every window.
        if !self.secondary {
            let away = !ctx.input(|i| i.raw.viewports.values().any(|v| v.focused == Some(true)));
            self.notifier.observe(&self.model.agents, self.model.focused_tab(), !away);
            if let Some(wake) = self.notifier.next_wake() {
                ctx.request_repaint_after(wake);
            }
        }
        // The window material follows the settings live: the blur comes and
        // goes with them, and the chrome's fills let it through.
        let material = self.core.read_settings(crate::native::vibrancy::Material::of);
        let material = crate::native::vibrancy::sync(&ctx, frame, material);
        crate::native::window::hold_still(&ctx, egui::ViewportId::ROOT, frame);
        // Embedded web pages are child views of this window.
        #[cfg(feature = "viewer-browser")]
        boo_plugin_viewer_browser::set_parent_window(frame);
        self.tokens = Tokens::from_theme(self.plugins.theme()).with_material(material);
        // The pane fill carries a translucent terminal's background.
        style.background_alpha = material.terminal_alpha();
        use crate::main_windows::Queued;
        use crate::native::menu::MenuCommand;
        // A panel put in the sidebar column closes its pane tabs: it shows
        // in one place.
        for panel in self.plugins.take_placed() {
            let tabs: Vec<Id> = (self.model.ws.panes().values().flat_map(|pane| pane.tabs()))
                .filter(|tab| tab.state.content_state.panel() == Some(panel.as_str()))
                .map(|tab| tab.id)
                .collect();
            for tab in tabs {
                // Never the window's last tab: that would close the window.
                if self.window.is_none_or(|window| self.core.window_tab_count(window) > 1) {
                    self.close(&ctx, tab);
                }
            }
        }
        for action in self.plugins.take_app_actions() {
            if self.key {
                self.run(&ctx, action, Modifiers::NONE);
            } else {
                self.main_windows.queued.push(Queued::Run(action));
            }
        }
        for command in self.menu.take() {
            match command {
                MenuCommand::Action(_) | MenuCommand::Command(_) if !self.key => {
                    self.main_windows.queued.push(Queued::Menu(command));
                }
                command => self.menu_command(&ctx, command),
            }
        }
        let key_model = match self.main_windows.key_state().filter(|_| !self.key) {
            Some(state) => &state.model,
            None => &self.model,
        };
        // Before the chrome draws: the hints name the live digit level.
        let tabs = key_model.ws.pane(key_model.ws.active_pane_id()).map_or(0, |pane| pane.tabs().len());
        digits::update(&ctx, crate::keymap::current().smart_digits(), tabs);
        let browser = {
            let ws = &key_model.ws;
            ws.pane(ws.active_pane_id())
                .and_then(|pane| pane.active_tab())
                .is_some_and(|tab| tab.content_type() == ContentType::Browser)
        };
        self.menu.set_browser_items(browser);
        // Each frame, so the menu drops an item the moment it expires and
        // its places match what reopen_closed sees.
        self.nav.recently_closed = self.core.recently_closed();
        let now = boo_core::closed::now();
        let closed: Vec<String> = self
            .nav
            .recently_closed
            .iter()
            .map(|(kind, name, at)| crate::native::menu::recently_closed_label(*kind, name, *at, now))
            .collect();
        self.menu.set_recently_closed(&closed);
        let enabled = self.nav.enabled(key_model);
        self.menu.set_actions_enabled(&enabled);
        self.menu.set_action_checked(
            Action::ToggleSecureKeyboardEntry,
            self.core.read_settings(|s| s.secure_keyboard_entry()),
        );
        self.menu.set_workspaces_slot(self.model.workspaces_slot);
        self.plugins.set_actions_enabled(&enabled);
        self.context_menus.deliver(&ctx, self.menu.take_others());
        // Menu choices are scoped to the window that showed the menu.
        if let Some(action) = crate::chrome::pane_menu::take(&ctx) {
            self.apply(&ctx, action);
        }
        self.claim_quit_prompt();
        self.handle_input(&ctx, style.cell);
        self.input.autoscroll(&ctx, &self.model);
        if self.closing {
            return;
        }
        self.draw(ui, &style);
        for action in self.windows.show(&ctx, &self.core, &self.tokens, &style, self.model.mac) {
            match action {
                crate::windows::WindowsAction::Run(action) => self.run(&ctx, action, Modifiers::NONE),
                crate::windows::WindowsAction::CloseTab(tab) => self.close(&ctx, tab),
                crate::windows::WindowsAction::Reveal(tab) => {
                    self.core.focus_tab(tab);
                    self.refresh();
                }
                crate::windows::WindowsAction::Refresh => self.refresh(),
                crate::windows::WindowsAction::FocusKeyWindow => {
                    self.refresh();
                    if let Some(key) = self.core.windows().active {
                        let viewport = crate::main_windows::viewport_for(key, self.window);
                        ctx.send_viewport_cmd_to(viewport, ViewportCommand::Focus);
                    }
                }
            }
        }
        if let Some(action) = crate::chrome::path_drop::update(&ctx, &self.model) {
            self.apply(&ctx, action);
        }
        crate::chrome::pane_menu::open(&ctx, &self.model);
        self.recordings.sync(&self.core);
        self.recordings.show(&ctx, &self.core, self.plugins.theme());
        self.frame_hud.show(&ctx);
        self.divider_feedback(&ctx);

        let title = actions::window_title(&self.model.ws);
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        self.show_main_windows(&ctx, style);
        // After every window drew: a menu any of them asked for opens in
        // that window, at the click.
        let os = &self.main_windows.os;
        let frame: &eframe::Frame = frame;
        self.context_menus.present(&ctx, self.menu.native(), |viewport| {
            if viewport == egui::ViewportId::ROOT {
                Some(frame as &dyn raw_window_handle::HasWindowHandle)
            } else {
                os.get(viewport).map(|window| window as &dyn raw_window_handle::HasWindowHandle)
            }
        });
    }

    /// Adds text macOS inserted without a key press (an emoji from the
    /// picker). Cmd+C and Cmd+X arrive as keys (`clipboard_shortcuts` is off,
    /// so Ctrl+C reaches the shell). A focused text field needs them as Copy
    /// and Cut events instead; it reads those itself, and no terminal copy runs.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        crate::native::text_input::drain(raw_input);
        if !ctx.text_edit_focused() {
            return;
        }
        for event in &mut raw_input.events {
            if let egui::Event::Key { key, pressed: true, modifiers, .. } = *event {
                if modifiers.command_only() {
                    match key {
                        Key::C => *event = egui::Event::Copy,
                        Key::X => *event = egui::Event::Cut,
                        _ => {}
                    }
                }
            }
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let bg = self.palette.background();
        self.tokens.material.clear_color([bg.r as f32 / 255.0, bg.g as f32 / 255.0, bg.b as f32 / 255.0, 1.0])
    }
}
