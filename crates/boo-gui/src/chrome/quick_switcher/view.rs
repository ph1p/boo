use super::*;

impl QuickSwitcher {
    pub(super) fn ids(cx: &Cx) -> Vec<Id> {
        cx.model.workspaces.iter().map(|ws| ws.id).collect()
    }

    /// Opens with the previous workspace selected, so Return (or releasing
    /// Ctrl) goes back; Ctrl+Shift+Tab starts at the oldest.
    pub(super) fn start(&mut self, mode: Mode, back: bool, cx: &Cx) {
        let count = cx.model.workspaces.len();
        self.mode = Some(mode);
        self.start = Some(if back { count.saturating_sub(1) } else { usize::from(count > 1) });
        self.dirty = true;
        self.release = false;
        self.picker.open();
        self.picker.search = mode == Mode::Search;
        self.picker.preview = None;
        if mode == Mode::Search {
            self.picker.placeholder = "Go to anything\u{2026}".into();
            self.picker.width = 24.0 * Size::ROW;
            self.picker.hints = vec![
                Hint::new("\u{21B5}", "Open"),
                Hint::new(
                    format!("{COMMAND_PREFIX} {AGENT_PREFIX} {TAB_PREFIX} {FILE_PREFIX}"),
                    "Commands Agents Tabs Files",
                ),
                Hint::new(picker::alt_enter_label(cx.model.mac), "Open Externally"),
                Hint::new("Esc", "Close"),
            ];
            let root = PathBuf::from(cx.model.next_cwd());
            let same = self.root.as_deref() == Some(root.as_path());
            if !same {
                self.listing = None;
            }
            // List again on every open: files come and go.
            self.root = Some(root);
            self.load = None;
        } else {
            self.picker.width = 20.0 * Size::ROW;
            self.picker.hints = Vec::new();
            self.picker.status = "Release Ctrl to switch".into();
        }
    }

    fn close(&mut self) {
        self.mode = None;
        self.release = true;
    }

    fn status(&self) -> String {
        let root = self.root.as_deref().map(|r| tilde(&r.to_string_lossy(), self.home.as_deref())).unwrap_or_default();
        match &self.listing {
            None if self.load.as_ref().is_some_and(Task::running) => format!("Listing {root}\u{2026}"),
            None => root,
            Some(l) => {
                let more = if l.truncated { "+" } else { "" };
                let s = if l.files.len() == 1 { "" } else { "s" };
                format!("{}{more} file{s} in {root}", l.files.len())
            }
        }
    }

    /// The items for the model as it is now.
    pub(super) fn rebuild(&mut self, ctx: &egui::Context, cx: &Cx) {
        let t = cx.tokens;
        let workspaces = &cx.model.workspaces;
        let ids = Self::ids(cx);
        let order = self.mru.order(&ids);
        let placed = if self.mode == Some(Mode::Search) {
            let statuses = Status::each(workspaces, &cx.model.agents);
            let groups = crate::chrome::tmux_session::with_sessions(
                cx.core.read_settings(|settings| settings.workspace_groups()),
            );
            let group_of = workspace_menu::group_of_each(workspaces, &groups);
            let names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
            workspace_sections(&order, &statuses, cx.model.active, &group_of, &names)
        } else {
            order.iter().map(|&index| (WORKSPACES.to_string(), index)).collect()
        };
        // The place to select, as an item: the workspace at that MRU place.
        if let Some(start) = self.start.as_mut() {
            let want = order.get(*start).copied();
            *start = placed.iter().position(|(_, index)| Some(*index) == want).unwrap_or(0);
        }
        let mut targets = Vec::new();
        let mut items = Vec::new();
        for (section, index) in placed {
            let ws = &workspaces[index];
            let color = ws.color.map_or(t.neutral, |[r, g, b]| Color32::from_rgb(r, g, b));
            let mut item = Item::new(format!("w:{index}"), ws.name.clone()).dot(color).section(section);
            if let Some(branch) = ws.branch_name() {
                item = item.subtitle(branch.to_string()).keywords(branch.to_string());
            }
            if let Some((state, n)) = agent_summary(&rows_for(ws, &cx.model.agents)) {
                item = item.detail(agent_label(state, n)).detail_tint(t.agent_state(state));
            }
            let label = workspace_row::strip_digit(ctx, workspaces, index)
                .and_then(|d| crate::chrome::key_hints::action_label(Action::SwitchWorkspace(d), cx.model.mac));
            if let Some(label) = label {
                item = item.shortcut(&label);
            }
            targets.push(Target::Workspace(ws.id));
            items.push(item);
        }
        if self.mode == Some(Mode::Search) {
            // Section order is the empty query's order: files last, as
            // there are thousands of them.
            let (recent, listed): (Vec<_>, Vec<_>) =
                file_items(self.listing.as_ref(), &self.recent, self.home.as_deref())
                    .into_iter()
                    .partition(|(_, item)| item.section == RECENT_SECTION);
            let agents = agent_items(&cx.model.agents, &cx.model.workspaces, |state| t.agent_state(state));
            let tabs = tab_items(&collect_tabs(cx));
            let closed = closed_items(&cx.core.recently_closed(), closed::now());
            let reopen = recent_items(&cx.core.recent_workspaces(), closed::now());
            let commands = command_items(&self.commands, cx.model.mac);
            for (target, item) in
                agents.into_iter().chain(recent).chain(tabs).chain(closed).chain(reopen).chain(commands).chain(listed)
            {
                targets.push(target);
                items.push(item);
            }
            self.picker.empty = if self.load.as_ref().is_some_and(Task::running) {
                "Listing files\u{2026}".into()
            } else {
                "Nothing matches".into()
            };
            self.picker.status = self.status();
        }
        self.targets = targets;
        self.picker.set_items(items);
    }

