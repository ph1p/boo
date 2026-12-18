//! What terminals report about their tabs: context, cwd, titles, commands
//! and foreground processes.

use super::{environment_label, AppState, CommandRecord};
use crate::events::{serialize_remote_session, Events};
use crate::frontend::Frontend;
use boo_core::content::ContentType;
use boo_core::pane::Pane;
use boo_core::remote::{detect_session, RemoteSessionType, DETECT_SETTING, SETTINGS_PLUGIN};
use boo_core::Id;
use boo_ipc::Message;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Instant;

impl AppState {
    /// `get_context`'s `context` object for the focused terminal.
    pub fn context(&self) -> Message {
        let workspace = self.active_workspace();
        let pane = workspace.and_then(|workspace| workspace.pane(workspace.active_pane_id()));
        let tab = pane.and_then(|pane| pane.active_tab());
        let terminal_id = tab.map(|tab| tab.id).or(pane.map(|pane| pane.id)).unwrap_or_default();
        let state = tab.map(|tab| &tab.state);
        let remote = state.and_then(|state| state.remote_session.as_ref());
        let metadata = state.map(|state| state.foreground_process_metadata.clone()).unwrap_or_default();
        let mut context = Message::new();
        context.insert("terminal_id".into(), json!(terminal_id.to_string()));
        context.insert("pane_id".into(), json!(terminal_id.to_string()));
        context.insert("cwd".into(), json!(state.map_or("", |state| state.working_directory.as_str())));
        context.insert("process_name".into(), json!(state.map_or("", |state| state.foreground_process.as_str())));
        context.insert("process_metadata".into(), json!(metadata));
        context.insert("pane_count".into(), json!(workspace.map_or(0, |workspace| workspace.panes().len())));
        context.insert("tab_count".into(), json!(pane.map_or(1, |pane| pane.tabs().len())));
        context.insert("is_remote".into(), json!(remote.is_some()));
        context.insert("environment".into(), json!(environment_label(remote)));
        if let Some(pid) = state.and_then(|state| state.foreground_process_pid) {
            context.insert("process_pid".into(), json!(pid));
        }
        if let Some(category) = state.and_then(|state| state.foreground_process_category.as_ref()) {
            context.insert("process_category".into(), json!(category));
        }
        if let Some(remote) = remote {
            context.insert("remote_session".into(), Value::Object(serialize_remote_session(remote)));
        }
        if let Some(cwd) = state.and_then(|state| state.remote_working_directory.as_ref()) {
            context.insert("remote_cwd".into(), json!(cwd));
        }
        context
    }

    /// A terminal's working directory changed: update the tab, emit `cwd_changed`.
    pub fn report_cwd(&mut self, tab: Id, path: &str, events: &Events) -> bool {
        // During a remote session the shell that reports its folder runs there.
        let Some((pane, (changed, is_remote))) = self.with_tab(tab, |pane, index| {
            if pane.tabs()[index].state.remote_session.is_some() {
                (pane.update_remote_working_directory(index, Some(path)), true)
            } else {
                (pane.update_working_directory(index, path), false)
            }
        }) else {
            return false;
        };
        if changed {
            events.cwd_changed(path, is_remote, pane);
        }
        changed
    }

    /// A terminal's title changed: update the tab, emit `title_changed`.
    pub fn report_title(&mut self, tab: Id, title: &str, events: &Events) -> bool {
        let Some((pane, remote_cwd)) = self.with_tab(tab, |pane, index| {
            pane.update_title(index, title);
            // Remote shells without OSC 7 often show `user@host: ~/dir` as the title.
            let remote = pane.tabs()[index].state.remote_session.as_ref().is_some_and(RemoteSessionType::is_ssh_based);
            let cwd = remote.then(|| boo_core::remote::remote_cwd_from_title(title)).flatten();
            cwd.filter(|cwd| pane.update_remote_working_directory(index, Some(cwd)))
        }) else {
            return false;
        };
        events.title_changed(title, pane);
        if let Some(cwd) = remote_cwd {
            events.cwd_changed(&cwd, true, pane);
        }
        true
    }

    /// Marks the tab busy and emits `cmd_started`. False when no tab has that id.
    pub fn report_command_started(&mut self, tab: Id, command: String, events: &Events) -> bool {
        let Some((pane, ())) = self.with_tab(tab, |pane, index| pane.set_command_running(true, index)) else {
            return false;
        };
        events.command_started(&command, pane);
        self.log_command(tab, command.clone(), None);
        self.commands.insert(tab, (command, Instant::now()));
        true
    }

    fn log_command(&mut self, tab: Id, command: String, end: Option<(Option<i32>, f64)>) {
        const KEEP: usize = 256;
        self.command_seq += 1;
        if end.is_none() {
            self.command_blocks.insert(tab, self.command_seq);
        }
        self.command_log.push_back(CommandRecord { seq: self.command_seq, tab, command, end });
        while self.command_log.len() > KEEP {
            self.command_log.pop_front();
        }
    }

    /// The command starts and ends logged after `seq`, oldest first.
    pub fn command_log_since(&self, seq: u64) -> Vec<CommandRecord> {
        self.command_log.iter().filter(|r| r.seq > seq).cloned().collect()
    }

