//! A host for tests: open tabs, terminals and processes in memory, and a
//! record of what the agent code typed, closed and posted.

use super::{AgentHost, Processes, Response, TabLocation, Terminals, Windows};
use crate::Id;
use serde_json::Value;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct FakeHost {
    /// Open tabs, each in a pane of its own.
    pub open: BTreeMap<Id, TabLocation>,
    pub foreground: BTreeMap<Id, i32>,
    pub dead: BTreeSet<i32>,
    /// Background shells by agent pid.
    pub shells: BTreeMap<i32, BTreeSet<i32>>,
    pub terminals_open: bool,
    pub at_shell: Option<bool>,
    /// Every tab runs on another machine.
    pub remote: bool,
    pub screens: BTreeMap<Id, String>,
    pub recent: BTreeMap<Id, String>,
    pub tasks: BTreeMap<Id, String>,
    pub orchestrator: Option<Id>,
    pub orchestrator_pane: Option<Id>,
    pub enabled: bool,
    pub focused: Option<Id>,
    pub typed: Vec<(Id, String)>,
    pub responses: Vec<(Id, Response)>,
    pub signals: Vec<(Id, String)>,
    pub closed: Vec<Id>,
    pub events: Vec<(String, Value)>,
    /// Unix seconds; each `now()` moves it a millisecond on, so events keep their order.
    pub clock: Cell<f64>,
}

impl Default for FakeHost {
    fn default() -> Self {
        Self {
            open: BTreeMap::new(),
            foreground: BTreeMap::new(),
            dead: BTreeSet::new(),
            shells: BTreeMap::new(),
            terminals_open: true,
            at_shell: None,
            remote: false,
            screens: BTreeMap::new(),
            recent: BTreeMap::new(),
            tasks: BTreeMap::new(),
            orchestrator: None,
            orchestrator_pane: None,
            enabled: true,
            focused: None,
            typed: Vec::new(),
            responses: Vec::new(),
            signals: Vec::new(),
            closed: Vec::new(),
            events: Vec::new(),
            clock: Cell::new(1_000_000.0),
        }
    }
}

impl FakeHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens a tab titled "tab".
    pub fn tab(&mut self) -> Id {
        let id = Id::new();
        self.open.insert(
            id,
            TabLocation {
                workspace_id: Id::new(),
                workspace_name: "ws".to_string(),
                workspace_folder: "/ws".to_string(),
                pane_id: Id::new(),
                tab_index: 0,
                title: "tab".to_string(),
                working_directory: "/ws".to_string(),
            },
        );
        id
    }

    fn tab_at(&self, location: &TabLocation) -> Option<Id> {
        self.open.iter().find(|(_, open)| open.pane_id == location.pane_id).map(|(id, _)| *id)
    }
}

impl Terminals for FakeHost {
    fn foreground_pid(&self, tab: Id) -> Option<i32> {
        self.foreground.get(&tab).copied()
    }

    fn read_screen(&self, tab: Id) -> Option<String> {
        self.screens.get(&tab).cloned()
    }

    fn read_recent(&self, tab: Id, _lines: usize) -> Option<String> {
        self.recent.get(&tab).cloned()
    }

    fn type_text(&mut self, tab: Id, text: &str) -> bool {
        if !self.terminals_open || !self.open.contains_key(&tab) {
            return false;
        }
        self.typed.push((tab, text.to_string()));
        true
    }

    fn send_response(&mut self, tab: Id, response: Response) -> bool {
        if !self.terminals_open || !self.open.contains_key(&tab) {
            return false;
        }
        self.responses.push((tab, response));
        true
    }

    fn at_shell(&self, _tab: Id) -> Option<bool> {
        self.at_shell
    }

    fn is_remote(&self, _tab: Id) -> bool {
        self.remote
    }
}

impl Processes for FakeHost {
    fn is_alive(&self, pid: i32) -> bool {
        !self.dead.contains(&pid)
    }

    fn background_shells(&self, pid: i32) -> BTreeSet<i32> {
        self.shells.get(&pid).cloned().unwrap_or_default()
    }
}

impl Windows for FakeHost {
    fn locate(&self, tab: Id) -> Option<TabLocation> {
        self.open.get(&tab).cloned()
    }

    fn active_tab(&self, pane: Id) -> Option<Id> {
        self.open.iter().find(|(_, location)| location.pane_id == pane).map(|(id, _)| *id)
    }

    fn is_focused(&self, location: &TabLocation) -> bool {
        self.focused.is_some() && self.tab_at(location) == self.focused
    }

    fn focus(&mut self, location: &TabLocation) {
        self.focused = self.tab_at(location);
    }

    fn signal_attention(&mut self, location: &TabLocation, body: &str) {
        if let Some(tab) = self.tab_at(location) {
            self.signals.push((tab, body.to_string()));
        }
    }

    fn close_tab(&mut self, tab: Id) {
        self.closed.push(tab);
        self.open.remove(&tab);
    }

    fn task_name(&self, tab: Id) -> Option<String> {
        self.tasks.get(&tab).cloned()
    }
}

impl AgentHost for FakeHost {
    fn agents_enabled(&self) -> bool {
        self.enabled
    }

    fn orchestrator_tab(&self) -> Option<Id> {
        self.orchestrator
    }

    fn orchestrator_pane(&self) -> Option<Id> {
        self.orchestrator_pane
    }

    fn post_event(&mut self, name: &str, payload: Value) {
        self.events.push((name.to_string(), payload));
    }

    fn now(&self) -> f64 {
        let now = self.clock.get();
        self.clock.set(now + 0.001);
        now
    }
}
