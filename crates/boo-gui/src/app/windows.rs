use super::*;

impl BooApp {
    /// The editor tab asking to discard its changes, and its name.
    pub(super) fn discard(&self) -> Option<(Id, String)> {
        self.model.confirm_discard.and_then(|tab| self.editors.get(&tab).map(|editor| (tab, editor.name())))
    }

    /// Closes a tab; the last one closes the window. An editor with unsaved
    /// changes asks first.
    pub(super) fn close(&mut self, ctx: &egui::Context, tab: Id) {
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
        self.drop_tab(ctx, tab, true);
    }

    /// Takes away a tab that moved elsewhere (a panel into the sidebar or the
    /// aside): nothing closed, so no undo entry and no "Closed" toast.
    pub(super) fn close_moved(&mut self, ctx: &egui::Context, tab: Id) {
        self.previews.remove(&tab);
        self.drop_tab(ctx, tab, false);
    }

    fn drop_tab(&mut self, ctx: &egui::Context, tab: Id, undo: bool) {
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
        if !undo {
            self.core.close_tab(tab);
            self.refresh();
            return;
        }
        let undoable = self.nav.closing_tab(&self.model, &self.core, tab);
        self.core.keep_for_undo(&undoable);
        self.core.close_tab(tab);
        self.toast_closed(!undoable.is_empty());
        self.refresh();
    }

    /// Closes window `id`, as its close button asks; with an editor holding
    /// unsaved changes in it, asks about that first: Cancel keeps the window
    /// open, the other answers come back through [`Self::close`]. The last window quits
    /// instead, asking about every window's editors ([`Self::quit_asking`]).
    pub(super) fn close_window_asking(&mut self, ctx: &egui::Context, id: Id) {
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
    pub(super) fn quit_asking(&mut self, ctx: &egui::Context) {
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

    /// Puts the next clipboard read on this window's model when it holds the
    /// tab and asks nothing else about the clipboard; runs in each window's pass.
    pub(super) fn claim_clipboard_read(&mut self) {
        if self.model.clipboard_read.is_some() {
            return;
        }
        let Some(&(tab, _)) = self.clipboard_reads.front() else { return };
        let Some(window) = self.window else { return };
        // A tab no main window holds (a detached pane, a closed tab) is asked
        // about in the key window, so no read waits forever.
        let claims = self.core.window_tabs(window).contains(&tab)
            || (self.key && !self.core.windows().windows.iter().any(|w| self.core.window_tabs(w.id).contains(&tab)));
        if claims {
            self.model.clipboard_read = self.clipboard_reads.pop_front();
        }
    }

    /// Puts the next Boo Server install question on the key window's model.
    pub(super) fn claim_remote_install(&mut self) {
        if self.model.remote_install.is_none() && self.key {
            self.model.remote_install = self.remote_installs.pop_front();
        }
    }

    /// Puts a quit question for an editor of this window on its model; runs
    /// in each window's pass.
    pub(super) fn claim_quit_prompt(&mut self) {
        let Some(tab) = self.quit_prompt else { return };
        let Some(window) = self.window else { return };
        if self.core.window_tabs(window).contains(&tab) {
            self.quit_prompt = None;
            self.model.confirm_discard = Some(tab);
            self.model.quitting = true;
        }
    }

    /// Quits at once, without asking.
    pub(super) fn quit(&mut self, ctx: &egui::Context) {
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
    pub(super) fn bind_windows(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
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
    pub(super) fn show_main_windows(&mut self, ctx: &egui::Context, mut style: TermStyle) {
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
        self.claim_clipboard_read();
        self.claim_remote_install();
        self.handle_input(&ctx, style.cell);
        self.input.autoscroll(&ctx, &self.model);
        if self.closing {
            return;
        }
        crate::chrome::path_drop::begin(&ctx);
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
            let window = self.main_windows.os.get(ctx.viewport_id());
            crate::native::window::set_title(
                &ctx,
                window.map(|w| w as &dyn raw_window_handle::HasWindowHandle),
                &title,
            );
            self.title = title;
        }
    }
}
