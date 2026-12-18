//! Layout commands: panels, splits, pane focus and moves, layouts and windows.

use super::*;

impl Control<'_> {
    /// Shows the sidebar panel `panel` as a tab of its own (an "island"):
    /// in a new split beside the target pane, toward `direction` (default
    /// right; `auto` picks the roomier side). A tab that already shows the
    /// panel in that workspace is focused instead. With no side given (no
    /// `direction`, or `auto`), a panel pane there takes the new panel as
    /// one more card.
    pub(super) fn open_panel(&mut self, message: &Message) -> Reply {
        let wanted = message.str("panel").filter(|p| !p.is_empty()).ok_or_else(|| fail("panel required"))?;
        // The workspace list is no plugin, but lands in a pane as one.
        let list = (wanted == WORKSPACES).then(|| PanelInfo {
            id: WORKSPACES.to_string(),
            name: "Workspaces".to_string(),
            icon: "square.grid.2x2".to_string(),
        });
        let known = list.or_else(|| resolve_panel(&self.state.panels, wanted).cloned());
        if known.is_none() && !self.state.panels.is_empty() {
            let names: Vec<&str> = self.state.panels.iter().map(|panel| panel.name.as_str()).collect();
            return Err(fail(format!("unknown panel {wanted}; panels: {}", names.join(", "))));
        }
        let known = known.unwrap_or_else(|| PanelInfo { id: wanted.to_string(), ..PanelInfo::default() });
        let (index, target) = self.target_pane(message)?;
        let shown = self.workspace(index).panes().iter().find_map(|(pane_id, pane)| {
            let at = pane.tabs().iter().position(|tab| tab.state.content_state.panel() == Some(known.id.as_str()));
            at.map(|at| (*pane_id, at))
        });
        let focus = message.bool("focus").unwrap_or(true);
        let (pane_id, created) = match shown {
            Some((pane_id, at)) => {
                if let Some(pane) = self.workspace_mut(index).pane_mut(pane_id) {
                    pane.set_active_tab(at);
                }
                (pane_id, false)
            }
            None => {
                let edge = self.split_edge(message, index, target)?;
                let title = message.str("title").filter(|t| !t.is_empty()).unwrap_or(&known.name);
                let icon = message.str("icon").filter(|i| !i.is_empty()).unwrap_or(&known.icon);
                let view = PluginViewContentState::panel(&known.id, title, icon);
                let ws = self.workspace_mut(index);
                let tab = Tab::new(TabState::panel(view, ws.folder_path.clone()));
                // A side asked for splits; else the panel pane takes it.
                let side = message.str("direction").is_some_and(|d| d != "auto");
                let pane_id = match ws.panel_pane().filter(|_| !side) {
                    Some(pane_id) => {
                        ws.pane_mut(pane_id).ok_or_else(|| fail("pane not found"))?.insert_tab(tab, isize::MAX);
                        pane_id
                    }
                    None => {
                        let new_id = ws
                            .split_pane_toward(target, edge, false, None, false)
                            .ok_or_else(|| fail("pane not found"))?;
                        if let Some(pane) = ws.pane_mut(new_id) {
                            *pane = Pane::with_tabs(new_id, vec![tab], 0);
                        }
                        new_id
                    }
                };
                (pane_id, true)
            }
        };
        if focus {
            self.focus(index, pane_id);
        }
        let mut reply = ok_reply();
        reply.insert("pane_id".into(), json!(pane_id.to_string()));
        reply.insert("created".into(), json!(created));
        Ok(reply)
    }

    pub(super) fn split_pane(&mut self, message: &Message) -> Reply {
        let (index, target) = self.target_pane(message)?;
        let edge = self.split_edge(message, index, target)?;
        if self.workspace_mut(index).tmux_window_id.is_some() {
            // tmux splits its own panes; the new one arrives with its layout.
            if !crate::tmux::split(target, edge) {
                return Err(fail("no tmux pane"));
            }
            let mut reply = ok_reply();
            reply.insert("started".into(), json!(true));
            return Ok(reply);
        }
        let command = launch_command(message);
        let home = self.home();
        let cwd = message.str("cwd").map(|cwd| expanding_tilde(cwd, &home));
        let focus = message.bool("focus").unwrap_or(true);
        let inherit = self.inherit_cwd(index);
        let new_id = self
            .workspace_mut(index)
            .split_pane_toward(target, edge, false, cwd.as_deref(), inherit)
            .ok_or_else(|| fail("pane not found"))?;
        if let Some(caller) = self.caller(message) {
            record_opened(new_id, caller);
        }
        if focus {
            self.focus(index, new_id);
        }
        let started = self.window().active_workspace == Some(index);
        if started {
            if let Some(tab) = self.active_tab_of(index, new_id) {
                let directory = self.tab_title_and_cwd(tab).1;
                crate::launch::prepare(self.state, self.frontend, tab, &directory);
                self.frontend.open_terminal_in(tab, new_id, &directory, command.as_deref());
            }
        }
        let mut reply = ok_reply();
        reply.insert("pane_id".into(), json!(new_id.to_string()));
        reply.insert("started".into(), json!(started));
        Ok(reply)
    }

    pub(super) fn close_pane(&mut self, message: &Message) -> Reply {
        let (index, pane) = self.target_pane(message)?;
        if !self.workspace(index).can_close_pane(pane) {
            return Err(fail("cannot close the only pane"));
        }
        if let Some(caller) = self.caller(message) {
            let own = self.state.locate_tab(caller).is_some_and(|location| location.pane == pane);
            if own {
                return Err(fail("that is your own pane"));
            }
            if !may_close(caller, opened_by(pane)) {
                return Err(fail("that pane was not opened by you"));
            }
        }
        forget_opened(pane);
        let workspace = self.workspace_mut(index);
        workspace.close_pane(pane, true);
        let active = workspace.active_pane_id();
        let mut reply = ok_reply();
        reply.insert("active_pane".into(), json!(active.to_string()));
        Ok(reply)
    }

    pub(super) fn focus_pane(&mut self, message: &Message) -> Reply {
        let (index, pane) = self.on_screen_pane(message)?;
        let name = message.str("direction");
        let mut wanted = None;
        if name != Some("next") && name != Some("previous") && (name.is_some() || message.get("pane_id").is_none()) {
            wanted = Some(direction(message)?);
        }
        if pane != self.workspace(index).active_pane_id() {
            self.focus(index, pane);
        }
        match name {
            Some("next") => self.cycle_focus(index, 1),
            Some("previous") => self.cycle_focus(index, -1),
            _ => {
                if let Some(direction) = wanted {
                    let size = self.frontend.container_size();
                    let workspace = self.workspace(index);
                    let active = workspace.active_pane_id();
                    if let Some(next) = workspace.neighbor_in(active, direction, size) {
                        self.focus(index, next);
                    }
                }
            }
        }
        let mut reply = ok_reply();
        reply.insert("active_pane".into(), json!(self.workspace(index).active_pane_id().to_string()));
        Ok(reply)
    }

    /// Next or previous pane: tiled ones, then the visible floating ones;
    /// minimised panes are skipped. The pane it lands on is raised, so the
    /// floating ones are ordered by id, not z, to visit each pane once.
    fn cycle_focus(&mut self, index: usize, step: isize) {
        let workspace = self.workspace(index);
        let ids = focus_cycle_order(workspace);
        let Some(position) = ids.iter().position(|id| *id == workspace.active_pane_id()) else { return };
        if ids.len() < 2 {
            return;
        }
        let count = ids.len() as isize;
        let next = ids[((position as isize + step + count) % count) as usize];
        self.focus(index, next);
    }

    pub(super) fn resize_pane(&mut self, message: &Message) -> Reply {
        let direction = direction(message)?;
        let (index, pane) = self.on_screen_pane(message)?;
        let amount = message.float("amount").unwrap_or(10.0);
        let size = self.frontend.container_size();
        let workspace = self.workspace_mut(index);
        if workspace.zoomed_pane_id().is_none() {
            let resized = workspace.split_tree().resizing(pane, direction, amount, size, MIN_PANE_DIMENSION);
            if &resized != workspace.split_tree() {
                workspace.set_split_tree(resized);
            }
        }
        Ok(ok_reply())
    }

    pub(super) fn swap_pane(&mut self, message: &Message) -> Reply {
        let direction = direction(message)?;
        let (index, pane) = self.on_screen_pane(message)?;
        let size = self.frontend.container_size();
        let workspace = self.workspace_mut(index);
        if workspace.zoomed_pane_id().is_none() {
            if let Some(other) = workspace.split_tree().neighbor_in(pane, direction, size) {
                let swapped = workspace.split_tree().swapping_leaves(pane, other);
                workspace.set_split_tree(swapped);
            }
        }
        Ok(ok_reply())
    }

    pub(super) fn zoom_pane(&mut self, message: &Message) -> Reply {
        let (index, pane) = self.on_screen_pane(message)?;
        let zoomed = self.workspace(index).zoomed_pane_id();
        let wanted = message.bool("zoomed").unwrap_or(zoomed.is_none());
        if wanted {
            if pane != self.workspace(index).active_pane_id() {
                self.focus(index, pane);
            }
            let workspace = self.workspace_mut(index);
            if workspace.zoomed_pane_id() != Some(pane) && workspace.split_tree().leaf_count() > 1 {
                workspace.set_zoomed_pane_id(Some(pane));
            }
        } else if zoomed.is_some() {
            self.workspace_mut(index).set_zoomed_pane_id(None);
        }
        let mut reply = ok_reply();
        reply.insert("zoomed".into(), json!(self.workspace(index).zoomed_pane_id().is_some()));
        Ok(reply)
    }

    /// Runs a layout change on the target pane. `op` returns false to refuse
    /// with `refusal`; tells listeners when it moved focus.
    fn pane_op(&mut self, message: &Message, refusal: &str, op: impl FnOnce(&mut Workspace, Id) -> bool) -> Reply {
        let (index, pane) = self.on_screen_pane(message)?;
        self.with_focus_report(index, |this| {
            if op(this.workspace_mut(index), pane) {
                Ok(ok_reply())
            } else {
                Err(fail(refusal))
            }
        })
    }

    /// Runs `run`, then tells listeners if the workspace's active pane moved.
    fn with_focus_report(&mut self, index: usize, run: impl FnOnce(&mut Self) -> Reply) -> Reply {
        let before = self.workspace(index).active_pane_id();
        let reply = run(self);
        let after = self.workspace(index).active_pane_id();
        if after != before {
            self.events.focus_changed(after);
        }
        reply
    }

    pub(super) fn float_pane(&mut self, message: &Message) -> Reply {
        let refusal = "that pane cannot float: it is the last tiled pane, floating already or minimised";
        self.pane_op(message, refusal, |ws, pane| ws.float_pane(pane))
    }

    pub(super) fn dock_pane(&mut self, message: &Message) -> Reply {
        self.pane_op(message, "that pane is not floating", |ws, pane| ws.dock_pane(pane))
    }

    pub(super) fn minimise_pane(&mut self, message: &Message) -> Reply {
        let refusal = "that pane cannot be minimised: it is the last tiled pane, floating or minimised";
        self.pane_op(message, refusal, |ws, pane| ws.minimise_pane(pane))
    }

    /// Brings back one minimised pane (`pane_id`), or all of them.
    pub(super) fn restore_pane(&mut self, message: &Message) -> Reply {
        if message.str("pane_id").is_some() {
            return self.pane_op(message, "that pane is not minimised", |ws, pane| ws.restore_minimised(pane));
        }
        let index = self.window().active_workspace.ok_or_else(|| fail("no active workspace"))?;
        self.with_focus_report(index, |this| {
            this.workspace_mut(index).restore_all_minimised();
            Ok(ok_reply())
        })
    }

    /// Moves or resizes a floating pane; `x`, `y`, `width` and `height` are
    /// fractions of the pane area, and any left out stay as they are.
    pub(super) fn move_floating_pane(&mut self, message: &Message) -> Reply {
        let (index, pane) = self.on_screen_pane(message)?;
        let workspace = self.workspace_mut(index);
        let Some(current) = workspace.floating_panes().iter().find(|f| f.id == pane).map(|f| f.rect) else {
            return Err(fail("that pane is not floating"));
        };
        let rect = FloatRect {
            x: message.float("x").unwrap_or(current.x),
            y: message.float("y").unwrap_or(current.y),
            width: message.float("width").unwrap_or(current.width),
            height: message.float("height").unwrap_or(current.height),
        };
        workspace.set_floating_rect(pane, rect);
        Ok(ok_reply())
    }

    pub(super) fn equalize_splits(&mut self, message: &Message) -> Reply {
        let (index, _) = self.on_screen_pane(message)?;
        self.workspace_mut(index).equalize_splits();
        Ok(ok_reply())
    }

    /// The tab and pane the caller's terminal (by `token`) is in now; a
    /// reattached shell's `BOO_TAB_ID` can be stale.
    pub(super) fn whoami(&self, message: &Message) -> Reply {
        let tab = self.caller(message).ok_or_else(|| fail("not a Boo terminal"))?;
        let location = self.state.locate_tab(tab).ok_or_else(|| fail("tab not found"))?;
        let mut reply = ok_reply();
        reply.insert("tab_id".into(), json!(tab.to_string()));
        reply.insert("pane_id".into(), json!(location.pane.to_string()));
        Ok(reply)
    }

    pub(super) fn get_layout(&self, message: &Message) -> Reply {
        let (index, _) = self.target_pane(message)?;
        let workspace = self.workspace(index);
        let visible = self.window().active_workspace == Some(index);
        let size = self.frontend.container_size();
        let frames = workspace.displayed_tree().leaf_frames(Rect::new(0.0, 0.0, size.width, size.height));
        let mut panes = pane_list(workspace, true);
        for pane in &mut panes {
            let Value::Object(info) = pane else { continue };
            let id = info.get("id").and_then(Value::as_str).and_then(|raw| raw.parse::<Id>().ok());
            let frame = id.and_then(|id| frames.iter().find(|(leaf, _)| *leaf == id)).map(|(_, rect)| *rect);
            // A floating pane has no leaf frame (`float_rect` places it) but shows with its workspace.
            let floating = info.get("state").and_then(Value::as_str) == Some("floating");
            match frame.filter(|_| visible) {
                Some(rect) => {
                    info.insert("visible".into(), json!(true));
                    info.insert("frame".into(), rect_value(rect));
                }
                None if floating => {
                    info.insert("visible".into(), json!(visible));
                }
                None => {
                    info.insert("visible".into(), json!(false));
                }
            }
        }
        let windows: Vec<Value> = self
            .state
            .windows
            .iter()
            .enumerate()
            .map(
                |(i, window)| json!({ "workspaces": window.workspaces.len(), "active": i == self.state.active_window }),
            )
            .collect();
        let mut reply = ok_reply();
        reply.insert("workspace_id".into(), json!(workspace.id.to_string()));
        reply.insert("workspace_visible".into(), json!(visible));
        reply.insert("active_pane".into(), json!(workspace.active_pane_id().to_string()));
        reply.insert("zoomed_pane".into(), json!(workspace.zoomed_pane_id().map(|id| id.to_string())));
        reply.insert("container".into(), json!({ "width": size.width, "height": size.height }));
        reply.insert("tree".into(), tree_value(workspace.split_tree()));
        reply.insert("panes".into(), json!(panes));
        reply.insert("windows".into(), json!(windows));
        Ok(reply)
    }

    pub(super) fn move_workspace_to_new_window(&mut self, message: &Message) -> Reply {
        let window = self.window();
        let index = message.int("index").or(window.active_workspace.map(|index| index as i64)).unwrap_or(-1);
        let movable = usize::try_from(index)
            .ok()
            .filter(|index| *index < window.workspaces.len() && window.workspaces.len() > 1)
            .filter(|index| !window.workspaces[*index].is_pinned);
        let Some(index) = movable else {
            return Err(fail("workspace cannot move (pinned, last, or out of range)"));
        };
        let workspace = self.take_workspace(index);
        let window = self.window_mut();
        window.active_workspace = match window.active_workspace {
            Some(active) if active > index => Some(active - 1),
            Some(active) => Some(active.min(window.workspaces.len() - 1)),
            None => Some(0),
        };
        let mut new_window = Window::new(vec![workspace], Some(0));
        // A workspace dragged out of its window opens where it was dropped:
        // `frame` is `[x, y, width, height]` in Cocoa screen coordinates.
        new_window.frame = message.get("frame").and_then(|frame| serde_json::from_value(frame.clone()).ok());
        self.state.windows.push(new_window);
        self.state.active_window = self.state.windows.len() - 1;
        let mut reply = ok_reply();
        reply.insert("windows".into(), json!(self.state.windows.len()));
        Ok(reply)
    }

    /// Tears tab `tab_id` (with its helper crew) off into a new window,
    /// opening at `frame` when given. Refused for the last tab of the last
    /// window.
    pub(super) fn move_tab_to_new_window(&mut self, message: &Message) -> Reply {
        let tab = message.str("tab_id").and_then(|raw| raw.parse::<Id>().ok()).ok_or_else(|| fail("tab not found"))?;
        let frame = message.get("frame").and_then(|frame| serde_json::from_value(frame.clone()).ok());
        let window = self
            .state
            .move_tab_to_new_window(tab, frame)
            .ok_or_else(|| fail("tab cannot move (last tab, or not found)"))?;
        let mut reply = ok_reply();
        reply.insert("window".into(), json!(window.to_string()));
        reply.insert("windows".into(), json!(self.state.windows.len()));
        Ok(reply)
    }

    /// Moves the workspace at `index` of the active window to the end of
    /// window `window` (its id) and shows it there. A window left without
    /// workspaces closes.
    pub(super) fn move_workspace_to_window(&mut self, message: &Message) -> Reply {
        let target = message
            .str("window")
            .and_then(|raw| raw.parse::<Id>().ok())
            .and_then(|id| self.state.window_index(id))
            .filter(|target| *target != self.state.active_window)
            .ok_or_else(|| fail("window not found"))?;
        let source = self.state.active_window;
        let index = message.int("index").or(self.window().active_workspace.map(|index| index as i64)).unwrap_or(-1);
        let window = self.window();
        let index = usize::try_from(index)
            .ok()
            .filter(|index| *index < window.workspaces.len() && !window.workspaces[*index].is_pinned)
            .ok_or_else(|| fail("workspace cannot move (pinned or out of range)"))?;
        let workspace = self.take_workspace(index);
        let into = &mut self.state.windows[target];
        // A drop slot from the target's strip; never ahead of its pinned ones.
        let pinned = into.workspaces.iter().take_while(|ws| ws.is_pinned).count();
        let at = message
            .int("at")
            .and_then(|at| usize::try_from(at).ok())
            .map_or(into.workspaces.len(), |at| at.clamp(pinned, into.workspaces.len()));
        into.workspaces.insert(at, workspace);
        into.active_workspace = Some(at);
        self.state.active_window = target;
        let window = &mut self.state.windows[source];
        if window.workspaces.is_empty() {
            let id = window.id;
            self.state.close_window(id);
        } else {
            window.active_workspace = match window.active_workspace {
                Some(active) if active > index => Some(active - 1),
                Some(active) => Some(active.min(window.workspaces.len() - 1)),
                None => Some(0),
            };
        }
        let mut reply = ok_reply();
        reply.insert("windows".into(), json!(self.state.windows.len()));
        Ok(reply)
    }

    /// Removes workspace `index` from the active window to move it to
    /// another. It leaves its group too: a group lives in one window strip,
    /// so the workspace arrives loose.
    fn take_workspace(&mut self, index: usize) -> Workspace {
        let workspace = self.window_mut().workspaces.remove(index);
        self.state.settings.remove_workspaces_from_groups(&[workspace.id.to_string()]);
        workspace
    }

    pub(super) fn merge_all_windows(&mut self) -> Message {
        let keep = self.state.active_window;
        let mut merged = Vec::new();
        for (index, window) in self.state.windows.iter_mut().enumerate() {
            if index != keep {
                merged.append(&mut window.workspaces);
            }
        }
        let mut window = self.state.windows.swap_remove(keep);
        window.workspaces.extend(merged);
        self.state.windows = vec![window];
        self.state.active_window = 0;
        let mut reply = ok_reply();
        reply.insert("workspaces".into(), json!(self.state.windows[0].workspaces.len()));
        reply
    }
}
