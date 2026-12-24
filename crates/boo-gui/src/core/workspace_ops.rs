use super::*;

impl GuiCore {
    /// The window-only `remote_control` command: `action` is `start`, `stop`,
    /// `toggle` or `status` (the default). Replies `running` and, while it
    /// runs, the `url` a client opens. Remote clients run the allow-listed
    /// control commands through the handler, as the socket does; secrets in
    /// the replies are masked while `redactSecrets` is on.
    pub(super) fn remote_control(&self, message: &Message) -> Message {
        let mut remote = lock(&self.remote);
        if remote.as_ref().is_some_and(|r| !r.is_running()) {
            *remote = None;
        }
        let action = message.get("action").and_then(Value::as_str).unwrap_or("status");
        let running = remote.is_some();
        let want = match action {
            "start" => true,
            "stop" => false,
            "toggle" => !running,
            _ => running,
        };
        let mut reply = Message::new();
        if !want {
            if let Some(server) = remote.take() {
                server.stop();
            }
        }
        if want && remote.is_none() {
            let port = u16::try_from(self.read_settings(|s| s.remote_control_port())).unwrap_or(8899);
            let handler = self.handler.clone();
            let shared = self.shared.clone();
            let dispatch: boo_app::remote_control::Dispatch = Arc::new(move |cmd: &str, message: &Message| {
                let mut reply = handler.control(cmd, message);
                if handler.with_state(|state| state.settings.redact_secrets()) {
                    reply.values_mut().for_each(boo_core::redact::redact_json);
                }
                shared.wake();
                reply
            });
            match RemoteControl::start(port, dispatch) {
                Ok(server) => *remote = Some(server),
                Err(error) => {
                    reply.insert("ok".into(), Value::Bool(false));
                    reply.insert("error".into(), Value::from(format!("cannot listen on port {port}: {error}")));
                    reply.insert("running".into(), Value::Bool(false));
                    return reply;
                }
            }
        }
        reply.insert("ok".into(), Value::Bool(true));
        reply.insert("running".into(), Value::Bool(remote.is_some()));
        if let Some(server) = remote.as_ref() {
            reply.insert("url".into(), Value::from(server.url()));
        }
        reply
    }

    /// Every agent in the inbox with its crew handle, read again only after
    /// the inbox or the crew changed.
    pub fn agent_rows(&self) -> Arc<Vec<AgentRow>> {
        let revision = self.agent_revision();
        let mut cache = lock(&self.agents);
        if cache.revision != Some(revision) {
            // Not `control`: that wakes the window, which would read again.
            let reply = self.handler.control("agent_inbox", &Message::new());
            cache.rows = Arc::new(parse_agent_rows(&Value::Object(reply)));
            // Reading assigns handles, which moves the crew revision.
            cache.revision = Some(self.agent_revision());
        }
        Arc::clone(&cache.rows)
    }

    fn agent_revision(&self) -> (u64, u64) {
        self.handler.with_agents(|runtime| (runtime.agents().inbox.revision(), runtime.agents().crew.revision()))
    }

    /// Names workspace `id`; an empty name goes back to the folder name.
    /// Swift's rename sends no event, so neither does this.
    pub fn rename_workspace(&self, id: Id, name: &str) -> bool {
        let renamed = self.handler.update(|state, _, _| {
            state.window_mut().is_some_and(|window| workspaces::rename_workspace(window, id, name))
        });
        self.shared.wake();
        renamed
    }

    /// Closes workspace `id` with its terminals. A pinned workspace and a
    /// window's last one stay. When the shown workspace changes, subscribers
    /// get `workspace_switched`.
    pub fn close_workspace(&self, id: Id) -> Result<(), CloseRefusal> {
        let result = self.handler.update(|state, _, events| {
            let window = state.window_mut().ok_or(CloseRefusal::Unknown)?;
            let window_id = window.id;
            let closing =
                window.workspaces.iter().position(|ws| ws.id == id).map(|at| (at, window.workspaces[at].clone()));
            let shown = workspaces::close_workspace(window, id)?;
            let member = id.to_string();
            // Recently Closed keeps its layout, its place and its group.
            if let Some((index, ws)) = closing {
                let group = state.settings.workspace_group_for_member(&member).map(|group| group.id);
                if let Some(item) = ClosedItem::closing_workspace(&ws, window_id, index, group) {
                    state.closed.push(item);
                }
                state.recent.record(&ws);
                save_recent(state);
            }
            // A closed workspace leaves its group.
            state.settings.remove_workspaces_from_groups(&[member]);
            if let Some(shown) = shown {
                events.workspace_switched(shown);
            }
            Ok(())
        });
        self.shared.wake();
        result
    }

    /// Records a closed tab or pane in Recently Closed.
    pub fn record_closed(&self, item: ClosedItem) {
        self.handler.with_state(|state| state.closed.push(item));
    }

    /// Recently Closed, newest first, without the expired items: (kind,
    /// name, when it closed).
    pub fn recently_closed(&self) -> Vec<(ClosedKind, String, u64)> {
        self.handler.with_state(|state| {
            let lifetime = state.settings.closed_items_lifetime();
            state.closed.expire(closed::now(), lifetime);
            state.closed.newest_first().map(|entry| (entry.item.kind(), entry.item.name(), entry.closed_at)).collect()
        })
    }

