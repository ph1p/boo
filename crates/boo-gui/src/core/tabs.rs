use super::*;

/// The shell of a local terminal tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalShell {
    pub tab: Id,
    pub pid: i32,
    /// The name of the workspace the tab is in.
    pub workspace: String,
}

/// Screen lines searched for the last command's output.
const CAPTURE_LINES: usize = 5000;

/// The output of the last command `log` saw in `tab`, read off `screen`.
pub(super) fn last_output(log: &[boo_app::CommandRecord], tab: Id, screen: &str) -> Option<boo_plugin::Capture> {
    let last = log.iter().rev().find(|record| record.tab == tab)?;
    let finished = last.end.is_some();
    let text = boo_core::agents::handoff::output(&last.command, screen, finished)?;
    Some(boo_plugin::Capture {
        text,
        command: Some(last.command.clone()),
        exit_code: last.end.and_then(|(code, _)| code),
        finished,
    })
}

/// Plugin support: settings access and content tabs.
impl GuiCore {
    /// Shell-integration command starts and ends after `seq`.
    pub fn command_log_since(&self, seq: u64) -> Vec<boo_app::CommandRecord> {
        self.handler.with_state(|state| state.command_log_since(seq))
    }

    /// The selection of terminal `tab`, else the output of its last
    /// command.
    pub fn capture(&self, tab: Id) -> Option<boo_plugin::Capture> {
        let (selection, screen) = self.handler.with_frontend(|_, frontend| {
            let selection = frontend.session(tab).and_then(|session| session.selection_text());
            (selection, frontend.read_screen(tab, Some(CAPTURE_LINES)))
        });
        if let Some(text) = selection.filter(|text| !text.trim().is_empty()) {
            return Some(boo_plugin::Capture::selection(text));
        }
        last_output(&self.command_log_since(0), tab, &screen?)
    }

    /// Reads the app settings.
    pub fn read_settings<T>(&self, f: impl FnOnce(&AppSettings<MemoryStore>) -> T) -> T {
        self.handler.with_state(|state| f(&state.settings))
    }

    /// The sidebar column `ws` shows: its own, else the global one.
    pub fn sidebar_layout(&self, ws: &Workspace) -> SidebarLayout {
        let (global, slot) = self.read_settings(|s| (s.sidebar_layout(), s.workspaces_slot()));
        let mut layout = ws.sidebar_layout.clone().unwrap_or(global);
        // A pane holding the list takes it from the column.
        layout.show_workspaces(slot == WorkspacesSlot::Sidebar && !ws.shows_panel(WORKSPACES));
        layout
    }

    /// Changes the active workspace's sidebar column: its own when it has
    /// one, else the global one every other workspace follows too.
    pub fn edit_sidebar_layout(&self, f: impl FnOnce(&mut SidebarLayout)) {
        self.handler.update(|state, _, _| {
            // The stack as drawn, the workspace list in or out, so the
            // slots a drop computed line up.
            let in_pane = state.active_workspace_mut().is_some_and(|ws| ws.shows_panel(WORKSPACES));
            let shown = state.settings.workspaces_slot() == WorkspacesSlot::Sidebar && !in_pane;
            if let Some(own) = state.active_workspace_mut().and_then(|ws| ws.sidebar_layout.as_mut()) {
                own.show_workspaces(shown);
                f(own);
                return;
            }
            let mut global = state.settings.sidebar_layout();
            global.show_workspaces(shown);
            f(&mut global);
            state.settings.set_sidebar_layout(&global);
        });
        self.shared.wake();
    }

    /// Replaces tab `tab`'s content with `state` when both have the same type.
    pub fn set_content(&self, tab: Id, state: ContentState) {
        self.handler.with_state(|app| {
            let Some(at) = app.locate_tab(tab) else { return };
            let Some(pane) = app.windows[at.window].workspaces[at.workspace].pane_mut(at.pane) else { return };
            let same = pane
                .tabs()
                .get(at.tab_index)
                .is_some_and(|t| t.state.content_state.content_type() == state.content_type());
            if same && pane.tabs()[at.tab_index].state.content_state != state {
                pane.update_content_state(at.tab_index, state, |_| None);
            }
        });
        self.shared.wake();
    }

    /// The shells of every local terminal, in all windows and workspaces.
    pub fn terminal_shells(&self) -> Vec<TerminalShell> {
        self.handler.with_frontend(|state, frontend| {
            let mut shells = Vec::new();
            for workspace in state.windows.iter().flat_map(|window| &window.workspaces) {
                for tab in workspace.panes().values().flat_map(|pane| pane.tabs()) {
                    let Some(pid) = frontend.shell_pid(tab.id) else { continue };
                    shells.push(TerminalShell { tab: tab.id, pid, workspace: workspace.display_name() });
                }
            }
            shells.sort_by_key(|shell| shell.pid);
            shells
        })
    }

    /// Shows tab `tab`: its window, workspace, pane and the tab itself.
    pub fn focus_tab(&self, tab: Id) -> bool {
        let found = self.handler.update(|state, _, events| {
            let Some(at) = state.locate_tab(tab) else { return false };
            state.active_window = at.window;
            let window = &mut state.windows[at.window];
            if window.active_workspace != Some(at.workspace) {
                window.active_workspace = Some(at.workspace);
                events.workspace_switched(window.workspaces[at.workspace].id);
            }
            let workspace = &mut window.workspaces[at.workspace];
            let changed = workspace.active_pane_id() != at.pane;
            // A minimised pane comes back to be shown; a floating one comes to the top.
            workspace.restore_minimised(at.pane);
            workspace.raise_floating(at.pane);
            workspace.set_active_pane_id(at.pane);
            if changed {
                events.focus_changed(at.pane);
            }
            if let Some(pane) = workspace.pane_mut(at.pane) {
                pane.set_active_tab(at.tab_index);
            }
            true
        });
        self.shared.wake();
        found
    }