    /// Closes and acts on the item at `item`.
    fn pick(&mut self, item: usize, alt: bool, cx: &Cx) -> Vec<ChromeAction> {
        self.close();
        match self.targets.get(item) {
            Some(Target::Workspace(id)) => match cx.model.workspaces.iter().position(|ws| ws.id == *id) {
                Some(index) if Some(index) != cx.model.active => vec![ChromeAction::Switch(index)],
                _ => Vec::new(),
            },
            Some(Target::File(path)) => {
                let path = path.clone();
                open_file(cx, &path, alt);
                remember(&mut self.recent, &path);
                vec![ChromeAction::Refresh]
            }
            Some(Target::Tab { workspace, pane, index }) => {
                let (workspace, pane, index) = (*workspace, *pane, *index);
                let mut out = Vec::new();
                match cx.model.workspaces.iter().position(|ws| ws.id == workspace) {
                    Some(at) if Some(at) != cx.model.active => out.push(ChromeAction::Switch(at)),
                    Some(_) => {}
                    None => return out,
                }
                out.push(ChromeAction::SelectTab { pane, index });
                out
            }
            Some(Target::Agent(tab)) => vec![ChromeAction::JumpTo(*tab)],
            Some(Target::Command(id)) => vec![ChromeAction::Command(id.clone())],
            Some(Target::Closed { place, closed_at }) => {
                // Reopen it where it is now: items before it may have expired.
                let closed = cx.core.recently_closed();
                let at = match closed.get(*place) {
                    Some((_, _, at)) if at == closed_at => Some(*place),
                    _ => closed.iter().position(|(_, _, at)| at == closed_at),
                };
                match at {
                    Some(at) if cx.core.reopen_closed(at) => vec![ChromeAction::Refresh],
                    _ => Vec::new(),
                }
            }
            Some(Target::Recent(folder)) => {
                // By folder: the list may have changed since it was shown.
                let place = cx.core.recent_workspaces().iter().position(|(_, f, _)| f == folder);
                match place {
                    Some(place) if cx.core.reopen_recent(place) => vec![ChromeAction::Refresh],
                    _ => Vec::new(),
                }
            }
            None => Vec::new(),
        }
    }
}

impl Part for QuickSwitcher {
    fn id(&self) -> &'static str {
        "quick_switcher"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn prepare(&mut self, ctx: &egui::Context, cx: &Cx) -> Vec<ChromeAction> {
        if let Some(ws) = cx.model.active.and_then(|i| cx.model.workspaces.get(i)) {
            if self.mru.touch(ws.id) {
                self.mru.retain(&Self::ids(cx));
            }
        }
        let previous = self.mru.previous();
        ctx.data_mut(|d| d.insert_temp(previous_id(), previous));
        if std::mem::take(&mut self.release) {
            self.picker.closed(ctx);
        }
        match self.mode {
            Some(Mode::Search) => {
                if let Some(listing) = self.load.as_mut().and_then(Task::take) {
                    self.listing = Some(listing);
                    self.load = None;
                    self.dirty = true;
                }
                if self.load.is_none() && self.listing.as_ref().map(|l| &l.root) != self.root.as_ref() {
                    if let Some(root) = self.root.clone() {
                        self.load = Some(Task::spawn(Some(poll::waker(ctx)), move || {
                            walk::list(&root, FILE_LIMIT, FILE_BUDGET)
                        }));
                    }
                }
                Vec::new()
            }
            Some(Mode::Cycle) => {
                let (ctrl, focused) = ctx.input(|i| (i.modifiers.ctrl, i.focused));
                if !focused {
                    self.close();
                    return Vec::new();
                }
                if ctrl {
                    // A released Ctrl may come without a repaint of its own.
                    ctx.request_repaint_after(CTRL_POLL);
                    return Vec::new();
                }
                let picked = self.picker.selected_index();
                self.picker.closed(ctx);
                match picked {
                    Some(item) => self.pick(item, false, cx),
                    None => {
                        self.close();
                        Vec::new()
                    }
                }
            }
            None => Vec::new(),
        }
    }

    fn on_action(&mut self, action: Action, cx: &Cx) -> bool {
        match action {
            Action::QuickSwitcher => {
                if self.mode == Some(Mode::Search) {
                    self.close();
                } else {
                    self.start(Mode::Search, false, cx);
                }
                true
            }
            Action::CycleWorkspaces { back } => {
                match self.mode {
                    Some(_) => self.picker.move_by(if back { -1 } else { 1 }, true),
                    None if cx.model.workspaces.len() > 1 => self.start(Mode::Cycle, back, cx),
                    None => {}
                }
                true
            }
            _ => false,
        }
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        // Field, not Exclusive: Ctrl+Tab and Cmd+P must still reach `on_action`.
        if self.mode.is_some() {
            Keyboard::Field
        } else {
            Keyboard::None
        }
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        _rect: egui::Rect,
        cx: &Cx,
        plugins: &mut crate::plugin_host::PluginHost,
    ) -> Vec<ChromeAction> {
        if self.mode.is_none() {
            return Vec::new();
        }
        if std::mem::take(&mut self.dirty) {
            self.commands = plugins.command_list().to_vec();
            self.rebuild(ui.ctx(), cx);
            if let Some(start) = self.start.take() {
                self.picker.select(start);
            }
        }
        match self.picker.show(ui.ctx()) {
            Some(Event::Pick { item, alt }) => self.pick(item, alt, cx),
            Some(Event::Close) => {
                self.close();
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}
