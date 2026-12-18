use super::*;

impl GuiCore {
    /// Every window in order, and the active (key) one.
    pub fn windows(&self) -> WindowList {
        self.handler.with_state(|state| WindowList {
            windows: state
                .windows
                .iter()
                .map(|window| WindowInfo { id: window.id, frame: window.frame, full_screen: window.full_screen })
                .collect(),
            active: state.window().map(|window| window.id),
        })
    }

    /// Makes window `id` the active one, the target of the menu bar, the
    /// palette and untargeted socket commands. True when it changed.
    pub fn activate_window(&self, id: Id) -> bool {
        let changed = self.handler.update(|state, _, events| {
            let Some(index) = state.window_index(id) else { return false };
            if index == state.active_window {
                return false;
            }
            state.active_window = index;
            if let Some(workspace) = state.active_workspace() {
                events.workspace_switched(workspace.id);
            }
            true
        });
        if changed {
            self.shared.wake();
        }
        changed
    }

    /// Records where window `id` is, for the session (see
    /// [`boo_app::Window::frame`]).
    pub fn set_window_frame(&self, id: Id, frame: Option<[f64; 4]>, full_screen: bool) {
        self.handler.with_state(|state| {
            let Some(index) = state.window_index(id) else { return };
            let window = &mut state.windows[index];
            if frame.is_some() {
                window.frame = frame;
            }
            window.full_screen = full_screen;
        });
    }

    /// Closes window `id` and every terminal in it, as Swift tears a closed
    /// window down. False for the last window: closing it quits instead.
    pub fn close_window(&self, id: Id) -> bool {
        let closed = self.handler.update(|state, _, _| {
            // Its workspaces go to Open Recent, the last one on top.
            let workspaces = state.window_index(id).map(|index| state.windows[index].workspaces.clone());
            let closed = state.close_window(id);
            if closed {
                for ws in workspaces.iter().flatten() {
                    state.recent.record(ws);
                }
                super::workspace_ops::save_recent(state);
            }
            closed
        });
        if closed {
            self.shared.wake();
        }
        closed
    }

    /// The tabs in window `id`.
    /// The ids of every tab in window `id`, in workspace and pane order.
    pub fn window_tabs(&self, id: Id) -> Vec<Id> {
        self.handler.with_state(|state| {
            state.window_index(id).map_or_else(Vec::new, |index| {
                state.windows[index]
                    .workspaces
                    .iter()
                    .flat_map(|ws| ws.panes().values())
                    .flat_map(|pane| pane.tabs().iter().map(|tab| tab.id))
                    .collect()
            })
        })
    }

    pub fn window_tab_count(&self, id: Id) -> usize {
        self.handler.with_state(|state| {
            state.window_index(id).map_or(0, |index| {
                state.windows[index].workspaces.iter().flat_map(|ws| ws.panes().values()).map(|p| p.tabs().len()).sum()
            })
        })
    }

    /// Keeps the terminals of `tabs` alive after they close, for Undo Close.
    pub fn keep_for_undo(&self, tabs: &[Id]) {
        self.handler.update(|_, frontend, _| frontend.keep_for_undo(tabs));
    }

    /// Closes a tab (its pane goes with its last tab); the agents hear of it.
    pub fn close_tab(&self, tab: Id) {
        self.handler.update(|state, _, _| state.close_tab(tab));
    }

    /// Shows tab `index` of `pane` and focuses the pane.
    pub fn select_tab(&self, pane: Id, index: usize) {
        self.handler.update(|state, _, events| {
            let Some(ws) = state.active_workspace_mut() else { return };
            let Some(p) = ws.pane_mut(pane) else { return };
            if index < p.tabs().len() {
                p.set_active_tab(index);
            }
            let changed = ws.active_pane_id() != pane;
            // A minimised pane comes back to be shown; a floating one comes to the top.
            ws.restore_minimised(pane);
            ws.raise_floating(pane);
            ws.set_active_pane_id(pane);
            if changed {
                events.focus_changed(pane);
            }
        });
    }

