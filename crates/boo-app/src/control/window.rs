//! Window commands: theme, sidebar, workspaces, tabs, text and screens.

use super::*;

impl Control<'_> {
    pub(super) fn set_theme(&mut self, message: &Message) -> Reply {
        let name = message.str("name").ok_or_else(|| fail("missing theme name"))?;
        // Built-in, custom or catalog: the state knows all three.
        if !self.state.set_theme(name, self.events) {
            return Err(fail(format!("unknown theme: {name}")));
        }
        let mut reply = ok_reply();
        reply.insert("theme".into(), json!(name));
        Ok(reply)
    }

    pub(super) fn toggle_sidebar(&mut self) -> Reply {
        let window = self.window_mut();
        window.sidebar_visible = !window.sidebar_visible;
        let visible = window.sidebar_visible;
        let mut reply = ok_reply();
        reply.insert("visible".into(), json!(visible));
        Ok(reply)
    }

    pub(super) fn switch_workspace(&mut self, message: &Message) -> Reply {
        let index = if let Some(index) = message.int("index") {
            usize::try_from(index)
                .ok()
                .filter(|index| *index < self.window().workspaces.len())
                .ok_or_else(|| fail("index out of range"))?
        } else if let Some(id) = message.str("id") {
            self.window()
                .workspaces
                .iter()
                .position(|workspace| workspace.id.to_string() == id)
                .ok_or_else(|| fail(format!("workspace not found: {id}")))?
        } else {
            return Err(fail("missing index or id"));
        };
        self.activate_workspace(index);
        let mut reply = ok_reply();
        reply.insert("index".into(), json!(index));
        Ok(reply)
    }

    pub(super) fn new_tab(&mut self, message: &Message) -> Reply {
        let index = self.window().active_workspace.ok_or_else(|| fail("no active pane"))?;
        let workspace = self.workspace(index);
        // Never into a pane of plugin panels.
        let pane_id = workspace.tab_pane_id();
        let cwd = message.str("cwd").map_or_else(|| workspace.folder_path.clone(), str::to_string);
        let command = launch_command(message);
        self.focus(index, pane_id);
        let pane = self.workspace_mut(index).pane_mut(pane_id).ok_or_else(|| fail("no active pane"))?;
        let tab_index = pane.add_tab(&cwd, None);
        let tab = pane.tabs()[tab_index].id;
        if let Some(caller) = self.caller(message) {
            record_opened(tab, caller);
        }
        crate::launch::prepare(self.state, self.frontend, tab, &cwd);
        self.frontend.open_terminal_in(tab, pane_id, &cwd, command.as_deref());
        let mut reply = ok_reply();
        reply.insert("tab_id".into(), json!(tab.to_string()));
        Ok(reply)
    }

    /// A tab whose shell runs on `host` (an SSH destination): in the terminal
    /// `terminal_id` of the host's `boo-server` when given, else in a new login
    /// shell in `cwd` (the host's default directory when absent). The tunnel
    /// starts if it is not up; the tab connects as soon as it is.
    #[cfg(not(unix))]
    pub(super) fn remote_open(&mut self, _message: &Message) -> Reply {
        Err(fail("remote hosts need a Unix system"))
    }

    #[cfg(unix)]
    pub(super) fn remote_open(&mut self, message: &Message) -> Reply {
        let host = message.str("host").ok_or_else(|| fail("missing host"))?;
        if !crate::remote_hosts::valid_host(host) {
            return Err(fail(format!("invalid host: {host:?}")));
        }
        let index = self.window().active_workspace.ok_or_else(|| fail("no active pane"))?;
        let pane_id = self.workspace(index).tab_pane_id();
        self.focus(index, pane_id);
        let local = self.workspace(index).folder_path.clone();
        let pane = self.workspace_mut(index).pane_mut(pane_id).ok_or_else(|| fail("no active pane"))?;
        let tab_index = pane.add_tab(&local, Some(host));
        let tab = pane.tabs()[tab_index].id;
        let terminal = message.str("terminal_id").filter(|id| !id.is_empty()).map(str::to_string);
        let cwd = message.str("cwd").filter(|cwd| !cwd.is_empty()).map(str::to_string);
        crate::pty::set_remote_spec(tab, crate::pty::RemoteSpec { host: host.to_string(), cwd });
        if let Some(terminal) = terminal {
            crate::pty::set_terminal_id(tab, terminal);
        }
        if let Some(caller) = self.caller(message) {
            record_opened(tab, caller);
        }
        self.frontend.open_terminal_in(tab, pane_id, &local, None);
        let mut reply = ok_reply();
        reply.insert("tab_id".into(), json!(tab.to_string()));
        Ok(reply)
    }

    pub(super) fn new_workspace(&mut self, message: &Message) -> Reply {
        let path = message.str("path").map_or_else(|| self.home(), str::to_string);
        let home = self.home();
        let use_layout = message.bool("layout") != Some(false);
        let plan = use_layout
            .then(|| recipe::saved_layout(&self.state.paths.layouts_dir(), &path, &home)?.plan_at(&path, &home).ok())
            .flatten();
        let (workspace, launches) = match plan {
            Some(plan) => {
                let (mut workspace, planned) = plan.workspace();
                // A global layout's sidebar is the settings' one: the new
                // workspace follows it instead of copying it.
                if !recipe::layout_path(&self.state.paths.layouts_dir(), Some(&path), &home).exists() {
                    workspace.sidebar_layout = None;
                }
                // Keep the folder as given, like a workspace without a layout.
                workspace.folder_path = path;
                (workspace, crate::tasks::launches(planned, self.frontend.shell_syntax()))
            }
            None => (Workspace::new(path, SidebarWorkspaceState::default()), Vec::new()),
        };
        let laid_out = workspace.panes().len() > 1 || !launches.is_empty();
        let window = self.window_mut();
        window.workspaces.push(workspace);
        let index = window.workspaces.len() - 1;
        self.activate_workspace(index);
        for (tab, pane, cwd, command) in launches {
            self.frontend.open_terminal_in(tab, pane, &cwd, Some(&command));
        }
        let mut reply = ok_reply();
        reply.insert("layout".into(), json!(laid_out));
        Ok(reply)
    }

    /// `save_layout`: new workspaces in this workspace's folder (or, with
    /// `scope: "global"`, every folder without its own) open with its
    /// layout from now on.
    pub(super) fn save_layout(&mut self, message: &Message) -> Reply {
        let global = message.bool("global").unwrap_or(false);
        let (index, _) = self.target_pane(message)?;
        let home = self.home();
        let directory = self.state.paths.layouts_dir();
        // The column the workspace shows becomes part of the saved layout:
        // its own for a workspace save, the global one for a global save.
        let sidebar =
            self.workspace(index).sidebar_layout.clone().unwrap_or_else(|| self.state.settings.sidebar_layout());
        let path = recipe::Recipe::save_layout(self.workspace(index), Some(sidebar.clone()), global, &directory, &home)
            .map_err(|error| fail(format!("could not save the layout: {error}")))?;
        if global {
            self.state.settings.set_sidebar_layout(&sidebar);
        } else {
            self.workspace_mut(index).sidebar_layout = Some(sidebar);
        }
        let mut reply = ok_reply();
        reply.insert("path".into(), json!(path));
        Ok(reply)
    }

    /// `forget_layout`: new workspaces in this folder (or, with `global:
    /// true`, everywhere) open plain again. Forgetting the folder's layout
    /// also hands its sidebar back to the global one.
    pub(super) fn forget_layout(&mut self, message: &Message) -> Reply {
        let global = message.bool("global").unwrap_or(false);
        let (index, _) = self.target_pane(message)?;
        let folder = (!global).then(|| self.workspace(index).folder_path.clone());
        let forgot = recipe::forget_layout(&self.state.paths.layouts_dir(), folder.as_deref(), &self.home());
        if !global {
            self.workspace_mut(index).sidebar_layout = None;
        }
        let mut reply = ok_reply();
        reply.insert("forgot".into(), json!(forgot));
        Ok(reply)
    }

    /// `revert_layout`: drops unsaved sidebar changes. The workspace takes
    /// its folder's saved column (or follows the global one), and the global
    /// column goes back to the saved default layout's.
    pub(super) fn revert_layout(&mut self, message: &Message) -> Reply {
        let (index, _) = self.target_pane(message)?;
        let home = self.home();
        let directory = self.state.paths.layouts_dir();
        let saved = |folder: Option<&str>| {
            recipe::load(&recipe::layout_path(&directory, folder, &home).to_string_lossy()).ok().and_then(|r| r.sidebar)
        };
        let folder = self.workspace(index).folder_path.clone();
        let own = saved(Some(&folder));
        let global = saved(None).unwrap_or_default();
        self.workspace_mut(index).sidebar_layout = own;
        self.state.settings.set_sidebar_layout(&global);
        Ok(ok_reply())
    }

    pub(super) fn new_window(&mut self) -> Reply {
        let workspace = Workspace::new(self.state.settings.default_folder(), SidebarWorkspaceState::default());
        self.state.windows.push(Window::new(vec![workspace], Some(0)));
        self.state.active_window = self.state.windows.len() - 1;
        let mut reply = ok_reply();
        reply.insert("windows".into(), json!(self.state.windows.len()));
        Ok(reply)
    }

    pub(super) fn send_text(&mut self, message: &Message) -> Reply {
        let text = message.str("text").ok_or_else(|| fail("missing text"))?;
        let submit = message.bool("submit").unwrap_or(false);
        if message.get("pane_id").is_none() && !submit {
            if let Some(index) = self.window().active_workspace {
                let pane = self.workspace(index).active_pane_id();
                if let Some(tab) = self.active_tab_of(index, pane) {
                    self.frontend.send_text(tab, text, false);
                }
            }
            return Ok(ok_reply());
        }
        let (workspace, pane) = self.target_pane(message)?;
        let tab = self.terminal_of(workspace, pane)?;
        self.frontend.send_text(tab, text, submit);
        Ok(ok_reply())
    }

    pub(super) fn workspaces(&self) -> Message {
        let window = self.window();
        let list: Vec<Value> = window
            .workspaces
            .iter()
            .enumerate()
            .map(|(index, workspace)| {
                json!({
                    "index": index,
                    "id": workspace.id.to_string(),
                    "path": workspace.folder_path,
                    "name": workspace.display_name(),
                    "is_active": window.active_workspace == Some(index),
                    "pane_count": workspace.panes().len(),
                })
            })
            .collect();
        let mut reply = ok_reply();
        reply.insert("workspaces".into(), json!(list));
        reply
    }

    pub(super) fn agent_idle(&mut self, message: &Message) -> Reply {
        let pane =
            message.str("pane_id").and_then(|raw| raw.parse::<Id>().ok()).ok_or_else(|| fail("missing pane_id"))?;
        self.window().workspace_containing_pane(pane).ok_or_else(|| fail("pane not found"))?;
        Ok(ok_reply())
    }

    pub(super) fn get_state(&self) -> Message {
        let window = self.window();
        let groups = self.state.settings.workspace_groups();
        let workspaces: Vec<Value> = window
            .workspaces
            .iter()
            .enumerate()
            .map(|(index, workspace)| {
                let mut entry = Message::new();
                entry.insert("index".into(), json!(index));
                entry.insert("name".into(), json!(workspace.display_name()));
                entry.insert("path".into(), json!(workspace.folder_path));
                entry.insert("active".into(), json!(window.active_workspace == Some(index)));
                if let Some(group) = group_for_member(&groups, &workspace.id.to_string()) {
                    entry.insert("group".into(), json!(group.name));
                }
                if let Some(color) = workspace.resolved_color() {
                    entry.insert("color".into(), json!(color.hex_string()));
                }
                Value::Object(entry)
            })
            .collect();
        let mut panes = Vec::new();
        if let Some(workspace) = window.active() {
            let ids = workspace.split_tree().leaf_ids().into_iter().chain(workspace.out_of_layout_ids());
            for id in ids {
                let Some(pane) = workspace.pane(id) else { continue };
                let tabs: Vec<Value> = pane
                    .tabs()
                    .iter()
                    .enumerate()
                    .map(|(index, tab)| {
                        json!({ "index": index, "title": tab.title(), "active": pane.active_tab_index() == Some(index) })
                    })
                    .collect();
                panes.push(json!({ "id": id.to_string(), "active": id == workspace.active_pane_id(), "tabs": tabs }));
            }
        }
        let theme = self.state.theme();
        let ansi: Vec<String> = theme.ansi.iter().map(|color| themes::hex(*color)).collect();
        let mut reply = ok_reply();
        reply.insert("workspaces".into(), json!(workspaces));
        reply.insert("panes".into(), json!(panes));
        reply.insert("agents".into(), json!([]));
        reply.insert(
            "theme".into(),
            json!({
                "name": theme.name,
                "is_dark": theme.is_dark(),
                "background": themes::hex(theme.background),
                "foreground": themes::hex(theme.foreground),
                "cursor": themes::hex(theme.cursor),
                "accent": theme.chrome().accent.hex(),
                "ansi": ansi,
            }),
        );
        reply
    }

    pub(super) fn get_screen(&self, message: &Message) -> Reply {
        if message.get("pane_id").is_some() || message.get("lines").is_some() {
            let (workspace, pane) = self.target_pane(message)?;
            let tab = self.terminal_of(workspace, pane)?;
            let text = self.frontend.read_screen(tab, screen_lines(message)).unwrap_or_default();
            let (title, cwd) = self.tab_title_and_cwd(tab);
            let mut reply = ok_reply();
            reply.insert("pane_id".into(), json!(pane.to_string()));
            reply.insert("text".into(), json!(text));
            reply.insert("title".into(), json!(title));
            reply.insert("cwd".into(), json!(cwd));
            return Ok(reply);
        }
        let terminal = self.window().active_workspace.and_then(|index| {
            let pane = self.workspace(index).active_pane_id();
            self.terminal_of(index, pane).ok()
        });
        let mut reply = ok_reply();
        let Some(tab) = terminal else {
            reply.insert("text".into(), json!(""));
            reply.insert("title".into(), json!("No active terminal"));
            reply.insert("cwd".into(), json!(""));
            return Ok(reply);
        };
        let (title, cwd) = self.tab_title_and_cwd(tab);
        reply.insert("text".into(), json!(self.frontend.read_screen(tab, None).unwrap_or_default()));
        reply.insert("title".into(), json!(title));
        reply.insert("cwd".into(), json!(cwd));
        // A styled snapshot for the browser-side renderer; `text` stays
        // as the fallback.
        let grid = self.frontend.grid_size(tab).filter(|(cols, rows)| *cols > 0 && *rows > 0);
        if let (Some(vt), Some((cols, rows))) = (self.frontend.read_styled(tab), grid) {
            reply.insert("vt".into(), json!(vt));
            reply.insert("cols".into(), json!(cols));
            reply.insert("rows".into(), json!(rows));
        }
        Ok(reply)
    }

    pub(super) fn send_key(&mut self, message: &Message) -> Reply {
        let key = message.str("key").ok_or_else(|| fail("missing key"))?;
        let (workspace, pane) = self.target_pane(message)?;
        let tab = self.terminal_of(workspace, pane)?;
        let text = key_text(key).ok_or_else(|| fail(format!("unknown key: {key}")))?;
        self.frontend.send_text(tab, text, false);
        Ok(ok_reply())
    }

    pub(super) fn select_pane(&mut self, message: &Message) -> Reply {
        let pane = message.str("id").and_then(|raw| raw.parse::<Id>().ok()).ok_or_else(|| fail("missing pane id"))?;
        let index = self
            .window()
            .active_workspace
            .filter(|index| self.workspace(*index).pane(pane).is_some())
            .ok_or_else(|| fail("pane not found"))?;
        self.focus(index, pane);
        Ok(ok_reply())
    }

    pub(super) fn select_tab(&mut self, message: &Message) -> Reply {
        let index = message.int("index").ok_or_else(|| fail("missing index"))?;
        let out_of_range = || fail("tab index out of range");
        let workspace = self.window().active_workspace.ok_or_else(out_of_range)?;
        let pane_id = self.workspace(workspace).active_pane_id();
        let pane = self.workspace_mut(workspace).pane_mut(pane_id).ok_or_else(out_of_range)?;
        let index = usize::try_from(index).ok().filter(|index| *index < pane.tabs().len()).ok_or_else(out_of_range)?;
        pane.set_active_tab(index);
        Ok(ok_reply())
    }

    pub(super) fn review_changes(&mut self, message: &Message) -> Reply {
        let workspace = if message.get("pane_id").is_some() {
            Some(self.target_pane(message)?.0)
        } else if let Some(id) = message.str("workspace_id").and_then(|raw| raw.parse::<Id>().ok()) {
            self.window().workspaces.iter().position(|workspace| workspace.id == id)
        } else {
            self.window().active_workspace
        };
        let state = &*self.state;
        let window = &state.windows[state.active_window];
        let opened = workspace.is_some_and(|index| self.frontend.open_review(&window.workspaces[index]));
        if opened {
            Ok(ok_reply())
        } else {
            Err(fail("no workspace"))
        }
    }
}
