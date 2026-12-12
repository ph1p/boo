//! Main windows as OS windows. The core keeps every window and its
//! workspaces (`boo_app::Window`); the root viewport shows one of them, and
//! every other gets a viewport of its own here, with its own chrome state.
//!
//! As in Swift:
//! - the key window (the core's active window) is the target of the menu
//!   bar, the palette and untargeted socket commands; focusing or clicking a
//!   window makes it the key window, and a key window picked by the core
//!   (Next Window, New Window) is brought to the front;
//! - a new window cascades from the key window;
//! - closing a window closes its terminals; closing the last one quits.
//!
//! eframe cannot close its root viewport without quitting, so when the
//! root's window goes (closed, merged away), the root takes over another
//! window: its state and its place on screen.

use std::collections::HashMap;

use boo_core::Id;
use eframe::egui::{self, ViewportBuilder, ViewportCommand, ViewportId};

use crate::chrome::input::InputRouter;
use crate::chrome::{Chrome, Model, TermMode};
use crate::core::{GuiCore, WindowInfo};
use crate::keys::Action;
use crate::native::menu::MenuCommand;
use crate::native::os_window::{self, ViewportWindows};

/// How far a new window sits from the key window, as AppKit cascades.
const CASCADE: f32 = 22.0;

/// What one main window draws with: its model and the chrome's state.
pub struct WindowState {
    /// The core window shown; `None` until the root binds one.
    pub window: Option<Id>,
    pub model: Model,
    pub chrome: Chrome,
    pub input: InputRouter,
    pub mode: Option<Box<dyn TermMode>>,
    pub title: String,
}

impl WindowState {
    /// A new window's state: the standard chrome and nothing taken from
    /// another window, so no panel or timeline carries over.
    pub fn fresh(window: Option<Id>) -> Self {
        let folder = crate::app::start_folder();
        WindowState {
            window,
            model: Model::new(crate::actions::new_workspace(&folder), folder),
            chrome: Chrome::standard(),
            input: InputRouter::default(),
            mode: None,
            title: String::new(),
        }
    }
}

/// A main window in a viewport of its own.
pub struct Other {
    pub id: Id,
    pub viewport: ViewportId,
    pub state: WindowState,
    /// Where it opened; kept as is so egui sends no commands for it again.
    pub builder: ViewportBuilder,
}

/// A menu bar item or plugin action for the key window, when that is not
/// the root.
pub enum Queued {
    Run(Action),
    Menu(MenuCommand),
}

/// The viewport of the main window `window` when it is not the root.
pub fn viewport_id(window: Id) -> ViewportId {
    ViewportId::from_hash_of(("boo.main_window", window))
}

/// The editor a window close asks about first: the first of the window's
/// `tabs` that has unsaved changes. `None`: the window closes at once.
pub fn unsaved_editor(tabs: &[Id], dirty: impl Fn(Id) -> bool) -> Option<Id> {
    tabs.iter().copied().find(|tab| dirty(*tab))
}

/// The first editor with unsaved changes in any of `windows` (each with its
/// tabs), the `current` window first: its window and tab. `None`: nothing to
/// ask about.
pub fn unsaved_in_windows(
    windows: &[(Id, Vec<Id>)],
    current: Option<Id>,
    dirty: impl Fn(Id) -> bool,
) -> Option<(Id, Id)> {
    let first = windows.iter().filter(|(id, _)| Some(*id) == current);
    let rest = windows.iter().filter(|(id, _)| Some(*id) != current);
    first.chain(rest).find_map(|(id, tabs)| unsaved_editor(tabs, &dirty).map(|tab| (*id, tab)))
}

/// The main window viewport `viewport` shows, among `windows`, the root
/// showing `root`.
pub fn window_for(viewport: ViewportId, windows: &[Id], root: Option<Id>) -> Option<Id> {
    windows.iter().copied().find(|id| viewport_for(*id, root) == viewport)
}

