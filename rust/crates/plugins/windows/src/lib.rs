//! core windows: settings, command palette, command history, welcome, about,
//! and the recorder that gives command history its folders and exit codes

pub mod about;
pub mod form;
pub use boo_plugin::fuzzy;
pub mod history;
pub mod history_window;
pub mod palette;
pub mod recorder;
pub mod settings_model;
pub mod settings_pages;
pub mod settings_window;
pub mod shortcuts;
pub mod style;
pub mod theme_cards;
pub mod themes;
pub mod welcome;

use boo_plugin::{Manifest, Plugin, PluginContext, Registry};

/// Adds this crate's contributions to `registry`.
pub fn register(registry: &mut Registry) {
    registry.add_window(settings_window::SettingsWindow::default());
    registry.add_window(palette::Palette::default());
    registry.add_window(history_window::HistoryWindow::default());
    registry.add_window(welcome::Welcome::default());
    registry.add_window(about::About);
    registry.add_plugin(FirstLaunch);
    registry.add_plugin(recorder::Recorder::default());
}

/// Opens the welcome window on the first launch. A plugin without a panel,
/// so the host needs no welcome-specific code.
struct FirstLaunch;

impl Plugin for FirstLaunch {
    fn manifest(&self) -> Manifest {
        Manifest::new("welcome", "Welcome", "hand.wave")
            .description("Shows the welcome window on first launch.")
            .no_sidebar()
            .order(990)
    }

    fn activate(&mut self, cx: &mut PluginContext) {
        welcome::open_if_first_launch(cx.host, welcome::is_returning_user());
        // A debug hook: `BOO_OPEN_SETTINGS=1` (or a section title, such as
        // `Theme`) opens Settings at launch.
        if let Ok(value) = std::env::var("BOO_OPEN_SETTINGS") {
            let section = settings_model::Section::ALL
                .into_iter()
                .find(|s| s.title().eq_ignore_ascii_case(value.trim()))
                .unwrap_or(settings_model::Section::General);
            settings_window::open_at(cx.host, section);
        }
    }
}