    /// Opens `path` in an editor tab with the cursor on `line` (1-based).
    pub fn open_file_at(&self, path: &str, line: usize) -> Option<Id> {
        let tab = self.open_tab(ContentType::Editor, path)?;
        let state = self.handler.with_state(|app| {
            let at = app.locate_tab(tab)?;
            let pane = app.windows[at.window].workspaces[at.workspace].pane(at.pane)?;
            Some(pane.tabs().get(at.tab_index)?.state.content_state.clone())
        });
        if let Some(ContentState::Editor(mut editor)) = state {
            editor.cursor_line = i64::try_from(line.max(1)).unwrap_or(1);
            editor.cursor_column = 1;
            self.set_content(tab, ContentState::Editor(editor));
        }
        Some(tab)
    }

    /// Changes the app settings; every setter writes `settings.json` when saving is on.
    pub fn write_settings<T>(&self, f: impl FnOnce(&mut AppSettings<MemoryStore>) -> T) -> T {
        let (result, agents) = self.handler.with_state(|state| {
            let before = state.settings.agents_enabled();
            let result = f(&mut state.settings);
            // Cheap, and keeps new browser tabs on the current home page.
            state.settings.publish_new_tab_url();
            let after = state.settings.agents_enabled();
            (result, (before != after).then_some(after))
        });
        if let (Some(enabled), Some(integration)) = (agents, &self.integration) {
            super::sync_integration(integration.clone(), enabled);
        }
        self.shared.wake();
        result
    }

    /// Opens a `kind` tab for `target` in the focused pane, or focuses the tab
    /// of the active workspace already showing it. Returns the tab.
    pub fn open_tab(&self, kind: ContentType, target: &str) -> Option<Id> {
        let tab = self.handler.update(|state, _, events| {
            let ws = state.active_workspace_mut()?;
            for (pane_id, pane) in ws.panes() {
                if let Some(index) = pane
                    .tabs()
                    .iter()
                    .position(|tab| tab.state.content_type == kind && shows(&tab.state.content_state, target))
                {
                    let (pane_id, id) = (*pane_id, pane.tabs()[index].id);
                    let p = ws.pane_mut(pane_id)?;
                    p.set_active_tab(index);
                    if ws.active_pane_id() != pane_id {
                        ws.set_active_pane_id(pane_id);
                        events.focus_changed(pane_id);
                    }
                    return Some(id);
                }
            }
            // Never into a pane of plugin panels: into the last pane that takes tabs.
            let pane_id = ws.tab_pane_id();
            if ws.active_pane_id() != pane_id {
                ws.set_active_pane_id(pane_id);
                events.focus_changed(pane_id);
            }
            let folder = std::path::Path::new(target).parent().map(|p| p.to_string_lossy().into_owned());
            let pane = ws.pane_mut(pane_id)?;
            let index = pane.add_tab_of(kind, folder.as_deref().unwrap_or("/"), None);
            let tab = pane.tabs().get(index)?.id;
            let state = match kind {
                ContentType::Browser => ContentState::Browser(BrowserContentState {
                    title: target.to_string(),
                    url: target.to_string(),
                    ..BrowserContentState::default()
                }),
                _ => ContentState::for_file(target, kind)?,
            };
            let t = pane.tab_mut(index)?;
            t.state.title = state.title().to_string();
            t.state.content_state = state;
            Some(tab)
        });
        self.shared.wake();
        tab
    }

    /// Opens `url` in a new browser tab of the focused pane, even when another
    /// tab shows it, and selects it.
    pub fn new_browser_tab(&self, url: &str) -> Option<Id> {
        let tab = self.handler.update(|state, _, events| {
            let ws = state.active_workspace_mut()?;
            let pane_id = ws.tab_pane_id();
            if ws.active_pane_id() != pane_id {
                ws.set_active_pane_id(pane_id);
                events.focus_changed(pane_id);
            }
            let pane = ws.pane_mut(pane_id)?;
            let index = pane.add_tab_of(ContentType::Browser, "/", None);
            let t = pane.tab_mut(index)?;
            t.state.content_state = ContentState::Browser(BrowserContentState {
                title: ContentType::Browser.default_tab_title().to_string(),
                url: url.to_string(),
                ..BrowserContentState::default()
            });
            t.state.title = t.state.content_state.title().to_string();
            Some(t.id)
        });
        self.shared.wake();
        tab
    }
}

/// The `list_shortcuts` reply: every command with its menu and the shortcut it
/// has now in the live keymap (`shortcut` empty when unbound), for `boo shortcuts`.
pub(super) fn list_shortcuts() -> Message {
    let mac = cfg!(target_os = "macos");
    let rows: Vec<Value> = crate::keymap::current()
        .entries()
        .into_iter()
        .map(|entry| {
            let label = boo_plugin::Shortcut::parse(&entry.spec).map(|s| s.label(mac)).unwrap_or_default();
            serde_json::json!({
                "id": entry.id,
                "title": entry.title,
                "menu": entry.menu,
                "shortcut": entry.spec,
                "label": label,
                "default": entry.default_spec,
            })
        })
        .collect();
    let mut reply = Message::new();
    reply.insert("ok".into(), Value::Bool(true));
    reply.insert("shortcuts".into(), Value::Array(rows));
    reply
}