/// The viewport showing `window`: the root when it shows `root`'s window.
pub fn viewport_for(window: Id, root: Option<Id>) -> ViewportId {
    if Some(window) == root {
        ViewportId::ROOT
    } else {
        viewport_id(window)
    }
}

/// What changes for the windows to match the core.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// The window the root shows.
    pub root: Option<Id>,
    /// Windows that need a viewport.
    pub open: Vec<Id>,
    /// Viewports whose window is gone or moved to the root.
    pub close: Vec<Id>,
}

/// Matches the viewports to the core's `windows`: the root keeps its window
/// while it lives, else takes the key window (or the first); every other
/// window has a viewport (`shown`).
pub fn plan(windows: &[Id], active: Option<Id>, root: Option<Id>, shown: &[Id]) -> Plan {
    let alive = |id: &Id| windows.contains(id);
    let root = root.filter(alive).or_else(|| active.filter(alive)).or_else(|| windows.first().copied());
    Plan {
        root,
        open: windows.iter().filter(|id| Some(**id) != root && !shown.contains(id)).copied().collect(),
        close: shown.iter().filter(|id| !alive(id) || Some(**id) == root).copied().collect(),
    }
}

/// Whether a window becomes the key window: it just got the keyboard, or
/// it is clicked while it has it (the core may have moved the key window
/// meanwhile).
pub fn activates(was_focused: bool, focused: bool, pressed: bool) -> bool {
    focused && (!was_focused || pressed)
}

/// Where a window opens: its saved frame, else cascaded from the key
/// window.
pub fn open_rect(info: &WindowInfo, key: Option<egui::Rect>, flip: Option<f64>) -> Option<egui::Rect> {
    info.frame
        .map(|frame| os_window::from_session(frame, flip))
        .or_else(|| key.map(|rect| rect.translate(egui::vec2(CASCADE, CASCADE))))
}

/// The other main windows and what they need from frame to frame.
#[derive(Default)]
pub struct MainWindows {
    pub others: Vec<Other>,
    /// The window the root viewport shows.
    pub root: Option<Id>,
    /// Native handles of every non-root viewport (webview parents).
    pub os: ViewportWindows,
    /// Menu bar items and plugin actions that came while another window was
    /// the key window, run in that window's pass.
    pub queued: Vec<Queued>,
    focused: HashMap<ViewportId, bool>,
    /// The session frame last written, by window.
    frames: HashMap<Id, ([f64; 4], bool)>,
    /// The viewport rect and full screen state last seen, by window.
    seen: HashMap<Id, (egui::Rect, bool)>,
    /// The key window last frame.
    last_active: Option<Id>,
}

impl MainWindows {
    /// The key window's state, when another viewport than the root shows it.
    pub fn key_state(&self) -> Option<&WindowState> {
        self.others.iter().find(|other| Some(other.id) == self.last_active).map(|other| &other.state)
    }

    /// Whether the window in `viewport` becomes the key window this frame.
    pub fn activates(&mut self, viewport: ViewportId, focused: bool, pressed: bool) -> bool {
        let was = self.focused.insert(viewport, focused).unwrap_or(false);
        activates(was, focused, pressed)
    }

    /// The window `id`'s rect on screen, as last recorded.
    pub fn rect(&self, id: Id) -> Option<egui::Rect> {
        self.frames.get(&id).map(|(frame, _)| os_window::from_session(*frame, os_window::primary_screen_height()))
    }

