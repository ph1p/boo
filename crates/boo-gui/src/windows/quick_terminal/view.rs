//! The quick terminal's viewport: a borderless window on top of everything,
//! one shell outside the app model, shown and hidden by [`Toggle`].

use std::sync::Arc;

use boo_app::pty::{SCROLLBACK, STRIPPED_ENV};
use boo_term::{default_shell, Session, SpawnOptions};
use eframe::egui::{self, pos2, vec2, ViewportBuilder, ViewportCommand, ViewportId};

use boo_core::session::QuickTerminalSession;
use boo_core::Id;

use super::{frame, restored_directory, to_session, Settings, Step, Toggle};
use crate::chrome::Tokens;
use crate::core::GuiCore;
use crate::keys::Action;
use crate::layout::grid_size;
use crate::term_view::{TabView, TermStyle};
use crate::windows::view::{body, BodyEvent, BodyInput};
use crate::windows::WindowsAction;

/// The macOS menu bar the window hangs below (egui has no visible frame).
const MENU_BAR: f32 = 25.0;

fn viewport_id() -> ViewportId {
    ViewportId::from_hash_of("boo-quick-terminal")
}

/// The quick terminal's window and shell.
#[derive(Default)]
pub struct QuickTerminalWindow {
    toggle: Toggle,
    session: Option<Arc<Session>>,
    /// The folder the shell started in, for the session when it reports none.
    directory: Option<String>,
    /// The saved quick terminal not reopened yet: the shell starts on the
    /// first show, not at launch (Swift).
    pending: Option<QuickTerminalSession>,
    scroll: BodyInput,
    /// A stand-in tab id for the Ask agent pill: the shell is outside the model.
    agent_tab: Option<Id>,
    /// Bring the window to the front next frame.
    raise: bool,
    #[cfg(feature = "quick-terminal-global-hotkey")]
    hotkey: Option<super::hotkey::GlobalHotkey>,
    /// The hotkey spec last registered (or tried), to notice a change.
    #[cfg(feature = "quick-terminal-global-hotkey")]
    registered: Option<String>,
    /// Why the global hotkey is not registered, like Swift's `hotKeyProblem`.
    pub hotkey_problem: Option<String>,
}

fn settings(core: &GuiCore) -> Settings {
    core.read_settings(|s| Settings {
        enabled: s.quick_terminal_enabled(),
        hotkey: s.quick_terminal_hotkey().to_string(),
        height: s.quick_terminal_height(),
        hide_on_resign: s.quick_terminal_hide_on_resign(),
    })
}

impl QuickTerminalWindow {
    pub fn shown(&self) -> bool {
        self.toggle.shown()
    }

    /// What the session file keeps: the running shell's folder, or the saved
    /// entry not reopened yet; `None` when there is no shell.
    pub fn session(&self) -> Option<QuickTerminalSession> {
        let Some(session) = &self.session else { return self.pending.clone() };
        session.cwd().or_else(|| self.directory.clone()).map(|dir| to_session(&dir))
    }

    /// Remembers a saved quick terminal; its shell starts on the next show.
    pub fn restore(&mut self, saved: Option<QuickTerminalSession>) {
        if self.session.is_none() {
            self.pending = saved;
        }
    }

    /// The shortcut, the command or the hotkey: show, focus or hide.
    pub fn toggle(&mut self, ctx: &egui::Context, core: &GuiCore) {
        if !settings(core).enabled {
            return;
        }
        match self.toggle.toggle() {
            Step::Show | Step::Focus => self.raise = true,
            Step::Hide | Step::Stay => {}
        }
        ctx.request_repaint();
    }

    /// Registers the global hotkey when the setting changes; a press toggles.
    #[cfg(feature = "quick-terminal-global-hotkey")]
    fn poll_hotkey(&mut self, ctx: &egui::Context, core: &GuiCore, settings: &Settings) {
        let wanted = settings.enabled.then(|| settings.hotkey.clone());
        if self.registered != wanted {
            self.hotkey = None;
            self.hotkey_problem = None;
            if let Some(spec) = &wanted {
                match super::hotkey::GlobalHotkey::register(spec, ctx) {
                    Ok(hotkey) => self.hotkey = Some(hotkey),
                    Err(problem) => self.hotkey_problem = Some(problem),
                }
            }
            self.registered = wanted;
        }
        if self.hotkey.as_ref().is_some_and(|hotkey| hotkey.take_pressed()) {
            self.toggle(ctx, core);
        }
    }

