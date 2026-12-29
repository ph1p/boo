use super::*;

impl eframe::App for BooApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.cumulative_pass_nr() == 0 && !self.secondary {
            boo_core::debug_log!("startup", "first frame at {}ms", boo_core::log::since_start());
        }
        keep_tab_for_terminal(&ctx);
        self.frame_hud.begin(&ctx, frame);
        crate::visuals::sync(&ctx, &self.core, &mut self.palette);
        let cfg = self.frame_settings();
        self.follow_font_setting(cfg.font_size);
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
            self.core.set_away(away);
            // Focused: the sound comes with a toast that names its agent.
            // Its Show button jumps to that agent's tab.
            if let Some(notice) = self.notifier.observe(&self.model.agents, self.model.focused_tab(), !away) {
                let kind = if notice.error { boo_plugin::ToastKind::Error } else { boo_plugin::ToastKind::Info };
                self.plugins.toast_kind_with_action(&notice.text, kind, "Show", Action::FocusTab(notice.tab));
            }
            if let Some(wake) = self.notifier.next_wake() {
                ctx.request_repaint_after(wake);
            }
        }
        // The window material follows the settings live: the blur comes and
        // goes with them, and the chrome's fills let it through.
        let material = self.core.read_settings(crate::native::vibrancy::Material::of);
        let material = crate::native::vibrancy::sync(&ctx, frame, material);
        crate::native::window::hold_still(&ctx, egui::ViewportId::ROOT, frame);
        let (app_icon, debug_logging) =
            self.core.read_settings(|settings| (settings.app_icon(), settings.debug_logging()));
        crate::native::app_icon::sync(app_icon);
        boo_core::log::set_enabled(debug_logging);
        // Embedded native views (web pages) are child views of this window.
        crate::plugins::native_window(boo_plugin::NativeWindowEvent::Main(frame));
        self.tokens = Tokens::from_theme(self.plugins.theme()).with_material(material);
        // Windows: every Boo window's caption takes the theme's colors.
        #[cfg(windows)]
        crate::native::caption::theme(&self.tokens);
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
        let tabs = key_model.ws.pane(key_model.ws.active_pane_id()).map_or(0, |pane| pane.root_count());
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
        let recent: Vec<String> = self
            .core
            .recent_workspaces()
            .into_iter()
            .map(|(name, folder, _)| crate::native::menu::open_recent_label(&name, &folder))
            .collect();
        self.menu.set_open_recent(&recent);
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
        self.claim_clipboard_read();
        self.claim_remote_install();
        self.handle_input(&ctx, style.cell);
        self.input.autoscroll(&ctx, &self.model);
        if self.closing {
            return;
        }
        crate::chrome::path_drop::begin(&ctx);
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
            crate::native::window::set_title(&ctx, Some(frame as &dyn raw_window_handle::HasWindowHandle), &title);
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
    /// so Ctrl+C reaches the shell). A focused text field, or a viewer tab
    /// (the editor, a Markdown preview's selectable text), needs them as Copy
    /// and Cut events instead; it reads those itself, and no terminal copy runs.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        crate::native::text_input::drain(raw_input);
        if !ctx.text_edit_focused() && crate::chrome::find_bar::focused_viewer(&self.model).is_none() {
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

    /// Quit from the Dock, at logout or by AppleScript ends the process
    /// right after this, so `main` never gets to save: save here.
    fn on_exit(&mut self) {
        self.core.save_session();
    }
}
