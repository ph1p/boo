//! Puts what tmux clients report into the model, and sends the user's
//! changes to tmux windows back: focus, the shown window, names and zoom.

use super::{lock, Client, HostAction, NewPane, Options};
use crate::events::Events;
use crate::frontend::Frontend;
use crate::state::AppState;
use boo_core::content::{ContentState, ContentType};
use boo_core::pane::{Pane, Tab, TabState};
use boo_core::workspace::Workspace;
use boo_core::{Id, SplitTree};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

/// A workspace that shows a tmux window, and what tmux last knew of it.
struct Link {
    client: Weak<Mutex<Client>>,
    window: String,
    active: Id,
    name: Option<String>,
    zoomed: Option<Id>,
}

/// Keeps tmux windows and their workspaces in step.
#[derive(Default)]
pub struct TmuxRuntime {
    /// By workspace id.
    links: HashMap<Id, Link>,
    /// The window each client shows, by client.
    shown: HashMap<usize, String>,
}

fn key(client: &Weak<Mutex<Client>>) -> usize {
    client.as_ptr() as usize
}

impl TmuxRuntime {
    /// Applies what the clients reported and sends the user's changes.
    /// True when the model changed.
    pub fn tick(&mut self, state: &mut AppState, frontend: &mut dyn Frontend, events: &Events) -> bool {
        super::set_options(options(state));
        let mut changed = false;
        for (client, action) in super::take_actions() {
            changed |= self.apply(state, frontend, events, &client, action);
        }
        if self.links.is_empty() {
            if changed {
                crate::control::sync_terminals(state, frontend);
            }
            return changed;
        }
        self.links.retain(|workspace, link| link.client.strong_count() > 0 && find(state, *workspace).is_some());
        changed |= self.adopt_new_tabs(state, frontend);
        self.send_changes(state);
        if changed {
            crate::control::sync_terminals(state, frontend);
        }
        changed
    }