    /// Draws the window while it is shown; call once a frame from the main
    /// window. Returns what the app should run.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        core: &GuiCore,
        tokens: &Tokens,
        style: &TermStyle,
        mac: bool,
    ) -> Vec<WindowsAction> {
        let settings = settings(core);
        #[cfg(feature = "quick-terminal-global-hotkey")]
        self.poll_hotkey(ctx, core, &settings);
        if self.session.as_ref().is_some_and(|session| session.exit_status().is_some()) {
            self.session = None;
            self.toggle.closed();
        }
        if !settings.enabled && self.toggle.shown() {
            self.toggle.closed();
        }
        if !self.toggle.shown() {
            return Vec::new();
        }

        let (monitor, center) = ctx.input(|i| {
            let viewport = i.viewport();
            (viewport.monitor_size, viewport.outer_rect.map(|r| (r.center().x, r.center().y)))
        });
        let monitor = monitor.map_or((1280.0, 800.0), |size| (size.x, size.y));
        let place = frame(center, monitor, settings.height, if mac { MENU_BAR } else { 0.0 });
        if self.session.is_none() {
            let size = grid_size(place.width - 12.0, place.height - 12.0, style.cell);
            let restored = self
                .pending
                .take()
                .and_then(|saved| restored_directory(&saved, |dir| std::path::Path::new(dir).is_dir()));
            let directory = restored.or_else(home);
            self.session = spawn(ctx, core, size, directory.clone());
            self.directory = directory;
            if self.session.is_none() {
                self.toggle.closed();
                return Vec::new();
            }
        }
        let view = self.session.clone().map(TabView::new);

        let builder = ViewportBuilder::default()
            .with_title("Boo Quick Terminal")
            .with_decorations(false)
            .with_always_on_top()
            .with_resizable(false)
            .with_taskbar(false)
            .with_position(pos2(place.x, place.y))
            .with_inner_size(vec2(place.width, place.height));
        let raise = std::mem::take(&mut self.raise);
        let tab = *self.agent_tab.get_or_insert_with(Id::new);
        let scroll = &mut self.scroll;
        let (events, focused, close) = ctx.show_viewport_immediate(viewport_id(), builder, |ui, _| {
            let ctx = ui.ctx().clone();
            if raise {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            let events = body(ui, &[], view.as_ref(), Some((tab, core)), None, style, tokens, mac, scroll);
            let (focused, close) = ctx.input(|i| (i.focused, i.viewport().close_requested()));
            if close {
                // Hide instead of closing: the shell keeps running.
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
            (events, focused, close)
        });

        let mut out = Vec::new();
        // A block sent to an agent: step aside so its tab shows.
        if crate::chrome::ask_agent::take_sent(ctx, tab) {
            self.toggle.closed();
        }
        if close || self.toggle.focus(focused, settings.hide_on_resign) == Step::Hide {
            self.toggle.closed();
        }
        for event in events {
            match event {
                BodyEvent::Run(Action::ToggleQuickTerminal) => self.toggle(ctx, core),
                // The last tab closes: the shell goes and the window hides; the
                // next show starts a new shell (Swift).
                BodyEvent::Run(Action::CloseTab | Action::CloseWindow) => {
                    if let Some(session) = self.session.take() {
                        let _ = session.kill();
                    }
                    self.toggle.closed();
                }
                BodyEvent::Run(Action::NextTab | Action::PreviousTab) | BodyEvent::Select(_) => {}
                BodyEvent::Run(action) => out.push(WindowsAction::Run(action)),
            }
        }
        out
    }
}

fn home() -> Option<String> {
    std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).ok()
}

/// A shell in `cwd` (the home folder, or a restored one) with Boo's socket,
/// without a tab's ids (the quick terminal is outside the model, so `boo`
/// commands act on the main window).
fn spawn(ctx: &egui::Context, core: &GuiCore, size: boo_term::TermSize, cwd: Option<String>) -> Option<Arc<Session>> {
    let env = vec![
        ("BOO_TERM".to_string(), "1".to_string()),
        ("BOO_SOCK".to_string(), core.socket().to_string_lossy().into_owned()),
    ];
    let (program, args, env) = if cfg!(unix) {
        let mut args = Vec::new();
        for name in STRIPPED_ENV {
            args.push("-u".to_string());
            args.push((*name).to_string());
        }
        args.extend(env.into_iter().map(|(name, value)| format!("{name}={value}")));
        let shell = default_shell();
        let login = boo_term::login_flag(&shell);
        args.push(shell);
        args.extend(login.map(str::to_string));
        (Some("/usr/bin/env".to_string()), args, Vec::new())
    } else {
        (None, Vec::new(), env)
    };
    let options = SpawnOptions { program, args, cwd, env, size };
    let ctx = ctx.clone();
    Session::spawn_with_waker(options, SCROLLBACK, move || ctx.request_repaint()).ok().map(Arc::new)
}
