//! Extra OS windows next to the main one: detached panes and the quick
//! terminal. Each is an egui viewport drawn in the main window's frame.
//!
//! Swift Boo moves a pane or a workspace into a full second window. Here a
//! detached pane stays in its workspace in the core (the socket, agents and
//! the saved session still see it); the main window only leaves it out of the
//! layout and a second window draws it. The quick terminal is a shell of its
//! own outside the model, like Swift's quick terminal panel.
//!
//! The state is pure and tested (`detached`, `quick_terminal`); drawing and
//! input live in the `view` submodules. [`Windows`] ties them to the app.
//!
//! Both survive a relaunch: [`Windows::show`] reopens what the session file
//! held on its first frame and keeps the app's
//! [`SideWindows`](boo_core::session::SideWindows) current, which the app
//! writes on save. Each module turns its state into its session entry.

#[cfg(feature = "quick-terminal-global-hotkey")]
pub mod agent_jump;
#[cfg(feature = "detached-panes")]
pub mod detached;
#[cfg(feature = "quick-terminal")]
pub mod quick_terminal;
#[cfg(any(feature = "detached-panes", feature = "quick-terminal"))]
pub mod view;

use boo_core::workspace::Workspace;
use boo_core::Id;

use crate::keys::Action;

/// What a key pressed in a terminal window does there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyRoute {
    /// Copy the window's selection.
    Copy,
    /// Paste into the window's terminal.
    Paste,
    /// Scroll the window's terminal by pages (positive: up into history).
    ScrollPages(i32),
    /// The window or the app runs the action (close, cycle tabs, font size,
    /// attach, the quick terminal).
    Run(Action),
    /// The window's terminal runs the action (clear, scroll to top or bottom, prompt
    /// jumps, copy the last output).
    View(Action),
    /// Encode the key for the terminal.
    Terminal,
    /// A main-window shortcut (split, new tab, find...): swallowed, so its
    /// key does not reach the shell as text.
    Swallow,
}

/// Where a key goes in a terminal window, given the app shortcut it presses.
pub fn route(action: Option<Action>) -> KeyRoute {
    let Some(action) = action else { return KeyRoute::Terminal };
    match action {
        Action::Copy => KeyRoute::Copy,
        Action::Paste => KeyRoute::Paste,
        Action::ScrollPageUp => KeyRoute::ScrollPages(1),
        Action::ScrollPageDown => KeyRoute::ScrollPages(-1),
        Action::CloseTab
        | Action::NextTab
        | Action::PreviousTab
        | Action::FontBigger
        | Action::FontSmaller
        | Action::FontReset
        | Action::AttachPane
        | Action::CloseWindow
        | Action::ToggleQuickTerminal
        | Action::ToggleSecureKeyboardEntry
        | Action::Welcome { .. } => KeyRoute::Run(action),
        Action::ClearScreen
        | Action::ClearScrollback
        | Action::JumpToPrompt { .. }
        | Action::CopyLastOutput
        | Action::ScrollToTop
        | Action::ScrollToBottom => KeyRoute::View(action),
        Action::NewTab
        | Action::SplitRight
        | Action::SplitDown
        | Action::Focus(_)
        | Action::NewWorkspace
        | Action::ToggleSidebar
        | Action::OpenFolder
        | Action::Find
        | Action::ComposeScript
        | Action::SwitchWorkspace(_)
        | Action::WorkspaceBack
        | Action::CopyMode
        | Action::QuickSelect
        | Action::DetachPane
        | Action::QuickSwitcher
        | Action::ToggleCheatsheet
        | Action::CycleWorkspaces { .. }
        | Action::MoveWorkspace { .. }
        | Action::ToggleFrameHud
        | Action::ToggleRecording
        | Action::RecordAllPanes
        | Action::AddRecordingMarker
        | Action::StopAllRecordings
        | Action::ShowRecordingsFolder
        | Action::NewBrowserTab
        | Action::ClosePane
        | Action::ZoomPane
        | Action::EqualizeSplits
        | Action::FloatPane
        | Action::DockPane
        | Action::MinimisePane
        | Action::RestoreMinimised
        | Action::ToggleFullScreen
        | Action::NewWindow
        | Action::MoveWorkspaceToNewWindow
        | Action::MergeAllWindows
        | Action::CycleWindows { .. }
        | Action::UndoClose
        | Action::ToggleBroadcast
        | Action::PickPane
        | Action::CyclePanes { .. }
        | Action::StepWorkspace { .. }
        | Action::FocusHistory { .. }
        | Action::SelectTab(_)
        | Action::SaveAsRecipe
        | Action::SaveLayout { .. }
        | Action::ForgetLayout { .. }
        | Action::RevertLayout
        | Action::ToggleOrchestrator
        | Action::BookmarkFolder
        | Action::JumpToBookmark(_) => KeyRoute::Swallow,
    }
}