    /// Moves the focused pane's active tab by `delta`, wrapping around.
    pub fn cycle_tab(&self, delta: isize) {
        self.handler.update(|state, _, _| {
            if let Some(ws) = state.active_workspace_mut() {
                crate::actions::cycle_tab(ws, delta);
            }
        });
    }

    /// Replaces workspace `workspace`'s split tree, e.g. after a divider
    /// drag. By id: the window dragged in need not be the active one.
    pub fn set_split_tree(&self, workspace: Id, tree: boo_core::split_tree::SplitTree) {
        self.handler.with_state(|state| {
            let all = state.windows.iter_mut().flat_map(|w| w.workspaces.iter_mut());
            if let Some(ws) = all.into_iter().find(|ws| ws.id == workspace) {
                ws.set_split_tree(tree);
            }
        });
    }

    /// A pane in any window or workspace, with its workspace's id and the
    /// running terminals of its tabs: a detached pane draws from this while
    /// another workspace shows.
    pub fn pane_anywhere(&self, pane: Id) -> Option<(Id, boo_core::pane::Pane, HashMap<Id, Arc<Session>>)> {
        self.handler.with_frontend(|state, frontend| {
            let ws = state.windows.iter().flat_map(|w| &w.workspaces).find(|ws| ws.pane(pane).is_some())?;
            let found = ws.pane(pane)?.clone();
            let sessions = found.tabs().iter().filter_map(|tab| Some((tab.id, frontend.session(tab.id)?))).collect();
            Some((ws.id, found, sessions))
        })
    }

    /// Picks a pane's tab in any workspace, without moving focus or switching
    /// workspaces (unlike [`GuiCore::select_tab`]).
    pub fn set_active_tab_anywhere(&self, pane: Id, index: usize) {
        self.handler.update(|state, _, _| {
            let found = state.windows.iter_mut().flat_map(|w| &mut w.workspaces).find_map(|ws| ws.pane_mut(pane));
            if let Some(p) = found.filter(|p| index < p.tabs().len()) {
                p.set_active_tab(index);
            }
        });
        self.shared.wake();
    }

    /// Hands the frontend the Undo Close window from the settings.
    pub(super) fn apply_retention(handler: &AppHandler) {
        handler.with_frontend(|state, frontend| {
            let seconds = u64::try_from(state.settings.undo_close_seconds()).unwrap_or(0);
            frontend.set_close_retention(std::time::Duration::from_secs(seconds));
        });
    }

    /// Reads terminal reports into the model; true when something changed.
    pub fn tick(&self) -> bool {
        Self::apply_retention(&self.handler);
        let changed = self.handler.tick();
        self.autosave();
        changed
    }

    /// How often [`Self::autosave`] looks for changes to write.
    const AUTOSAVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

    /// Writes the session when it changed, at most every few seconds: the
    /// save at quit does not run when the app ends any other way.
    fn autosave(&self) {
        if !self.save {
            return;
        }
        {
            let mut last = lock(&self.autosaved);
            if last.elapsed() < Self::AUTOSAVE_INTERVAL {
                return;
            }
            *last = std::time::Instant::now();
        }
        if let Err(error) = self.handler.save_if_changed() {
            eprintln!("boo-gui: cannot save the session: {error}");
        }
    }

    /// Writes the session now unless saving is off. For an exit that never
    /// returns from the event loop (macOS ends the process right after
    /// `applicationWillTerminate`), where [`Self::shutdown`] does not run.
    pub fn save_session(&self) {
        if self.save {
            if let Err(error) = self.handler.save() {
                eprintln!("boo-gui: cannot save the session: {error}");
            }
        }
    }

    /// Stops serving the socket and saves unless saving is off (a dev build
    /// without `--save`, or `--no-save`).
    pub fn shutdown(&self) -> std::io::Result<()> {
        boo_app::tmux::detach_all();
        self.handler.with_frontend(|_, frontend| frontend.discard_retired());
        if let Some(mut server) = lock(&self.server).take() {
            server.stop();
        }
        if self.save {
            self.handler.save()?;
        }
        #[cfg(unix)]
        boo_app::remote_hosts::shutdown_all();
        Ok(())
    }
}
