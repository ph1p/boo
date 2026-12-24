use super::*;

impl BooApp {
    /// Opens a link clicked in a terminal: in a browser tab beside it, or in
    /// the system browser when `linkOpenMode` asks for that or Boo cannot
    /// embed pages here.
    /// With `autoDetectContentType` on, local images, PDFs, Markdown and
    /// recordings open in a viewer tab instead.
    pub(super) fn open_link(&mut self, url: &str) {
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
    pub(super) fn apply(&mut self, ctx: &egui::Context, action: ChromeAction) {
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
            // A tmux window closes by tmux killing it; Boo alone cannot.
            ChromeAction::AskClose(id) => match boo_app::tmux::owner(id) {
                Some(gateway) => {
                    boo_app::tmux::session_op(gateway, boo_app::tmux::SessionOp::AskKillWindow(id));
                    ctx.request_repaint();
                }
                None => self.model.confirm_close = Some(id),
            },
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
            ChromeAction::ShowTab(tab) => {
                self.core.focus_tab(tab);
                self.refresh();
            }
            ChromeAction::SelectTab { pane, index } => {
                self.core.select_tab(pane, index);
                self.refresh();
            }
            ChromeAction::CloseTab(tab) => self.close(ctx, tab),
            ChromeAction::MovedTab(tab) => self.close_moved(ctx, tab),
            ChromeAction::PinIsland { tab, island, slot } => {
                self.plugins.place_island(&self.core, &island, Some(slot));
                // The workspace list back in the column: its slot follows.
                if island == boo_core::sidebar_layout::WORKSPACES {
                    self.core.write_settings(|s| s.set_workspaces_slot(boo_core::settings::WorkspacesSlot::Sidebar));
                }
                self.close_moved(ctx, tab);
                self.refresh();
            }
            ChromeAction::TuckPanel { tab, panel, to } => {
                // One the aside cannot draw (the app's own) goes back instead.
                let aside = match to {
                    crate::chrome::sidebar_edges::Tuck::Aside(slot) => {
                        self.plugins.place_aside(&self.core, &panel, slot)
                    }
                    _ => false,
                };
                if !aside {
                    self.plugins.tuck(&self.core, &panel, None);
                }
                self.close_moved(ctx, tab);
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
                self.core.set_split_tree(self.model.ws.id, self.windows.restore(tree.clone()));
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
            ChromeAction::AnswerClipboardRead(tab, allowed) => {
                // A read the dialog no longer holds was answered already.
                if let Some((asked, text)) = self.model.clipboard_read.take_if(|(asked, _)| *asked == tab) {
                    let text = if allowed { text.as_deref() } else { None };
                    self.core.answer_clipboard_read(asked, text);
                }
            }
            ChromeAction::Paste(text) => {
                let Some(tab) = self.model.focused_tab() else { return };
                let ask = self.model.paste_runs(tab, &text) && self.core.read_settings(|s| s.confirm_multiline_paste());
                if ask {
                    self.model.confirm_paste = Some((tab, text));
                } else {
                    self.model.paste_into(tab, &text);
                }
            }
            ChromeAction::AnswerPaste(paste) => {
                // The tab that was asked about, wherever the focus is now.
                if let Some((tab, text)) = self.model.confirm_paste.take().filter(|_| paste) {
                    self.model.paste_into(tab, &text);
                }
            }
            ChromeAction::AnswerRemoteInstall(host, install) => {
                if self.model.remote_install.take_if(|asked| *asked == host).is_some() && install {
                    let reply = self.core.control("remote_install", serde_json::json!({ "host": host }));
                    if reply.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
                        let error = reply.get("error").and_then(serde_json::Value::as_str).unwrap_or("failed");
                        eprintln!("boo: cannot install Boo Server on {host}: {error}");
                    }
                }
            }
            ChromeAction::DetachWorkspace { index, frame } => {
                use crate::native::os_window::{primary_screen_height, to_session};
                let frame = to_session(frame, primary_screen_height());
                self.control("move_workspace_to_new_window", serde_json::json!({ "index": index, "frame": frame }));
            }
            ChromeAction::DetachTab { tab, frame } => {
                use crate::native::os_window::{primary_screen_height, to_session};
                let frame = to_session(frame, primary_screen_height());
                self.control(
                    "move_tab_to_new_window",
                    serde_json::json!({ "tab_id": tab.to_string(), "frame": frame }),
                );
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
            ChromeAction::ShowWorkspace(id) => {
                if let Some(index) = self.model.workspaces.iter().position(|ws| ws.id == id) {
                    self.control("switch_workspace", json!({ "index": index }));
                }
            }
            ChromeAction::Tmux { gateway, op } => {
                boo_app::tmux::session_op(gateway, op);
                ctx.request_repaint();
            }
        }
    }
}