    fn apply(
        &mut self,
        state: &mut AppState,
        frontend: &mut dyn Frontend,
        events: &Events,
        client: &Weak<Mutex<Client>>,
        action: HostAction,
    ) -> bool {
        match action {
            HostAction::OpenWindow { window, name, tree, panes, active, zoomed, focus } => {
                let Some(gateway) = client.upgrade().map(|client| lock(&client).gateway()) else { return false };
                self.open(state, frontend, client, gateway, window, name, tree, panes, active, zoomed, focus);
                true
            }
            HostAction::Layout { window, tree, panes, zoomed } => {
                let Some((id, link)) = self.link_mut(client, &window) else { return false };
                let Some(workspace) = find_mut(state, id) else { return false };
                let folder = workspace.folder_path.clone();
                let new = panes.iter().map(|pane| tmux_pane(pane, &folder)).collect();
                workspace.adopt(tree, new);
                workspace.set_zoomed_pane_id(zoomed);
                link.zoomed = workspace.zoomed_pane_id();
                link.active = workspace.active_pane_id();
                adopt_sessions(frontend, panes);
                true
            }
            HostAction::Rename { window, name } => {
                let Some((id, link)) = self.link_mut(client, &window) else { return false };
                let Some(workspace) = find_mut(state, id) else { return false };
                workspace.custom_name = Some(name.clone());
                link.name = Some(name);
                true
            }
            HostAction::CloseWindow { window } => {
                let Some((id, _)) = self.link_mut(client, &window) else { return false };
                self.links.remove(&id);
                remove_workspace(state, id)
            }
            HostAction::ShowWindow { window } => {
                let Some((id, _)) = self.link_mut(client, &window) else { return false };
                self.shown.insert(key(client), window);
                let Some((window, index)) = find(state, id) else { return false };
                state.windows[window].active_workspace = Some(index);
                true
            }
            HostAction::FocusPane { window, pane } => {
                let Some((id, link)) = self.link_mut(client, &window) else { return false };
                link.active = pane;
                let Some(workspace) = find_mut(state, id) else { return false };
                workspace.set_active_pane_id(pane);
                true
            }
            HostAction::Cwd { tab, path } => state.report_cwd(tab, &path, events),
            HostAction::Command { tab, command } => state.report_title(tab, &command, events),
            HostAction::Clipboard { text } => {
                frontend.copy_to_clipboard(text);
                false
            }
            HostAction::Refresh => false,
            HostAction::Ended => {
                let mine: Vec<Id> =
                    self.links.iter().filter(|(_, link)| link.client.ptr_eq(client)).map(|(id, _)| *id).collect();
                self.shown.remove(&key(client));
                let mut changed = false;
                for id in mine {
                    self.links.remove(&id);
                    changed |= remove_workspace(state, id);
                }
                changed
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn open(
        &mut self,
        state: &mut AppState,
        frontend: &mut dyn Frontend,
        client: &Weak<Mutex<Client>>,
        gateway: Id,
        window: String,
        name: String,
        tree: SplitTree,
        panes: Vec<NewPane>,
        active: Option<Id>,
        zoomed: Option<Id>,
        focus: bool,
    ) {
        if state.windows.is_empty() {
            return;
        }
        // Next to the gateway's workspace, after the windows already open.
        let (window_index, mut at) = match state.locate_tab(gateway) {
            Some(location) => (location.window, location.workspace + 1),
            None => (state.active_window.min(state.windows.len() - 1), state.windows[0].workspaces.len()),
        };
        let mine: Vec<Id> =
            self.links.iter().filter(|(_, link)| link.client.ptr_eq(client)).map(|(id, _)| *id).collect();
        for (index, workspace) in state.windows[window_index].workspaces.iter().enumerate() {
            if mine.contains(&workspace.id) {
                at = at.max(index + 1);
            }
        }
        let host = &mut state.windows[window_index];
        at = at.min(host.workspaces.len());
        let folder = host
            .workspaces
            .get(at.saturating_sub(1))
            .map(|workspace| workspace.folder_path.clone())
            .unwrap_or_default();
        let leaves = tree.leaf_ids();
        let Some(first) = leaves.first().copied() else { return };
        let active = active.filter(|pane| leaves.contains(pane)).unwrap_or(first);
        let mut workspace = Workspace::restored(folder.clone(), Id::new(), tree, active);
        workspace.custom_name = Some(name.clone());
        workspace.tmux_window_id = Some(window.clone());
        for pane in &panes {
            workspace.restore_pane(tmux_pane(pane, &folder));
        }
        workspace.set_active_pane_id(active);
        workspace.set_zoomed_pane_id(zoomed);
        let id = workspace.id;
        host.workspaces.insert(at, workspace);
        host.active_workspace = match host.active_workspace {
            _ if focus => Some(at),
            Some(shown) if shown >= at => Some(shown + 1),
            other => other.or(Some(at)),
        };
        if focus {
            self.shown.insert(key(client), window.clone());
        }
        if let Some(client) = client.upgrade() {
            lock(&client).shown_as(&window, id);
        }
        self.links.insert(id, Link { client: client.clone(), window, active, name: Some(name), zoomed });
        adopt_sessions(frontend, panes);
    }

    fn link_mut(&mut self, client: &Weak<Mutex<Client>>, window: &str) -> Option<(Id, &mut Link)> {
        self.links
            .iter_mut()
            .find(|(_, link)| link.client.ptr_eq(client) && link.window == window)
            .map(|(id, link)| (*id, link))
    }

    /// A tab the user added to a tmux workspace becomes a tmux window: tmux
    /// panes hold one tab each. Tabs that came with a terminal stay.
    fn adopt_new_tabs(&mut self, state: &mut AppState, frontend: &mut dyn Frontend) -> bool {
        let mut changed = false;
        for (id, link) in &self.links {
            let Some(client) = link.client.upgrade() else { continue };
            let Some(workspace) = find_mut(state, *id) else { continue };
            let strays: Vec<(Id, Id)> = workspace
                .panes()
                .values()
                .flat_map(|pane| pane.tabs().iter().map(move |tab| (pane.id, tab.id)))
                .filter(|(_, tab)| !frontend.has_terminal(*tab) && !lock(&client).owns_tab(*tab))
                .collect();
            for (pane_id, tab) in strays {
                let Some(pane) = workspace.pane_mut(pane_id) else { continue };
                let Some(index) = pane.index_of(tab) else { continue };
                if pane.tabs().len() > 1 {
                    pane.remove_tab(index);
                } else if workspace.can_close_pane(pane_id) {
                    workspace.close_pane(pane_id, true);
                } else {
                    continue;
                }
                lock(&client).new_window();
                changed = true;
            }
        }
        changed
    }

    /// Sends what the user changed in tmux workspaces since tmux last said.
    fn send_changes(&mut self, state: &AppState) {
        for (id, link) in &mut self.links {
            let Some(client) = link.client.upgrade() else { continue };
            let Some(workspace) = find(state, *id).map(|(w, i)| &state.windows[w].workspaces[i]) else { continue };
            let mut client = lock(&client);
            if workspace.active_pane_id() != link.active {
                link.active = workspace.active_pane_id();
                client.select_pane(link.active);
            }
            if workspace.custom_name != link.name {
                link.name = workspace.custom_name.clone();
                if let Some(name) = &link.name {
                    client.rename_window(&link.window, name);
                }
            }
            if workspace.zoomed_pane_id() != link.zoomed {
                if let Some(pane) = workspace.zoomed_pane_id().or(link.zoomed) {
                    client.toggle_zoom(pane);
                }
                link.zoomed = workspace.zoomed_pane_id();
            }
        }
        for window in &state.windows {
            let Some(shown) = window.active() else { continue };
            let Some(link) = self.links.get(&shown.id) else { continue };
            let Some(client) = link.client.upgrade() else { continue };
            let mut client = lock(&client);
            let key = key(&link.client);
            if self.shown.get(&key) != Some(&link.window) {
                self.shown.insert(key, link.window.clone());
                client.select_window(&link.window);
            }
            client.sync_size(&link.window, shown.split_tree(), shown.zoomed_pane_id());
        }
    }
}

fn options(state: &AppState) -> Options {
    let settings = &state.settings;
    Options {
        history_lines: settings.tmux_history_lines().max(0) as usize,
        pause_after_seconds: settings.tmux_pause_after_seconds().max(0) as u64,
        auto_unpause: settings.tmux_auto_unpause(),
        external_windows_in_background: settings.tmux_external_windows_in_background(),
        mirror_paste_buffer: settings.tmux_mirror_paste_buffer(),
        window_limit: settings.tmux_attach_window_limit().max(0) as usize,
    }
}

/// The Boo pane that shows a tmux pane: one terminal tab, owned by tmux.
fn tmux_pane(pane: &NewPane, folder: &str) -> Pane {
    let title = if pane.title.is_empty() { "tmux" } else { pane.title.as_str() };
    let content = ContentState::default_for(ContentType::Terminal, title, folder);
    let tab = Tab::with_id(pane.tab, TabState::new(content, folder, title));
    let mut built = Pane::with_tabs(pane.pane, vec![tab], 0);
    built.tmux_owned = true;
    built
}

fn adopt_sessions(frontend: &mut dyn Frontend, panes: Vec<NewPane>) {
    for pane in panes {
        frontend.adopt_session(pane.tab, pane.pane, Arc::clone(&pane.session));
    }
}

/// (window, index) of workspace `id`.
fn find(state: &AppState, id: Id) -> Option<(usize, usize)> {
    state.windows.iter().enumerate().find_map(|(window, host)| {
        host.workspaces.iter().position(|workspace| workspace.id == id).map(|index| (window, index))
    })
}

fn find_mut(state: &mut AppState, id: Id) -> Option<&mut Workspace> {
    let (window, index) = find(state, id)?;
    state.windows[window].workspaces.get_mut(index)
}

/// Removes workspace `id` and takes it out of its group, unless it is the
/// last of its window.
fn remove_workspace(state: &mut AppState, id: Id) -> bool {
    let Some((window, index)) = find(state, id) else { return false };
    if state.windows[window].workspaces.len() < 2 {
        return false;
    }
    state.remove_workspace(window, index);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::HeadlessFrontend;
    use crate::paths::BooPaths;
    use crate::state::Window;
    use boo_core::workspace::{SidebarWorkspaceState, WorkspaceGroup};
    use boo_term::{TermSize, VirtualPty};

    struct Nowhere;

    impl VirtualPty for Nowhere {
        fn write(&self, _: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn resize(&self, _: TermSize) {}
        fn close(&self) {}
    }

    fn pane() -> NewPane {
        let (session, _) =
            boo_term::Session::start_virtual(Arc::new(Nowhere), TermSize::new(80, 24), 10, || {}).unwrap();
        NewPane { pane: Id::new(), tab: Id::new(), session: Arc::new(session), title: "vim".into() }
    }

    fn open(window: &str, panes: Vec<NewPane>, focus: bool) -> HostAction {
        HostAction::OpenWindow {
            window: window.into(),
            name: format!("tmux {window}"),
            tree: SplitTree::Leaf(panes[0].pane),
            active: Some(panes[0].pane),
            panes,
            zoomed: None,
            focus,
        }
    }

    fn names(state: &AppState) -> Vec<Option<String>> {
        state.windows[0].workspaces.iter().map(|workspace| workspace.custom_name.clone()).collect()
    }

    #[test]
    fn windows_open_next_to_the_gateway_and_leave_with_it() {
        let mut state = AppState::new(BooPaths::new(std::env::temp_dir()));
        let workspaces = ["/tmp/a", "/tmp/b"].map(|dir| Workspace::new(dir, SidebarWorkspaceState::default()));
        state.windows.push(Window::new(workspaces.into(), Some(1)));
        let first = &state.windows[0].workspaces[0];
        let gateway = first.pane(first.active_pane_id()).unwrap().tabs()[0].id;
        let client = Client::new(gateway, Box::new(|_: &[u8]| {}), Box::new(|_: &str| {}), None, None);
        let weak = Arc::downgrade(&client);
        let (mut frontend, events) = (HeadlessFrontend::new(), Events::default());
        let mut runtime = TmuxRuntime::default();

        let (one, two) = (pane(), pane());
        runtime.apply(&mut state, &mut frontend, &events, &weak, open("@1", vec![one], true));
        runtime.apply(&mut state, &mut frontend, &events, &weak, open("@2", vec![two], false));
        assert_eq!(names(&state), [None, Some("tmux @1".into()), Some("tmux @2".into()), None]);
        assert_eq!(state.windows[0].active_workspace, Some(1));
        let shown = &state.windows[0].workspaces[1];
        assert_eq!(shown.tmux_window_id.as_deref(), Some("@1"));
        assert!(shown.pane(shown.active_pane_id()).unwrap().tmux_owned);
        let ids: Vec<String> = state.windows[0].workspaces.iter().map(|workspace| workspace.id.to_string()).collect();
        state.settings.set_workspace_groups(&[WorkspaceGroup::new("all", ids.clone())]);
        let members = |state: &AppState| state.settings.workspace_groups()[0].members.clone();

        let rename = HostAction::Rename { window: "@2".into(), name: "logs".into() };
        runtime.apply(&mut state, &mut frontend, &events, &weak, rename);
        let show = HostAction::ShowWindow { window: "@2".into() };
        runtime.apply(&mut state, &mut frontend, &events, &weak, show);
        assert_eq!(state.windows[0].active_workspace, Some(2));
        let close = HostAction::CloseWindow { window: "@1".into() };
        runtime.apply(&mut state, &mut frontend, &events, &weak, close);
        assert_eq!(names(&state), [None, Some("logs".into()), None]);
        assert_eq!(members(&state), [&ids[0], &ids[2], &ids[3]].map(String::clone), "it leaves its group");
        assert_eq!(state.windows[0].active_workspace, Some(1));

        runtime.apply(&mut state, &mut frontend, &events, &weak, HostAction::Ended);
        assert_eq!(names(&state), [None, None]);
        assert_eq!(members(&state), [&ids[0], &ids[3]].map(String::clone));
        assert!(runtime.links.is_empty());
    }
}
