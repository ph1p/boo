use super::*;

impl BooApp {
    pub(super) fn run(&mut self, ctx: &egui::Context, action: Action, mods: Modifiers) {
        // Find in a browser, editor or Markdown tab is that viewer's own find:
        // the Edit menu owns Cmd+F, so the viewer never sees the key itself.
        if action == Action::Find {
            if let Some(command) = crate::chrome::find_bar::viewer_find(&self.model) {
                self.apply(ctx, ChromeAction::Command(command));
                return;
            }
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
            Action::FocusTab(tab) => {
                if self.core.focus_tab(tab) {
                    self.refresh();
                }
            }
            Action::NewTab => {
                // No folder: the core opens it in the workspace folder.
                let message = match self.follow_cwd() {
                    Some(cwd) => json!({ "cwd": cwd }),
                    None => json!({}),
                };
                self.control("new_tab", message);
            }
            Action::CloseTab => {
                if let Some(tab) = self.model.focused_tab() {
                    self.close(ctx, tab);
                }
            }
            Action::SplitRight | Action::SplitDown => {
                let direction = if action == Action::SplitRight { "right" } else { "down" };
                let message = match self.follow_cwd() {
                    Some(cwd) => json!({ "direction": direction, "cwd": cwd }),
                    None => json!({ "direction": direction }),
                };
                self.control("split_pane", message);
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
                    if let Some(bytes) = view.encode_key(key, mods, self.model.mac) {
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
            Action::FontBigger => self.save_font_size(Some(self.font.size + FONT_STEP)),
            Action::FontSmaller => self.save_font_size(Some(self.font.size - FONT_STEP)),
            Action::FontReset => self.save_font_size(None),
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
            | Action::ComposeScript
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

    /// The focused tab's folder when new tabs and panes of this workspace
    /// follow it; `None` when they open in the workspace folder.
    fn follow_cwd(&self) -> Option<String> {
        use boo_core::settings::NewTabCwdMode;
        let settings = &self.model.ws.settings;
        let mode = self.core.handler().with_state(|state| state.settings.effective_new_tab_cwd_mode(Some(settings)));
        (mode == NewTabCwdMode::SamePath).then(|| self.model.next_cwd())
    }
}