    /// Reopens the Recently Closed item at `place` (0 the newest) and
    /// focuses it. An item that cannot come back (its folder is gone) is
    /// dropped, and for the newest the next one is tried. True when one
    /// reopened.
    pub fn reopen_closed(&self, place: usize) -> bool {
        loop {
            let reopened = self.handler.update(|state, frontend, events| {
                let lifetime = state.settings.closed_items_lifetime();
                state.closed.expire(closed::now(), lifetime);
                let item = state.closed.take(place)?;
                Some(reopen_item(state, frontend, events, &item))
            });
            match reopened {
                None => return false,
                Some(Some(tab)) => {
                    if let Some(tab) = tab {
                        self.focus_tab(tab);
                    }
                    self.shared.wake();
                    return true;
                }
                Some(None) if place == 0 => continue,
                Some(None) => return false,
            }
        }
    }

    /// Open Recent, newest first: (name, folder with `~` for home, when it
    /// closed).
    pub fn recent_workspaces(&self) -> Vec<(String, String, u64)> {
        self.handler.with_state(|state| {
            let home = state.paths.home().to_string_lossy().into_owned();
            state
                .recent
                .iter()
                .map(|entry| {
                    (entry.name(), boo_core::worktree::abbreviate(entry.folder(), Some(&home)), entry.closed_at)
                })
                .collect()
        })
    }

    /// Opens the Open Recent workspace at `place` (0 the newest) after the
    /// shown one, with its layout and fresh shells, and shows it. One whose
    /// folder is gone is dropped. True when one opened.
    pub fn reopen_recent(&self, place: usize) -> bool {
        let tab = self.handler.update(|state, _, events| {
            let entry = state.recent.take(place)?;
            save_recent(state);
            let mut ws = entry.reopen(&|path| std::path::Path::new(path).exists())?;
            if state.windows.iter().flat_map(|w| &w.workspaces).any(|open| open.id == ws.id) {
                ws.id = Id::new();
            }
            let id = ws.id;
            let tab = ws.pane(ws.active_pane_id()).and_then(|pane| pane.active_tab_id());
            let w = state.window_mut()?;
            let at = w.active_workspace.map_or(w.workspaces.len(), |shown| shown + 1).min(w.workspaces.len());
            w.workspaces.insert(at, ws);
            w.active_workspace = Some(at);
            keep_groups_together(state);
            events.workspace_switched(id);
            Some(tab)
        });
        self.shared.wake();
        let Some(tab) = tab else { return false };
        if let Some(tab) = tab {
            self.focus_tab(tab);
        }
        true
    }

    /// Empties Open Recent.
    pub fn clear_recent(&self) {
        self.handler.with_state(|state| {
            state.recent.clear();
            save_recent(state);
        });
        self.shared.wake();
    }

    /// Repaints the windows and wakes the session loop after a change made
    /// through [`GuiCore::handler`].
    pub fn wake(&self) {
        self.shared.wake();
    }

    /// Tabs in the whole app.
    pub fn tab_count(&self) -> usize {
        self.handler.with_state(|state| state.tab_ids().len())
    }
}

/// Opens a Recently Closed item again. Some with the tab to focus when it
/// came back, None when it cannot (its folder is gone).
fn reopen_item(
    state: &mut AppState,
    frontend: &mut dyn Frontend,
    events: &Events,
    item: &ClosedItem,
) -> Option<Option<Id>> {
    if let ClosedItem::Workspace { window, index, group, .. } = item {
        let mut ws = item.reopen_workspace(&|path| std::path::Path::new(path).exists())?;
        if state.windows.iter().flat_map(|w| &w.workspaces).any(|open| open.id == ws.id) {
            ws.id = Id::new();
        }
        state.recent.forget(&ws.folder_path);
        save_recent(state);
        let id = ws.id;
        let tab = ws.pane(ws.active_pane_id()).and_then(|pane| pane.active_tab_id());
        if let Some(place) = state.windows.iter().position(|w| w.id == *window) {
            state.active_window = place;
        }
        let w = state.window_mut()?;
        let at = (*index).min(w.workspaces.len());
        w.workspaces.insert(at, ws);
        w.active_workspace = Some(at);
        if let Some(group) = group.as_deref().filter(|g| state.settings.workspace_group(g).is_some()) {
            state.settings.assign_workspace(&id.to_string(), Some(group));
        }
        keep_groups_together(state);
        events.workspace_switched(id);
        return Some(tab);
    }
    let workspace = item.workspace();
    let open = state.windows.iter().position(|w| w.workspaces.iter().any(|ws| ws.id == workspace));
    let ws = match open {
        Some(place) => {
            state.active_window = place;
            let w = &mut state.windows[place];
            let at = w.workspaces.iter().position(|ws| ws.id == workspace)?;
            if w.active_workspace != Some(at) {
                w.active_workspace = Some(at);
                events.workspace_switched(workspace);
            }
            &mut w.workspaces[at]
        }
        // Its workspace closed as well: the tab comes back in the focused one.
        None => state.active_workspace_mut()?,
    };
    let tab = item.reopen(ws)?;
    // Terminals kept alive since the close come back with their processes.
    for id in item.tab_ids() {
        frontend.revive_terminal(id);
    }
    Some(Some(tab))
}

/// Whether `state` shows `target` (its file, or its URL).
pub(super) fn shows(state: &ContentState, target: &str) -> bool {
    match state {
        ContentState::Browser(b) => b.url == target,
        other => other.file_path().as_deref() == Some(target),
    }
}

/// Writes Open Recent now, so a crash keeps it; a no-op without `--save`.
pub(super) fn save_recent(state: &mut AppState) {
    if let Err(error) = state.save_recent() {
        eprintln!("boo: could not save Open Recent: {error}");
    }
}

/// Gathers each group's workspaces again after one was inserted by index:
/// one landing between two members of a group would split it, and the
/// workspace bar would draw that group twice.
fn keep_groups_together(state: &mut AppState) {
    let groups = state.settings.workspace_groups();
    if let Some(window) = state.window_mut() {
        boo_app::workspace_order::cluster(window, &groups);
    }
}
