//! Viewers for tab content other than the terminal.

use boo_core::content::{ContentState, ContentType};
use boo_core::id::Id;
use egui::Ui;

use crate::context::PluginContext;

pub trait ContentViewer {
    /// Stable id (`editor`, `image`, `markdown`, ...).
    fn id(&self) -> &'static str;

    /// Whether this viewer draws `kind`. The first registered viewer that
    /// handles a kind wins, so register specific viewers first.
    fn handles(&self, kind: ContentType) -> bool;

    /// Draws tab `tab`'s body into `ui`. Keep per-tab state keyed by `tab`.
    fn show(&mut self, ui: &mut Ui, tab: Id, state: &ContentState, cx: &mut PluginContext);

    /// Whether tab `tab` has changes a close would lose.
    fn is_dirty(&self, _tab: Id) -> bool {
        false
    }

    /// Saves tab `tab`'s changes; returns an error to show.
    fn save(&mut self, _tab: Id, _cx: &mut PluginContext) -> Result<(), String> {
        Ok(())
    }

    /// Runs a command addressed to this viewer, such as the yes of a
    /// [`crate::Confirm`] it asked for (put the tab id in the command id).
    /// Returns whether the id was its own.
    fn run_command(&mut self, _id: &str, _cx: &mut PluginContext) -> bool {
        false
    }

    /// Tab `tab` closed: drop its state.
    fn closed(&mut self, _tab: Id) {}
}