/// What the extra windows ask the app to do.
#[derive(Clone, Debug, PartialEq)]
pub enum WindowsAction {
    /// Run an app action as if pressed in the main window.
    Run(Action),
    /// Close a tab (an editor with unsaved changes asks first).
    CloseTab(Id),
    /// Show this tab in the main window (switching workspace if needed).
    Reveal(Id),
    /// Re-read the model.
    Refresh,
    /// Re-read the model and bring the core's key window forward (the
    /// agent jump moved it).
    FocusKeyWindow,
}

/// The extra windows' state, owned by the app.
#[derive(Default)]
pub struct Windows {
    #[cfg(feature = "detached-panes")]
    pub detached: detached::Detached,
    /// The shown workspace's full split tree, before detached panes were left out.
    #[cfg(feature = "detached-panes")]
    full: Option<(Id, boo_core::SplitTree)>,
    /// Wheel movement left over, per detached pane.
    #[cfg(feature = "detached-panes")]
    scrolls: std::collections::HashMap<Id, view::BodyInput>,
    #[cfg(feature = "quick-terminal")]
    pub quick: quick_terminal::view::QuickTerminalWindow,
    /// The agent jump hotkey.
    #[cfg(feature = "quick-terminal-global-hotkey")]
    pub agent_jump: agent_jump::AgentJump,
    /// Where restored detached windows open.
    #[cfg(feature = "detached-panes")]
    placed: std::collections::HashMap<Id, detached::Frame>,
    /// The saved windows were reopened (first frame).
    restored: bool,
    /// What was last handed to the app for the session file.
    #[cfg(any(feature = "detached-panes", feature = "quick-terminal"))]
    side: boo_core::session::SideWindows,
}

impl Windows {
    /// Leaves the detached panes out of the workspace the main window shows.
    /// A workspace never shows empty: when only detached panes are left,
    /// they all come back.
    pub fn reduce(&mut self, ws: &mut Workspace) {
        #[cfg(feature = "detached-panes")]
        {
            let full = ws.split_tree().clone();
            self.full = Some((ws.id, full.clone()));
            if !self.detached.has_hidden_in(ws.id) {
                return;
            }
            let Some(visible) = self.detached.visible_tree(ws.id, &full) else {
                self.detached.attach_workspace(ws.id);
                return;
            };
            let zoomed = ws.zoomed_pane_id();
            ws.set_split_tree(visible.clone());
            ws.set_zoomed_pane_id(zoomed.filter(|pane| visible.contains(*pane)));
            if !visible.contains(ws.active_pane_id()) {
                if let Some(first) = visible.leaf_ids().first() {
                    ws.set_active_pane_id(*first);
                }
            }
        }
        #[cfg(not(feature = "detached-panes"))]
        let _ = ws;
    }

    /// The split tree to store in the core for `tree`, the main window's
    /// (reduced) tree after a divider drag: the detached panes go back in.
    pub fn restore(&self, tree: boo_core::SplitTree) -> boo_core::SplitTree {
        #[cfg(feature = "detached-panes")]
        if let Some((ws, full)) = &self.full {
            let hidden = self.detached.hidden_in(*ws);
            if !hidden.is_empty() {
                return detached::restore(full, &tree, &hidden);
            }
        }
        tree
    }

