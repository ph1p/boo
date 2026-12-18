//! Smart number keys (`digitKeysSelect` Auto): Cmd+1..9 act on the level the
//! user is at, tabs or workspaces, and Cmd+Shift+1..9 on the other one.
//!
//! The keymap binds Cmd+digit to the workspaces and Cmd+Shift+digit to the
//! tabs, as with `digitKeysSelect` Workspace. While the tabs are live the app
//! swaps the two ([`route`]), and the key hints label each target with the
//! chord that reaches it now ([`label_action`]). The HUD digits (Cmd+Opt)
//! always select tabs.
//!
//! The live level, in order:
//! - the pointer on a tab bar: tabs; on the workspace strip, sidebar or rail:
//!   workspaces ([`mark`], read one frame later);
//! - else tabs while the focused pane has more than one, workspaces when it
//!   has one (there is nothing to number).

use std::sync::atomic::{AtomicU8, Ordering};

use eframe::egui;

use crate::keys::Action;

/// What Cmd+1..9 reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Workspaces,
    Tabs,
}

/// This frame's level (`Level as u8`); Workspaces when smart digits are off.
static LIVE: AtomicU8 = AtomicU8::new(0);

/// The level under the pointer, and the frame that saw it.
#[derive(Clone, Copy)]
struct Hover {
    frame: u64,
    level: Level,
}

fn hover_id() -> egui::Id {
    egui::Id::unique("boo.digits.hover")
}

/// Marks `rect` as a place whose digits are `level` when the pointer is on
/// it: the tab bars, the workspace strip, the sidebar and the rail.
pub fn mark(ui: &egui::Ui, rect: egui::Rect, level: Level) {
    if ui.rect_contains_pointer(rect) {
        let ctx = ui.ctx();
        let frame = ctx.cumulative_frame_nr();
        ctx.data_mut(|d| d.insert_temp(hover_id(), Hover { frame, level }));
    }
}

/// The level marked under the pointer this frame or the last one.
fn hovered(ctx: &egui::Context) -> Option<Level> {
    let now = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<Hover>(hover_id())).filter(|h| h.frame + 1 >= now).map(|h| h.level)
}

/// The live level: the one under the pointer, else tabs while the focused
/// pane has more than one.
pub fn live_level(hovered: Option<Level>, tabs: usize) -> Level {
    hovered.unwrap_or(if tabs > 1 { Level::Tabs } else { Level::Workspaces })
}

/// Works out this frame's level, before the chrome draws. `smart` is
/// [`crate::keymap::Keymap::smart_digits`]; `tabs` the focused pane's count.
pub fn update(ctx: &egui::Context, smart: bool, tabs: usize) {
    let level = if smart { live_level(hovered(ctx), tabs) } else { Level::Workspaces };
    LIVE.store(level as u8, Ordering::Relaxed);
}

/// This frame's level.
pub fn live() -> Level {
    if LIVE.load(Ordering::Relaxed) == Level::Tabs as u8 {
        Level::Tabs
    } else {
        Level::Workspaces
    }
}

/// The action a digit chord runs at `level`: while the tabs are live, the
/// workspace chord selects the tab and the tab chord switches the workspace.
pub fn route(action: Action, level: Level) -> Action {
    match (action, level) {
        (Action::SwitchWorkspace(n), Level::Tabs) => Action::SelectTab(n),
        (Action::SelectTab(n), Level::Tabs) => Action::SwitchWorkspace(n),
        _ => action,
    }
}

/// Whether a key press with `mods` goes through [`route`]: Cmd+digit and
/// Cmd+Shift+digit do, the HUD digits (with Alt) keep selecting tabs.
pub fn routes(mods: egui::Modifiers) -> bool {
    !mods.alt
}

/// The action whose key reaches `action` now: [`route`] is its own inverse.
pub fn label_action(action: Action) -> Action {
    route(action, live())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_wins_then_the_focused_panes_tab_count() {
        assert_eq!(live_level(Some(Level::Workspaces), 5), Level::Workspaces);
        assert_eq!(live_level(Some(Level::Tabs), 1), Level::Tabs);
        assert_eq!(live_level(None, 3), Level::Tabs);
        assert_eq!(live_level(None, 1), Level::Workspaces);
        assert_eq!(live_level(None, 0), Level::Workspaces);
    }

    #[test]
    fn tabs_live_swap_the_two_chords_and_workspaces_keep_them() {
        assert_eq!(route(Action::SwitchWorkspace(2), Level::Tabs), Action::SelectTab(2));
        assert_eq!(route(Action::SelectTab(9), Level::Tabs), Action::SwitchWorkspace(9));
        assert_eq!(route(Action::SwitchWorkspace(2), Level::Workspaces), Action::SwitchWorkspace(2));
        assert_eq!(route(Action::SelectTab(4), Level::Workspaces), Action::SelectTab(4));
        assert_eq!(route(Action::NewTab, Level::Tabs), Action::NewTab);
    }

    #[test]
    fn the_hud_digits_do_not_route() {
        assert!(routes(egui::Modifiers::COMMAND));
        assert!(routes(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT));
        assert!(!routes(egui::Modifiers::COMMAND | egui::Modifiers::ALT));
    }

    #[test]
    fn a_pointer_mark_lasts_one_frame() {
        let ctx = egui::Context::default();
        assert_eq!(hovered(&ctx), None);
        let frame = ctx.cumulative_frame_nr();
        ctx.data_mut(|d| d.insert_temp(hover_id(), Hover { frame, level: Level::Tabs }));
        assert_eq!(hovered(&ctx), Some(Level::Tabs));
    }
}
