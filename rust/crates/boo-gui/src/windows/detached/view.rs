//! One detached pane's window: its tabs and the active tab's terminal.

use boo_core::Id;
use eframe::egui::{self, pos2, vec2, ViewportBuilder, ViewportCommand, ViewportId};

use crate::chrome::Tokens;
use crate::core::GuiCore;
use crate::keys::Action;
use crate::native::window as native;
use crate::term_view::{TabView, TermStyle};
use crate::windows::view::{body, BodyEvent, BodyInput, StripTab, TitleBar};
use crate::windows::WindowsAction;

/// What happened in a detached pane's window.
#[derive(Debug, Default, PartialEq)]
pub struct Shown {
    /// For the app to run.
    pub actions: Vec<WindowsAction>,
    /// The user asked to put the pane back in the main window.
    pub attach: bool,
    /// The pane no longer exists.
    pub gone: bool,
    /// Where the window is now, when the platform says.
    pub frame: Option<super::Frame>,
}

pub fn viewport_id(pane: Id) -> ViewportId {
    ViewportId::from_hash_of(("boo-detached", pane.to_string()))
}

/// The tab after `index` (`step` 1) or before it (`step` -1), wrapping.
pub fn cycle(index: usize, count: usize, step: isize) -> usize {
    if count == 0 {
        return 0;
    }
    (index as isize + step).rem_euclid(count as isize) as usize
}

/// Draws the window of `pane`; call once a frame while it is detached.
/// `frame` places a new window (a restored session); without it the
/// platform picks.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ctx: &egui::Context,
    core: &GuiCore,
    pane: Id,
    frame: Option<super::Frame>,
    tokens: &Tokens,
    style: &TermStyle,
    mac: bool,
    scroll: &mut BodyInput,
) -> Shown {
    let mut shown = Shown::default();
    let Some((_, found, sessions)) = core.pane_anywhere(pane) else {
        shown.gone = true;
        return shown;
    };
    let active = found.active_tab_index().unwrap_or(0);
    let tabs: Vec<StripTab> = found
        .tabs()
        .iter()
        .enumerate()
        .map(|(index, tab)| StripTab { id: tab.id, title: tab.title().to_string(), active: index == active })
        .collect();
    let active_tab = found.active_tab().map(|tab| tab.id);
    let view = active_tab.and_then(|tab| sessions.get(&tab).cloned()).map(TabView::new);
    let title = tabs.get(active).map_or_else(|| "Boo".to_string(), |tab| format!("{} - Boo", tab.title));

    let builder = ViewportBuilder::default().with_title(title).with_min_inner_size(vec2(320.0, 200.0));
    let builder = match frame {
        Some([x, y, width, height]) => builder.with_position(pos2(x, y)).with_inner_size(vec2(width, height)),
        None => builder.with_inner_size(vec2(720.0, 460.0)),
    };
    // The main window's frame: on macOS the content runs under a transparent
    // title bar, and the band below draws the tabs beside the window buttons.
    let builder = native::frame(builder, crate::native::fonts::Os::current());
    let title_bar = native::custom_title_bar()
        .then_some(TitleBar { height: native::TITLE_BAR_HEIGHT, leading: native::TRAFFIC_LIGHT_INSET });
    let (events, mut close, now) = ctx.show_viewport_immediate(viewport_id(pane), builder, |ui, _| {
        let agent = active_tab.map(|tab| (tab, core));
        let events = body(ui, &tabs, view.as_ref(), agent, title_bar, style, tokens, mac, scroll);
        let (close, outer, inner) = ui.ctx().input(|i| {
            let viewport = i.viewport();
            (viewport.close_requested(), viewport.outer_rect, viewport.inner_rect)
        });
        let now = outer.zip(inner).map(|(outer, inner)| [outer.min.x, outer.min.y, inner.width(), inner.height()]);
        if close {
            // The app closes the tabs (an unsaved editor asks first) and stops
            // drawing the window.
            ui.ctx().send_viewport_cmd(ViewportCommand::CancelClose);
        }
        (events, close, now)
    });
    shown.frame = now;

    let count = tabs.len();
    for event in events {
        match event {
            BodyEvent::Select(index) => {
                core.set_active_tab_anywhere(pane, index);
                shown.actions.push(WindowsAction::Refresh);
            }
            BodyEvent::Run(Action::NextTab) => {
                core.set_active_tab_anywhere(pane, cycle(active, count, 1));
                shown.actions.push(WindowsAction::Refresh);
            }
            BodyEvent::Run(Action::PreviousTab) => {
                core.set_active_tab_anywhere(pane, cycle(active, count, -1));
                shown.actions.push(WindowsAction::Refresh);
            }
            BodyEvent::Run(Action::CloseTab) => shown.actions.extend(active_tab.map(WindowsAction::CloseTab)),
            // Close Window closes this window, like its close button.
            BodyEvent::Run(Action::CloseWindow) => close = true,
            BodyEvent::Run(Action::AttachPane) => shown.attach = true,
            BodyEvent::Run(action) => shown.actions.push(WindowsAction::Run(action)),
        }
    }
    // Closing the window closes what it holds, like a Swift window; whatever
    // stays open (an editor that asks first) goes back to the main window.
    if close {
        shown.actions.extend(tabs.iter().map(|tab| WindowsAction::CloseTab(tab.id)));
        shown.attach = true;
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_cycle_both_ways() {
        assert_eq!(cycle(0, 3, 1), 1);
        assert_eq!(cycle(2, 3, 1), 0);
        assert_eq!(cycle(0, 3, -1), 2);
        assert_eq!(cycle(0, 0, 1), 0);
    }

    #[test]
    fn each_pane_gets_its_own_window() {
        let (a, b) = (Id::new(), Id::new());
        assert_ne!(viewport_id(a), viewport_id(b));
        assert_eq!(viewport_id(a), viewport_id(a));
    }
}