    /// Records where the current viewport is as window `id`'s frame.
    /// Full screen keeps the frame it left.
    pub fn record_frame(&mut self, ctx: &egui::Context, core: &GuiCore, id: Id) {
        let (outer, full) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().fullscreen.unwrap_or(false)));
        let Some(outer) = outer else { return };
        if self.seen.insert(id, (outer, full)) == Some((outer, full)) {
            return;
        }
        let last = self.frames.get(&id).map(|(frame, _)| *frame);
        let frame = match last {
            Some(frame) if full => Some(frame),
            _ if full => None,
            _ => Some(os_window::to_session(outer, os_window::primary_screen_height())),
        };
        if let Some(frame) = frame {
            self.frames.insert(id, (frame, full));
        }
        core.set_window_frame(id, frame, full);
    }

    /// Opens a viewport for window `info`, cascaded from `key` when it has
    /// no saved frame, with the keyboard when it is the key window.
    pub fn open(&mut self, info: &WindowInfo, key: Option<egui::Rect>, focus: bool) {
        let mut builder = crate::native::window::viewport("Boo").with_active(focus);
        if let Some(rect) = open_rect(info, key, os_window::primary_screen_height()) {
            builder = builder.with_position(rect.min).with_inner_size(rect.size());
        }
        if info.full_screen {
            builder = builder.with_fullscreen(true);
        }
        self.others.push(Other {
            id: info.id,
            viewport: viewport_id(info.id),
            state: WindowState::fresh(Some(info.id)),
            builder,
        });
    }

    /// Takes window `id`'s viewport away; its state is returned (the root
    /// takes it over).
    pub fn remove(&mut self, id: Id) -> Option<WindowState> {
        let index = self.others.iter().position(|other| other.id == id)?;
        let other = self.others.remove(index);
        self.os.forget(other.viewport);
        self.focused.remove(&other.viewport);
        Some(other.state)
    }

    /// Forgets the frames of windows that are gone.
    pub fn retain(&mut self, windows: &[Id]) {
        self.frames.retain(|id, _| windows.contains(id));
        self.seen.retain(|id, _| windows.contains(id));
    }

    /// Brings the key window to the front when the core picked it (Next
    /// Window, New Window), not the user: `root` is the root's window.
    pub fn follow(&mut self, ctx: &egui::Context, active: Option<Id>, root: Option<Id>) {
        if active == self.last_active {
            return;
        }
        self.last_active = active;
        let Some(active) = active else { return };
        let viewport = viewport_for(active, root);
        let focused = self.focused.get(&viewport).copied().unwrap_or(false);
        if !focused {
            ctx.send_viewport_cmd_to(viewport, ViewportCommand::Focus);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_with_unsaved_editors_asks_about_the_first() {
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        assert_eq!(unsaved_editor(&[a, b, c], |tab| tab == b || tab == c), Some(b));
        assert_eq!(unsaved_editor(&[a, b, c], |_| false), None);
        assert_eq!(unsaved_editor(&[], |_| true), None);
    }

    #[test]
    fn a_quit_asks_about_the_current_window_first_then_the_others() {
        let (w1, w2) = (Id::new(), Id::new());
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        let windows = [(w1, vec![a]), (w2, vec![b, c])];
        assert_eq!(unsaved_in_windows(&windows, Some(w1), |tab| tab == a || tab == c), Some((w1, a)));
        assert_eq!(unsaved_in_windows(&windows, Some(w2), |tab| tab == a || tab == c), Some((w2, c)));
        assert_eq!(unsaved_in_windows(&windows, None, |tab| tab == c), Some((w2, c)));
        assert_eq!(unsaved_in_windows(&windows, Some(w1), |_| false), None);
    }

    #[test]
    fn a_viewport_maps_back_to_its_window() {
        let (root, other) = (Id::new(), Id::new());
        let windows = [root, other];
        assert_eq!(window_for(ViewportId::ROOT, &windows, Some(root)), Some(root));
        assert_eq!(window_for(viewport_id(other), &windows, Some(root)), Some(other));
        assert_eq!(window_for(ViewportId::from_hash_of("boo.settings"), &windows, Some(root)), None);
    }

    #[test]
    fn a_window_maps_to_the_root_or_its_own_viewport() {
        let (a, b) = (Id::new(), Id::new());
        assert_eq!(viewport_for(a, Some(a)), ViewportId::ROOT);
        assert_eq!(viewport_for(b, Some(a)), viewport_id(b));
        assert_eq!(viewport_for(b, None), viewport_id(b));
    }

    #[test]
    fn the_root_keeps_its_window_and_the_rest_open() {
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        // Startup: the root takes the key window, the others open.
        let first = plan(&[a, b, c], Some(b), None, &[]);
        assert_eq!(first, Plan { root: Some(b), open: vec![a, c], close: vec![] });
        // Nothing changes while the windows stay.
        assert_eq!(plan(&[a, b, c], Some(a), Some(b), &[a, c]), Plan { root: Some(b), ..Plan::default() });
        // A new window opens.
        let d = Id::new();
        assert_eq!(plan(&[a, b, c, d], Some(d), Some(b), &[a, c]).open, vec![d]);
        // A closed window's viewport goes.
        assert_eq!(plan(&[a, b], Some(b), Some(b), &[a, c]).close, vec![c]);
    }

    #[test]
    fn the_root_takes_over_the_key_window_when_its_own_goes() {
        let (a, b, c) = (Id::new(), Id::new(), Id::new());
        // The root's window `a` closed; `c` is key: the root shows it and
        // its viewport closes.
        assert_eq!(plan(&[b, c], Some(c), Some(a), &[b, c]), Plan { root: Some(c), open: vec![], close: vec![c] });
        // Merge All into `b`, a viewport: the root shows `b`, every viewport goes.
        assert_eq!(plan(&[b], Some(b), Some(a), &[b, c]), Plan { root: Some(b), open: vec![], close: vec![b, c] });
        // No key window: the first.
        assert_eq!(plan(&[b, c], None, Some(a), &[b, c]).root, Some(b));
    }

    #[test]
    fn focus_and_clicks_make_the_key_window() {
        assert!(activates(false, true, false), "gaining the keyboard");
        assert!(!activates(true, true, false), "keeping it: the core may have picked another");
        assert!(activates(true, true, true), "a click in it");
        assert!(!activates(false, false, true), "no keyboard, no change");
        let mut windows = MainWindows::default();
        let viewport = viewport_id(Id::new());
        assert!(windows.activates(viewport, true, false));
        assert!(!windows.activates(viewport, true, false));
        assert!(!windows.activates(viewport, false, false));
        assert!(windows.activates(viewport, true, false));
    }

    #[test]
    fn new_windows_cascade_from_the_key_window() {
        let key = egui::Rect::from_min_size(egui::pos2(100.0, 80.0), egui::vec2(900.0, 600.0));
        let fresh = WindowInfo { id: Id::new(), frame: None, full_screen: false };
        let rect = open_rect(&fresh, Some(key), None).unwrap();
        assert_eq!(rect.min, egui::pos2(122.0, 102.0));
        assert_eq!(rect.size(), key.size());
        assert_eq!(open_rect(&fresh, None, None), None);
        // A saved frame wins.
        let saved = WindowInfo { frame: Some([10.0, 20.0, 300.0, 200.0]), ..fresh };
        assert_eq!(open_rect(&saved, Some(key), None).unwrap().min, egui::pos2(10.0, 20.0));
    }

    #[test]
    fn each_window_gets_its_own_viewport() {
        let (a, b) = (Id::new(), Id::new());
        assert_ne!(viewport_id(a), viewport_id(b));
        assert_eq!(viewport_id(a), viewport_id(a));
        assert_ne!(viewport_id(a), ViewportId::ROOT);
    }

    #[test]
    fn new_windows_start_with_the_standard_chrome() {
        let state = WindowState::fresh(None);
        let standard = Chrome::standard();
        let ids = |chrome: &Chrome| chrome.parts.iter().map(|part| part.id()).collect::<Vec<_>>();
        assert_eq!(ids(&state.chrome), ids(&standard));
        assert!(state.mode.is_none());
    }
}
