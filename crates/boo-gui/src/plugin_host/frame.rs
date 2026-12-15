use super::*;

impl PluginHost {
    /// Follows the model: activates enabled plugins, sends the events since
    /// last frame, runs `update`, then what plugins asked for. Returns
    /// whether the app should read the model again.
    pub fn begin_frame(&mut self, core: &GuiCore, ctx: &egui::Context, ws: &Workspace, _palette: &Palette) -> bool {
        let applied = crate::visuals::current(ctx, core);
        if !self.applied.as_ref().is_some_and(|last| std::sync::Arc::ptr_eq(last, &applied)) {
            self.theme = applied.plugin.clone();
            self.applied = Some(applied);
        }
        let mut events = Vec::new();
        // The usual frame: the same terminal and the same tabs as last frame,
        // found without building either.
        let tab_ids = || ws.panes().values().flat_map(|p| p.tabs().iter().map(|t| t.id));
        let unchanged = self.started
            && ContextView::of(ws, self.terminal.tab).matches(&self.terminal)
            && tab_ids().count() == self.tabs.len()
            && tab_ids().all(|tab| self.tabs.contains(&tab));
        if !unchanged {
            let mut terminal = terminal_context(ws, self.terminal.tab);
            terminal.git_root = if terminal.remote.is_some() {
                None
            } else if terminal.local_cwd == self.terminal.local_cwd && self.started {
                self.terminal.git_root.clone()
            } else {
                git_root(&terminal.local_cwd)
            };
            events = diff(&self.terminal, &terminal);
            let tabs: HashSet<Id> = tab_ids().collect();
            if self.started {
                events.extend(tabs.difference(&self.tabs).map(|&tab| PluginEvent::TerminalCreated { tab }));
                events.extend(self.tabs.difference(&tabs).map(|&tab| PluginEvent::TerminalClosed { tab }));
            }
            self.tabs = tabs;
            self.terminal = terminal;
        }
        for record in core.command_log_since(self.command_seq) {
            self.command_seq = record.seq;
            events.push(match record.end {
                None => PluginEvent::CommandStarted { tab: record.tab, command: record.command },
                Some((exit_code, seconds)) => {
                    let cwd = ws
                        .panes()
                        .values()
                        .find_map(|pane| {
                            pane.index_of(record.tab).map(|i| pane.tabs()[i].state.working_directory.clone())
                        })
                        .unwrap_or_default();
                    PluginEvent::CommandEnded { tab: record.tab, command: record.command, exit_code, seconds, cwd }
                }
            });
        }
        for event in &events {
            if let PluginEvent::TerminalClosed { tab } = event {
                for viewer in self.registry.viewers_mut() {
                    viewer.closed(*tab);
                }
            }
        }
        self.started = true;
        // A plugin's commands can follow its state, so they are asked for
        // each frame; the app commands (the long part) only when `disabled`
        // changed, and the list is replaced only when something differs.
        let plugin_commands = self.registry.commands();
        let panels = self.registry.sidebar_panels(&self.terminal);
        let islands: Vec<(String, String, &'static str)> = (self.registry.plugin_islands(&panels).into_iter())
            .map(|(id, title, icon)| {
                let plugin = panels.iter().find(|m| m.id == boo_core::sidebar_layout::plugin_of(&id));
                (id, plugin.map_or(title.clone(), |m| format!("{} · {title}", m.name)), icon)
            })
            .collect();
        if self.app_commands_stale
            || self.commands[..self.plugin_commands] != plugin_commands[..]
            || panels != self.panels
            || islands != self.islands
        {
            let disabled = &self.disabled;
            self.plugin_commands = plugin_commands.len();
            self.commands = plugin_commands;
            self.commands.extend(crate::app_commands::command_table().iter().map(|command| {
                let off = crate::app_commands::action(&command.id).is_some_and(|action| disabled.contains(&action));
                command.clone().enabled(!off)
            }));
            let every: Vec<(&str, &str)> = (panels.iter().map(|m| (m.id, m.name)))
                .chain(islands.iter().map(|(id, name, _)| (id.as_str(), name.as_str())))
                .collect();
            self.commands.extend(every.iter().flat_map(|(id, name)| {
                [
                    Command::new(format!("{ISLAND_COMMAND}{id}"), format!("Open {name} as Island")),
                    Command::new(format!("{PIN_COMMAND}{id}"), format!("Keep {name} in Sidebar")),
                ]
            }));
            self.panels = panels;
            self.islands = islands;
            self.app_commands_stale = false;
        }
        // What a tab can show: the sidebar panels and the island windows.
        let info = |id: &str, name: &str, icon: &str| PanelInfo { id: id.into(), name: name.into(), icon: icon.into() };
        let published: Vec<PanelInfo> = (self.panels.iter().map(|m| info(m.id, m.name, m.icon)))
            .chain(self.islands.iter().map(|(id, name, icon)| info(id, name, icon)))
            .chain(self.registry.island_windows().into_iter().map(|(id, title, icon)| info(id, title, icon)))
            .collect();
        if published != self.published {
            core.set_panels(published.clone());
            self.published = published;
        }

        with_frame!(self, core, ctx, |registry, frame| {
            registry.sync_enabled(&mut frame);
            for event in &events {
                registry.broadcast(event, &mut frame);
            }
            registry.update(&mut frame);
        });
        self.run_requests(core, ctx);
        std::mem::take(&mut self.requests.refresh)
    }

    /// Runs the windows, panels and commands plugins asked for. Commands may
    /// ask for more; a few rounds settle any sane chain.
    pub(super) fn run_requests(&mut self, core: &GuiCore, ctx: &egui::Context) {
        for _ in 0..4 {
            let windows = std::mem::take(&mut self.requests.windows);
            let (app, commands): (Vec<String>, Vec<String>) = std::mem::take(&mut self.requests.commands)
                .into_iter()
                .partition(|id| crate::app_commands::action(id).is_some());
            self.requests.app_actions.extend(app.iter().filter_map(|id| crate::app_commands::action(id)));
            if windows.is_empty() && commands.is_empty() {
                break;
            }
            with_frame!(self, core, ctx, |registry, frame| {
                for id in &windows {
                    registry.open_window(id, &mut frame);
                }
                for id in &commands {
                    registry.run_command(id, &mut frame);
                }
            });
        }
        if let Some(panel) = self.requests.panel.take() {
            self.selected = Some(panel);
        }
        for (tab, state) in std::mem::take(&mut self.requests.contents) {
            core.set_content(tab, state);
        }
    }

    /// The plugins' own commands (no `app.*` ones), for the keymap.
    pub fn plugin_commands(&self) -> &[Command] {
        &self.commands[..self.plugin_commands]
    }

    /// The command bound to `key` with `mods`, if a plugin or window binds it.
    pub fn command_for(
        &self,
        key: egui::Key,
        physical: Option<egui::Key>,
        mods: egui::Modifiers,
        mac: bool,
    ) -> Option<String> {
        let keymap = crate::keymap::current();
        self.commands.iter().find_map(|command| {
            let over = keymap.override_for(&command.id);
            let spec = effective_spec(&command.id, command.shortcut.as_deref(), over)?;
            let shortcut = boo_plugin::Shortcut::parse(spec)?;
            shortcut.matches(key, physical, mods, mac).then(|| command.id.clone())
        })
    }

    /// Runs command `id` (palette, status bar, shortcuts). Returns whether
    /// anything took it and whether the model should be read again.
    pub fn run_command(&mut self, id: &str, core: &GuiCore, ctx: &egui::Context) -> (bool, bool) {
        if crate::rule_effects::run_command(id, core) {
            return (true, false);
        }
        if let Some(panel) = id.strip_prefix(ISLAND_COMMAND) {
            self.open_island(core, panel);
            return (true, std::mem::take(&mut self.requests.refresh));
        }
        if let Some(island) = id.strip_prefix(PIN_COMMAND) {
            core.edit_sidebar_layout(|layout| {
                if !layout.contains(island) {
                    layout.insert(island, None);
                }
            });
            return (true, true);
        }
        if let Some(action) = crate::app_commands::action(id) {
            self.requests.app_actions.push(action);
            return (true, false);
        }
        let ran = with_frame!(self, core, ctx, |registry, frame| registry.run_command(id, &mut frame));
        self.run_requests(core, ctx);
        (ran, std::mem::take(&mut self.requests.refresh))
    }

    /// Opens `confirm` unless a dialog is open already; then its title shows
    /// as a toast instead.
    pub fn ask(&mut self, confirm: boo_plugin::Confirm) {
        if self.requests.confirm.is_some() {
            self.toast(&confirm.title);
        } else {
            self.requests.confirm = Some(confirm);
        }
    }

    /// The app actions commands asked for since the last call, in order.
    pub fn take_app_actions(&mut self) -> Vec<crate::keys::Action> {
        std::mem::take(&mut self.requests.app_actions)
    }

    /// The plugins that got an island in the column since the last call.
    pub fn take_placed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.requests.placed)
    }

    /// Opens window `id`.
    pub fn open_window(&mut self, id: &str, core: &GuiCore, ctx: &egui::Context) {
        with_frame!(self, core, ctx, |registry, frame| registry.open_window(id, &mut frame));
    }

    /// Opens window `id` at `page` ([`boo_plugin::Window::open_page`]).
    pub fn open_window_at(&mut self, id: &str, page: &str, core: &GuiCore, ctx: &egui::Context) {
        with_frame!(self, core, ctx, |registry, frame| registry.open_window_at(id, page, &mut frame));
    }

    /// Whether any window is open: keys go to it, not the terminal.
    pub fn has_open_window(&self) -> bool {
        !self.registry.open_windows().is_empty()
    }

    /// The sidebar panels for this frame.
    /// The sidebar panels, as of this frame.
    pub fn panels(&self) -> &[Manifest] {
        &self.panels
    }

    /// Selects the sidebar panel `id`.
    pub fn select_panel(&mut self, id: &str) {
        self.selected = Some(id.to_string());
    }
}
