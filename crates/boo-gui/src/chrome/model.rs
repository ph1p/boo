//! What the chrome reads: the app state as of the last refresh, plus where
//! panes were drawn. The app owns it and writes it; parts only read it.

use std::collections::HashMap;
use std::sync::Arc;

use boo_core::workspace::Workspace;
use boo_core::Id;
use eframe::egui::{self, Pos2};

use super::panes::PaneArea;
use super::tab_ops::TabOp;
use crate::actions;
use crate::layout::{CellMetrics, Divider};
use crate::term_view::TabView;
use crate::workspaces::{AgentRow, WorkspaceInfo};

pub struct Model {
    /// The active workspace as of the last refresh.
    pub ws: Workspace,
    /// Running terminals of `ws`, by tab.
    pub views: HashMap<Id, TabView>,
    /// The window's workspaces and which one shows.
    pub workspaces: Vec<WorkspaceInfo>,
    pub active: Option<usize>,
    pub sidebar_visible: bool,
    /// The open sidebar's width setting, before the sidebar clamps it.
    pub sidebar_width: f32,
    pub sidebar_left: bool,
    /// Where the workspace list lives: title bar, sidebar section, or rail.
    pub workspaces_slot: boo_core::settings::WorkspacesSlot,
    pub default_folder: String,
    pub agents: Arc<Vec<AgentRow>>,
    /// Where each pane was drawn last, for hit tests and overlays.
    pub panes: Vec<PaneArea>,
    /// The cell size each pane drew its terminal with, by pane: a tab whose
    /// profile sets a font has its own. Panes missing here use the window's.
    pub pane_cells: HashMap<Id, CellMetrics>,
    /// Where each bar and side panel was drawn last, by part id.
    pub regions: Vec<(&'static str, egui::Rect)>,
    /// The split borders a drag can move, as last laid out.
    pub dividers: Vec<Divider>,
    /// The workspace a close confirmation is open for.
    pub confirm_close: Option<Id>,
    /// An editor tab with unsaved changes asked to close.
    pub confirm_discard: Option<Id>,
    /// The window closes once [`Model::confirm_discard`] is answered: the
    /// question came from closing the window, not the tab.
    pub closing_window: bool,
    /// The app quits once [`Model::confirm_discard`] is answered and no
    /// other editor has unsaved changes.
    pub quitting: bool,
    /// A drop that would move a workspace's last tab out, closing it.
    pub confirm_tab_move: Option<TabOp>,
    /// A program asked to read the clipboard (OSC 52): its tab, and the
    /// clipboard text it gets if the user allows it (`None`: no text).
    pub clipboard_read: Option<(Id, Option<String>)>,
    /// A paste into this tab that could run commands, while Boo asks first.
    pub confirm_paste: Option<(Id, String)>,
    /// An SSH host that lacks Boo Server, while Boo asks to install it.
    pub remote_install: Option<String>,
    /// Shortcuts and key encoding follow macOS conventions.
    pub mac: bool,
    /// Broadcast Input's member panes and their front tabs; empty when it is off.
    pub broadcast: Vec<(Id, Id)>,
    /// The sidebar's island card this frame: the sidebar paints it per
    /// island of its column. `None` draws them bare.
    pub sidebar_card: Option<super::islands::Card>,
    /// The sidebar has no workspaces, panel or island this frame: it
    /// shrinks to this width (0, or the switcher's rail).
    pub sidebar_fold: Option<f32>,
    /// Where the plugin switcher shows this frame: the layout's place,
    /// except that a column with nothing else in it hands it to the toolbar.
    pub switcher: boo_core::sidebar_layout::SwitcherPlace,
}

impl Model {
    /// Whether a pane of this workspace holds the workspace list: then no
    /// other place shows it, whatever `workspaces_slot` says.
    pub fn workspaces_in_pane(&self) -> bool {
        self.ws.shows_panel(boo_core::sidebar_layout::WORKSPACES)
    }

    pub fn new(ws: Workspace, default_folder: String) -> Self {
        Model {
            ws,
            views: HashMap::new(),
            workspaces: Vec::new(),
            active: None,
            sidebar_visible: true,
            sidebar_fold: None,
            switcher: boo_core::sidebar_layout::SwitcherPlace::Stack,
            sidebar_width: boo_plugin::style::Size::SIDEBAR_DEFAULT,
            sidebar_left: false,
            workspaces_slot: boo_core::settings::WorkspacesSlot::Titlebar,
            default_folder,
            agents: Arc::default(),
            panes: Vec::new(),
            regions: Vec::new(),
            dividers: Vec::new(),
            confirm_close: None,
            confirm_discard: None,
            closing_window: false,
            quitting: false,
            confirm_tab_move: None,
            clipboard_read: None,
            confirm_paste: None,
            remote_install: None,
            mac: cfg!(target_os = "macos"),
            broadcast: Vec::new(),
            pane_cells: HashMap::new(),
            sidebar_card: None,
        }
    }