    /// Detaches the focused pane of `ws`, the workspace the main window
    /// shows; `false` when it is the last pane left there. Returns the pane
    /// the main window should focus instead.
    #[allow(clippy::needless_return)] // one `return` per build
    pub fn detach(&mut self, ws: &Workspace) -> Option<Id> {
        #[cfg(feature = "detached-panes")]
        {
            let full = match &self.full {
                Some((id, tree)) if *id == ws.id => tree.clone(),
                _ => ws.split_tree().clone(),
            };
            let pane = ws.active_pane_id();
            if !self.detached.detach(ws.id, &full, pane) {
                return None;
            }
            return self.detached.visible_tree(ws.id, &full).and_then(|tree| tree.leaf_ids().first().copied());
        }
        #[cfg(not(feature = "detached-panes"))]
        {
            let _ = ws;
            None
        }
    }

    /// Re-attaches the pane detached last; its active tab to reveal.
    #[allow(clippy::needless_return)] // one `return` per build
    pub fn attach_last(&mut self, core: &crate::core::GuiCore) -> Option<Id> {
        #[cfg(feature = "detached-panes")]
        {
            let pane = self.detached.last()?;
            self.detached.attach(pane);
            return core.pane_anywhere(pane).and_then(|(_, pane, _)| pane.active_tab().map(|tab| tab.id));
        }
        #[cfg(not(feature = "detached-panes"))]
        {
            let _ = core;
            None
        }
    }

    /// Draws the detached panes' windows and the quick terminal; call once
    /// a frame after the main window. Returns what the app should do.
    #[allow(unused_variables, unused_mut)]
    pub fn show(
        &mut self,
        ctx: &eframe::egui::Context,
        core: &crate::core::GuiCore,
        tokens: &crate::chrome::Tokens,
        style: &crate::term_view::TermStyle,
        mac: bool,
    ) -> Vec<WindowsAction> {
        let mut out = Vec::new();
        if !std::mem::replace(&mut self.restored, true) && self.restore_session(core) {
            out.push(WindowsAction::Refresh);
        }
        #[cfg(feature = "detached-panes")]
        {
            let mut gone = Vec::new();
            let mut attach = Vec::new();
            for entry in self.detached.entries().to_vec() {
                let scroll = self.scrolls.entry(entry.pane).or_default();
                let placed = self.placed.get(&entry.pane).copied();
                let shown = detached::view::show(ctx, core, entry.pane, placed, tokens, style, mac, scroll);
                if let Some(frame) = shown.frame {
                    self.detached.set_frame(entry.pane, frame);
                }
                out.extend(shown.actions);
                if shown.gone {
                    gone.push(entry.pane);
                } else if shown.attach {
                    attach.push(entry.pane);
                }
            }
            for pane in attach {
                self.detached.attach(pane);
                if let Some(tab) = core.pane_anywhere(pane).and_then(|(_, p, _)| p.active_tab().map(|t| t.id)) {
                    out.push(WindowsAction::Reveal(tab));
                }
            }
            if !gone.is_empty() {
                self.detached.retain(|pane| !gone.contains(&pane));
                out.push(WindowsAction::Refresh);
            }
            self.scrolls.retain(|pane, _| self.detached.is_detached(*pane));
            self.placed.retain(|pane, _| self.detached.is_detached(*pane));
        }
        #[cfg(feature = "quick-terminal")]
        out.extend(self.quick.show(ctx, core, tokens, style, mac));
        #[cfg(feature = "quick-terminal-global-hotkey")]
        out.extend(self.agent_jump.poll(ctx, core));
        self.save_session(core);
        out
    }

    /// Reopens the windows the session file held: detaches the saved panes
    /// again (their tabs came back with their workspace) and arms the quick
    /// terminal to start in its saved folder. `true` when a pane was detached.
    #[allow(clippy::needless_return)] // one `return` per build
    fn restore_session(&mut self, core: &crate::core::GuiCore) -> bool {
        #[cfg(any(feature = "detached-panes", feature = "quick-terminal"))]
        {
            self.side = core.handler().with_state(|state| state.side_windows.clone());
            #[cfg(feature = "quick-terminal")]
            self.quick.restore(self.side.quick_terminal.clone());
        }
        #[cfg(feature = "detached-panes")]
        {
            let trees: std::collections::HashMap<Id, boo_core::SplitTree> = core.handler().with_state(|state| {
                state
                    .windows
                    .iter()
                    .flat_map(|window| &window.workspaces)
                    .map(|ws| (ws.id, ws.split_tree().clone()))
                    .collect()
            });
            self.detached.restore_session(&self.side.detached_panes, |ws| trees.get(&ws).cloned());
            let detached = &self.detached;
            self.placed =
                detached.entries().iter().filter_map(|entry| Some((entry.pane, detached.frame(entry.pane)?))).collect();
            return !detached.entries().is_empty();
        }
        #[cfg(not(feature = "detached-panes"))]
        {
            let _ = core;
            false
        }
    }

