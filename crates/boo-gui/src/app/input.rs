use super::*;

impl BooApp {
    /// Runs an item chosen in the menu bar. An action goes where its shortcut
    /// would: to the focused detached pane or quick terminal, else to this
    /// window, unless a dialog or rename field holds the keyboard here.
    pub(super) fn menu_command(&mut self, ctx: &egui::Context, command: crate::native::menu::MenuCommand) {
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
            MenuCommand::OpenRecent(place) => {
                if self.core.reopen_recent(place) {
                    self.refresh();
                }
            }
            MenuCommand::ClearRecent => self.core.clear_recent(),
        }
    }

    /// Leaves the running mode; copy mode scrolls back to where it began.
    pub(super) fn end_mode(&mut self) {
        if let Some(mode) = self.mode.take() {
            if let Some(view) = self.model.views.get(&mode.tab()) {
                mode.end(view);
            }
        }
    }

    /// Runs a key or text in the running mode; when it leaves, copies its text
    /// or types it into the prompt.
    pub(super) fn mode_input(&mut self, ctx: &egui::Context, input: ModeInput) {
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
    pub(super) fn divider_feedback(&self, ctx: &egui::Context) {
        let layout = self.chrome.layout.as_ref();
        divider_cursor(ctx, self.input.divider_direction(ctx, &self.model, layout));
        if let Some((divider, dragging)) = self.input.active_divider(ctx, &self.model, layout) {
            panes::paint_divider_grip(ctx, &divider, dragging, self.tokens.accent_emphasis);
        }
    }

    /// The grid follows on the next frame: `draw` refits every terminal to its pane.
    pub(super) fn set_font_size(&mut self, size: f32) {
        self.font.size = size.clamp(FONT_MIN, FONT_MAX);
    }

    /// Zooms the terminal font to `size` (None: the default) and saves it
    /// as the font size setting, so the next launch keeps it.
    pub(super) fn save_font_size(&mut self, size: Option<f32>) {
        let size = size.map(|size| f64::from(size.clamp(FONT_MIN, FONT_MAX)));
        let saved = self.core.handler().update(|state, _, _| {
            // Zero reads back as the default.
            state.settings.set_font_size(size.unwrap_or(0.0));
            let size = state.settings.font_size();
            state.settings.set_font_size(size);
            size
        });
        self.font_base = saved as f32;
        self.set_font_size(self.font_base);
    }

    /// A changed font size setting replaces the zoomed size.
    pub(super) fn follow_font_setting(&mut self, size: f32) {
        if self.font_base != size {
            self.font_base = size;
            self.set_font_size(size);
        }
    }

    /// Sends this frame's keyboard, paste, wheel and mouse input to the terminals.
    pub(super) fn handle_input(&mut self, ctx: &egui::Context, cell: CellMetrics) {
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
        // The draw that follows must not start a tab drag from the same press.
        if self.input.dragging_divider() {
            crate::chrome::drag::claim_press(ctx);
        }
    }

    pub(super) fn key(
        &mut self,
        ctx: &egui::Context,
        key: Key,
        physical: Option<Key>,
        mods: Modifiers,
        to_terminal: bool,
    ) {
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
        if to_terminal && self.history_search_key(key, mods) {
            if self.plugins.run_command(crate::native::menu::HISTORY, &self.core, ctx).1 {
                self.refresh();
            }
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
            // Backspace and Delete remove what is selected on the command line.
            if matches!(key, Key::Backspace | Key::Delete) && !(mods.ctrl || mods.alt || mods.command) {
                if let Some(edit) = view.take_selection_edit(mac) {
                    view.write_input(&edit);
                    return;
                }
            }
            if let Some(bytes) = view.encode_key(key, mods, mac) {
                self.model.write_typed(&bytes);
            }
        }
    }

    /// Plain Ctrl+R opens the history search only while the focused shell
    /// waits at a prompt and the setting allows it. Anywhere else (vim, ssh,
    /// an agent) the key goes to the program, which has its own Ctrl+R.
    fn history_search_key(&self, key: Key, mods: Modifiers) -> bool {
        key == Key::R
            && mods.ctrl
            && !(mods.shift || mods.alt || mods.mac_cmd)
            && self.mode.is_none()
            && self.model.focused_view().is_some_and(|view| view.at_prompt())
            && self.core.handler().with_state(|s| s.settings.history_search_shortcut_enabled())
    }

    /// Reads terminal reports into the model (titles, folders, exits), hands
    /// copied text to the clipboard, queues clipboard reads for a dialog and
    /// takes the model as it is now.
    pub(super) fn sync(&mut self, ctx: &egui::Context) {
        for text in self.core.take_clipboard() {
            ctx.copy_text(text);
        }
        // Any program, also one behind ssh, could read the clipboard, so the
        // user allows each read, as in Ghostty. egui has no synchronous read:
        // the text comes from the OS clipboard, once, when the program asks.
        for tab in self.core.take_clipboard_reads() {
            let asked = self.clipboard_reads.iter().any(|(queued, _)| *queued == tab)
                || self.model.clipboard_read.as_ref().is_some_and(|(shown, _)| *shown == tab);
            if !asked {
                self.clipboard_reads.push_back((tab, read_clipboard()));
            }
        }
        // A host that lacks Boo Server waits for the user instead of retrying.
        #[cfg(unix)]
        self.remote_installs.extend(boo_app::remote_hosts::take_install_prompts());
        self.core.tick();
        for link in crate::rule_effects::apply(&self.core, &mut self.plugins) {
            self.open_link(&link);
        }
        if self.core.should_quit() {
            self.quit(ctx);
        }
        self.refresh();
    }
}

/// The OS clipboard's text; `None` when it holds none or cannot be read.
fn read_clipboard() -> Option<String> {
    arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_text()).ok()
}
