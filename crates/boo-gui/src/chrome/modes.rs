//! Terminal modes: something that takes a terminal's keys for a while and
//! draws over it, like copy mode and quick select. One runs at a time. Each is
//! started by an app action, listed in [`standard`].

use boo_core::Id;
use eframe::egui::{self, Key, Modifiers, Painter};

use super::Tokens;
use crate::keys::Action;
use crate::layout::CellMetrics;
use crate::term_view::TabView;

/// What a mode does after a key or typed text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModeStep {
    Stay,
    /// Leave with nothing to hand over.
    Leave,
    /// Leave and copy this text.
    Copy(String),
    /// Leave and type this text into the prompt.
    Type(String),
}

/// A mode running on one tab.
pub trait TermMode {
    /// The tab it runs on; focusing another tab ends it.
    fn tab(&self) -> Id;
    /// The action that started it.
    fn action(&self) -> Action;
    fn key(&mut self, key: Key, mods: Modifiers, view: &TabView) -> ModeStep;
    /// Typed text; `shift`: Shift held.
    fn text(&mut self, text: &str, shift: bool, view: &TabView) -> ModeStep;
    /// Draws over the terminal at `inner`.
    fn paint(&self, painter: &Painter, inner: egui::Rect, cell: CellMetrics, view: &TabView, tokens: &Tokens);
    /// What Copy takes while the mode runs, instead of the terminal selection.
    fn selection_text(&self, _view: &TabView) -> Option<String> {
        None
    }
    /// Puts the terminal back as the mode found it.
    fn end(self: Box<Self>, _view: &TabView) {}
    /// The mouse wheel leaves the mode.
    fn ends_on_wheel(&self) -> bool {
        false
    }
}

/// Starts a mode on a tab; `None` when the tab has nothing for it.
pub type Start = fn(Id, &TabView) -> Option<Box<dyn TermMode>>;

/// A mode the app can start.
#[derive(Clone, Copy)]
pub struct ModeEntry {
    pub action: Action,
    /// The action restarts the mode when it already runs (quick select
    /// relabels); otherwise it does nothing then (copy mode keeps its cursor).
    pub restarts: bool,
    pub start: Start,
}

/// The modes behind their features.
#[allow(clippy::vec_init_then_push)]
pub fn standard() -> Vec<ModeEntry> {
    #[allow(unused_mut)]
    let mut modes = Vec::new();
    #[cfg(feature = "copy-mode")]
    modes.push(ModeEntry { action: Action::CopyMode, restarts: false, start: copy::start });
    #[cfg(feature = "quick-select")]
    modes.push(ModeEntry { action: Action::QuickSelect, restarts: true, start: quick::start });
    modes
}

#[cfg(feature = "copy-mode")]
mod copy {
    use super::*;
    use crate::copy_mode::view::{CopyModeView, Step};

    pub fn start(tab: Id, view: &TabView) -> Option<Box<dyn TermMode>> {
        CopyModeView::start(tab, view).map(|mode| Box::new(mode) as Box<dyn TermMode>)
    }

    fn step(step: Step) -> ModeStep {
        match step {
            Step::Stay => ModeStep::Stay,
            Step::Leave(Some(text)) => ModeStep::Copy(text),
            Step::Leave(None) => ModeStep::Leave,
        }
    }

    impl TermMode for CopyModeView {
        fn tab(&self) -> Id {
            self.tab
        }

        fn action(&self) -> Action {
            Action::CopyMode
        }

        fn key(&mut self, key: Key, mods: Modifiers, view: &TabView) -> ModeStep {
            step(CopyModeView::key(self, key, mods, view))
        }

        fn text(&mut self, text: &str, _shift: bool, view: &TabView) -> ModeStep {
            step(CopyModeView::text(self, text, view))
        }

        fn paint(&self, painter: &Painter, inner: egui::Rect, cell: CellMetrics, view: &TabView, tokens: &Tokens) {
            CopyModeView::paint(self, painter, inner, cell, view, tokens.accent, tokens.on_accent);
        }

        fn selection_text(&self, view: &TabView) -> Option<String> {
            CopyModeView::selection_text(self, view)
        }

        fn end(self: Box<Self>, view: &TabView) {
            CopyModeView::end(*self, view);
        }
    }
}

#[cfg(feature = "quick-select")]
mod quick {
    use super::*;
    use crate::quick_select::{view::QuickSelectView, Outcome};

    pub fn start(tab: Id, view: &TabView) -> Option<Box<dyn TermMode>> {
        QuickSelectView::start(tab, view).map(|mode| Box::new(mode) as Box<dyn TermMode>)
    }

    fn step(outcome: Outcome) -> ModeStep {
        match outcome {
            Outcome::Stay => ModeStep::Stay,
            Outcome::Cancel => ModeStep::Leave,
            Outcome::Pick { text, insert: true } => ModeStep::Type(text),
            Outcome::Pick { text, insert: false } => ModeStep::Copy(text),
        }
    }

    impl TermMode for QuickSelectView {
        fn tab(&self) -> Id {
            self.tab
        }

        fn action(&self) -> Action {
            Action::QuickSelect
        }

        fn key(&mut self, key: Key, _mods: Modifiers, _view: &TabView) -> ModeStep {
            step(QuickSelectView::key(self, key))
        }

        fn text(&mut self, text: &str, shift: bool, _view: &TabView) -> ModeStep {
            step(QuickSelectView::text(self, text, shift))
        }

        fn paint(&self, painter: &Painter, inner: egui::Rect, cell: CellMetrics, _view: &TabView, tokens: &Tokens) {
            QuickSelectView::paint(self, painter, inner, cell, tokens.accent, tokens.on_accent, tokens.scrim);
        }

        fn ends_on_wheel(&self) -> bool {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_mode_has_its_own_action() {
        let modes = standard();
        for (i, a) in modes.iter().enumerate() {
            assert!(modes[i + 1..].iter().all(|b| b.action != a.action));
        }
    }
}
