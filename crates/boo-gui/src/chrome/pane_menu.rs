//! The right-click menu of a terminal pane: copy, paste, split, find, close.
//!
//! A program that reads the mouse (mouse reporting on) gets the right click
//! instead, as in other terminals; Shift+right-click still opens the menu.

use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::Icon;
use eframe::egui::{self, PointerButton};

use super::{ChromeAction, Model};
use crate::keys::Action;

fn owner() -> egui::Id {
    egui::Id::unique("boo.pane_menu")
}

/// Opens the menu when the pane under the pointer was right-clicked this
/// frame and no window or popup covers it.
pub fn open(ctx: &egui::Context, model: &Model) {
    let Some(pos) =
        ctx.input(|i| i.pointer.button_clicked(PointerButton::Secondary).then(|| i.pointer.interact_pos()).flatten())
    else {
        return;
    };
    if ctx.layer_id_at(pos).is_some_and(|layer| layer.order != egui::Order::Background) {
        return;
    }
    let Some(area) = model.area_at(pos) else { return };
    let Some((_, view)) = model.pane_view(area.pane) else { return };
    let shift = ctx.input(|i| i.modifiers.shift);
    if view.mouse_protocol().active() && !shift {
        return;
    }
    menu(view.selection_text().is_some(), model.mac).show(ctx, owner());
}

/// The menu's items. `selection`: the pane has selected text to copy.
fn menu(selection: bool, mac: bool) -> ActionMenu<ChromeAction> {
    let mut menu = ActionMenu::new();
    let item = |menu: &mut ActionMenu<ChromeAction>, action: Action, icon: Icon, enabled: bool| {
        menu.add(entry(action, mac).icon(icon).enabled(enabled), ChromeAction::Run(action));
    };
    item(&mut menu, Action::Copy, Icon::Copy, selection);
    item(&mut menu, Action::Paste, Icon::Clipboard, true);
    menu.separator();
    item(&mut menu, Action::SplitRight, Icon::Columns2, true);
    item(&mut menu, Action::SplitDown, Icon::Rows2, true);
    menu.separator();
    item(&mut menu, Action::Find, Icon::Search, true);
    item(&mut menu, Action::ComposeScript, Icon::SquareTerminal, true);
    item(&mut menu, Action::ToggleRecording, Icon::CircleDot, true);
    menu.separator();
    item(&mut menu, Action::CloseTab, Icon::X, true);
    menu
}

/// `action` under its command title, with its shortcut on macOS (elsewhere
/// app shortcuts add Shift, which the plain spec would not show).
pub(crate) fn entry(action: Action, mac: bool) -> MenuItem {
    let (title, spec) = crate::app_commands::title_and_shortcut(action).unwrap_or(("", ""));
    let item = MenuItem::new("", if title.is_empty() { format!("{action:?}") } else { title.to_string() });
    if mac && !spec.is_empty() {
        item.shortcut(spec)
    } else {
        item
    }
}

/// The action chosen in the pane menu since the last call.
pub fn take(ctx: &egui::Context) -> Option<ChromeAction> {
    ActionMenu::take(ctx, owner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::menu::MenuEntry;

    #[test]
    fn copy_needs_a_selection_and_every_item_has_a_title() {
        let (menu, actions) = menu(false, true).finish();
        let items: Vec<_> = menu
            .entries
            .iter()
            .filter_map(|e| match e {
                MenuEntry::Item(item) => Some(item),
                _ => None,
            })
            .collect();
        assert_eq!(items.len(), actions.len());
        assert!(items.iter().all(|i| !i.label.is_empty()));
        assert!(!items[0].enabled, "Copy without a selection");
        assert!(items[1].enabled);
        assert!(matches!(actions[0], ChromeAction::Run(Action::Copy)));
        let (menu, _) = super::menu(true, false).finish();
        assert!(matches!(&menu.entries[0], MenuEntry::Item(copy) if copy.enabled && copy.shortcut.is_none()));
    }
}