    /// Hands the windows' session entries to the app when they changed. Only
    /// the parts this build has are replaced; the others stay as loaded.
    fn save_session(&mut self, core: &crate::core::GuiCore) {
        #[cfg(not(any(feature = "detached-panes", feature = "quick-terminal")))]
        let _ = core;
        #[cfg(any(feature = "detached-panes", feature = "quick-terminal"))]
        {
            let mut side = self.side.clone();
            #[cfg(feature = "detached-panes")]
            {
                side.detached_panes = self.detached.to_session();
            }
            #[cfg(feature = "quick-terminal")]
            {
                side.quick_terminal = self.quick.session();
            }
            if side == self.side {
                return;
            }
            core.handler().with_state(|state| {
                #[cfg(feature = "detached-panes")]
                {
                    state.side_windows.detached_panes = side.detached_panes.clone();
                }
                #[cfg(feature = "quick-terminal")]
                {
                    state.side_windows.quick_terminal = side.quick_terminal.clone();
                }
            });
            self.side = side;
        }
    }

    /// Shows, focuses or hides the quick terminal; does
    /// nothing when the feature is not built.
    pub fn toggle_quick_terminal(&mut self, ctx: &eframe::egui::Context, core: &crate::core::GuiCore) {
        #[cfg(feature = "quick-terminal")]
        self.quick.toggle(ctx, core);
        #[cfg(not(feature = "quick-terminal"))]
        let _ = (ctx, core);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_core::PaneDirection;

    #[test]
    fn window_keys_stay_in_the_window_or_run_app_wide() {
        assert_eq!(route(None), KeyRoute::Terminal);
        assert_eq!(route(Some(Action::Copy)), KeyRoute::Copy);
        assert_eq!(route(Some(Action::Paste)), KeyRoute::Paste);
        assert_eq!(route(Some(Action::ScrollPageUp)), KeyRoute::ScrollPages(1));
        assert_eq!(route(Some(Action::ScrollPageDown)), KeyRoute::ScrollPages(-1));
        assert_eq!(route(Some(Action::CloseTab)), KeyRoute::Run(Action::CloseTab));
        assert_eq!(route(Some(Action::FontBigger)), KeyRoute::Run(Action::FontBigger));
        assert_eq!(route(Some(Action::ToggleQuickTerminal)), KeyRoute::Run(Action::ToggleQuickTerminal));
        assert_eq!(route(Some(Action::AttachPane)), KeyRoute::Run(Action::AttachPane));
        // The window's own terminal clears, jumps and copies.
        assert_eq!(route(Some(Action::ClearScrollback)), KeyRoute::View(Action::ClearScrollback));
        assert_eq!(route(Some(Action::CopyLastOutput)), KeyRoute::View(Action::CopyLastOutput));
        assert_eq!(route(Some(Action::ScrollToTop)), KeyRoute::View(Action::ScrollToTop));
        assert_eq!(route(Some(Action::ScrollToBottom)), KeyRoute::View(Action::ScrollToBottom));
        assert_eq!(route(Some(Action::CloseWindow)), KeyRoute::Run(Action::CloseWindow));
    }

    #[test]
    fn main_window_shortcuts_are_swallowed() {
        for action in [
            Action::NewTab,
            Action::SplitRight,
            Action::Focus(PaneDirection::Left),
            Action::Find,
            Action::ComposeScript,
            Action::SwitchWorkspace(2),
            Action::DetachPane,
        ] {
            assert_eq!(route(Some(action)), KeyRoute::Swallow, "{action:?}");
        }
    }
}