    /// Marks the tab idle and emits `cmd_ended` with the command and how long it ran. A missing
    /// exit code counts as 0. False when no tab has that id or no command was running there.
    pub fn report_command_ended(&mut self, tab: Id, exit_code: Option<i32>, events: &Events) -> bool {
        let Some((command, started)) = self.commands.remove(&tab) else {
            return false;
        };
        let Some((pane, ())) = self.with_tab(tab, |pane, index| pane.set_command_running(false, index)) else {
            return false;
        };
        let seconds = started.elapsed().as_secs_f64();
        events.command_ended(&command, exit_code.unwrap_or(0), seconds, pane);
        self.log_command(tab, command, Some((exit_code, seconds)));
        true
    }

    /// A terminal reset its title: back to its folder name, emit `title_changed`.
    pub fn reset_title(&mut self, tab: Id, events: &Events) -> bool {
        let Some((pane, Some(title))) = self.with_tab(tab, |pane, index| {
            let tab = pane.tab_mut(index)?;
            let title = boo_core::path::last_path_component(tab.working_directory()).to_string();
            if tab.title() == title {
                return None;
            }
            tab.set_title(title.clone());
            Some(title)
        }) else {
            return false;
        };
        events.title_changed(&title, pane);
        true
    }

    /// Reads every running terminal's foreground process from the frontend
    /// (the local process table, or a remote host's daemon) and reports the
    /// ones that changed. An agent gets the `ai` category for its tab icon.
    pub fn report_processes(&mut self, frontend: &dyn Frontend, events: &Events) -> bool {
        let tabs: Vec<Id> = self
            .windows
            .iter()
            .flat_map(|window| &window.workspaces)
            .flat_map(|workspace| workspace.panes().values())
            .flat_map(|pane| pane.tabs())
            .filter(|tab| tab.content_type() == ContentType::Terminal && frontend.has_terminal(tab.id))
            .map(|tab| tab.id)
            .collect();
        let mut changed = false;
        for tab in tabs {
            changed |= self.read_process(tab, frontend, events);
        }
        changed
    }

    /// Reads one terminal's foreground process; see [`Self::report_processes`].
    fn read_process(&mut self, tab: Id, frontend: &dyn Frontend, events: &Events) -> bool {
        let found = frontend.foreground_process(tab);
        // A terminal on another machine: its ssh is not ours to browse.
        let on_remote_host = found.as_ref().is_some_and(|process| process.pid.is_none());
        let process = found.unwrap_or_default();
        let category = process.agent_kind().map(|_| "ai");
        let mut changed = self.report_process(tab, &process.name, process.pid, category, BTreeMap::new(), events);
        if !on_remote_host {
            // An agent may run ssh, but its tab stays local.
            let session = category.is_none().then(|| detect_session(&process.name, &process.cmd)).flatten();
            changed |= self.report_remote_session(tab, session, events);
        }
        changed
    }

    /// Before a remote tab takes a reported folder or title: the session may
    /// have just ended, and then the report comes from the local shell. The
    /// process poll alone would see that up to a second late, and the remote
    /// explorer would list a local path on the host meanwhile.
    pub fn recheck_remote_session(&mut self, tab: Id, frontend: &dyn Frontend, events: &Events) {
        let remote = self.with_tab(tab, |pane, index| pane.tabs()[index].state.remote_session.is_some());
        if remote.is_some_and(|(_, remote)| remote) && frontend.has_terminal(tab) {
            self.read_process(tab, frontend, events);
        }
    }

    /// The foreground process changed: update the tab, emit `process_changed`.
    pub fn report_process(
        &mut self,
        tab: Id,
        name: &str,
        pid: Option<i32>,
        category: Option<&str>,
        metadata: BTreeMap<String, String>,
        events: &Events,
    ) -> bool {
        let Some((pane, changed)) = self.with_tab(tab, |pane, index| {
            pane.update_foreground_process(index, name, pid, category.map(str::to_string), metadata.clone())
        }) else {
            return false;
        };
        if changed {
            events.process_changed(name, category, pane, pid, &metadata);
        }
        changed
    }

    /// The remote session started or ended: update the tab, emit `remote_session_changed`.
    /// Off in the Files (Remote) settings: every tab reports no session.
    pub fn report_remote_session(&mut self, tab: Id, session: Option<RemoteSessionType>, events: &Events) -> bool {
        let detect = self.settings.plugin_bool(SETTINGS_PLUGIN, DETECT_SETTING, true);
        let session = session.filter(|_| detect);
        let Some((pane, changed)) =
            self.with_tab(tab, |pane, index| pane.update_remote_session(index, session.clone()))
        else {
            return false;
        };
        if changed {
            events.remote_session_changed(session.as_ref(), pane);
        }
        changed
    }

    /// Runs `change` on the pane holding `tab`; returns the pane id and the result.
    pub fn with_tab<T>(&mut self, tab: Id, change: impl FnOnce(&mut Pane, usize) -> T) -> Option<(Id, T)> {
        let location = self.locate_tab(tab)?;
        let pane = self.windows[location.window].workspaces[location.workspace].pane_mut(location.pane)?;
        Some((location.pane, change(pane, location.tab_index)))
    }
}