    pub fn focused_tab(&self) -> Option<Id> {
        actions::focused_tab(&self.ws)
    }

    pub fn focused_view(&self) -> Option<&TabView> {
        self.focused_tab().and_then(|tab| self.views.get(&tab))
    }

    /// Writes typed `bytes` to the focused terminal and, while it is a
    /// Broadcast Input member, to every other member too.
    pub fn write_typed(&self, bytes: &[u8]) {
        self.each_typed(|view| view.write_input(bytes));
    }

    /// Pastes `text` like [`Model::write_typed`] writes.
    pub fn paste_typed(&self, text: &str) {
        self.each_typed(|view| view.paste_input(text));
    }

    /// Whether pasting `text` into `tab` could run commands at once, there
    /// or in a terminal Broadcast Input sends it to.
    pub fn paste_runs(&self, tab: Id, text: &str) -> bool {
        self.typed_views(tab).iter().any(|view| view.paste_runs(text))
    }

    /// Pastes `text` into `tab` and where Broadcast Input sends it, in place
    /// of what is selected on the command line.
    pub fn paste_into(&self, tab: Id, text: &str) {
        if let Some(view) = self.views.get(&tab) {
            if let Some(edit) = view.take_selection_edit(self.mac) {
                view.write_input(&edit);
            }
        }
        self.typed_views(tab).iter().for_each(|view| view.paste_input(text));
    }

    fn each_typed(&self, input: impl Fn(&TabView)) {
        let Some(tab) = self.focused_tab() else { return };
        self.typed_views(tab).into_iter().for_each(input);
    }

    /// The terminal of `tab`, then every one that gets what is typed there
    /// too. Empty when `tab` has no terminal.
    fn typed_views(&self, tab: Id) -> Vec<&TabView> {
        let Some(view) = self.views.get(&tab) else { return Vec::new() };
        let targets = boo_core::broadcast::Broadcast::targets(&self.broadcast, tab);
        std::iter::once(view).chain(targets.into_iter().filter_map(|target| self.views.get(&target))).collect()
    }

    /// The folder for a new tab or split: where the focused shell is now.
    pub fn next_cwd(&self) -> String {
        let tab = self.ws.pane(self.ws.terminal_pane_id()).and_then(actions::active_tab_of);
        tab.and_then(|t| self.views.get(&t))
            .and_then(TabView::session)
            .and_then(|s| s.cwd())
            .or_else(|| tab.and_then(|t| actions::tab_cwd(&self.ws, t)))
            .unwrap_or_else(crate::app::start_folder)
    }

    /// A pane's active tab and its view.
    pub fn pane_view(&self, pane: Id) -> Option<(Id, &TabView)> {
        let tab = self.ws.pane(pane).and_then(actions::active_tab_of)?;
        self.views.get(&tab).map(|view| (tab, view))
    }

    /// The pane whose body is under `pos`.
    pub fn area_at(&self, pos: Pos2) -> Option<PaneArea> {
        self.panes.iter().copied().find(|area| area.body.contains(pos))
    }

    /// The cell size of `pane`'s terminal, or `fallback` when it has not been drawn.
    pub fn cell_of(&self, pane: Id, fallback: CellMetrics) -> CellMetrics {
        self.pane_cells.get(&pane).copied().unwrap_or(fallback)
    }

    /// Where the focused pane was drawn.
    pub fn focused_area(&self) -> Option<PaneArea> {
        let pane = self.ws.active_pane_id();
        self.panes.iter().copied().find(|area| area.pane == pane)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_uses_its_own_cell_and_others_the_fallback() {
        let mut model = super::super::snapshot::model();
        let (own, other) = (Id::new(), Id::new());
        let global = CellMetrics::snapped(8.0, 16.0, 1.0);
        let profiled = CellMetrics::snapped(12.0, 24.0, 1.0);
        model.pane_cells.insert(own, profiled);
        assert_eq!(model.cell_of(own, global), profiled);
        assert_eq!(model.cell_of(other, global), global);
    }
}
