//! The right-click menus of a tab and of a tab group's chip, shared by
//! both tab bars. Items follow Swift's tab and group context menus.
//!
//! Both are native on macOS and Windows. The chip menu's Rename… opens the
//! edit popover ([`super::edit_popover`]), which also takes its choices.

use boo_core::pane::{Pane, TabGroup, WorkspaceColor};
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::Icon;
use eframe::egui;

use super::edit_popover::EditTarget;
use super::tab_ops::TabOp;
use super::workspace_menu::{self, Choice};
use super::{ChromeAction, Cx};

/// Who owns the tab menu's choice.
fn owner() -> egui::Id {
    egui::Id::unique("boo.tab_menu")
}

/// Shows `pane`'s tab `index` menu at the pointer.
pub fn show_tab_menu(ctx: &egui::Context, pane: &Pane, index: usize, cx: &Cx) {
    let mut menu = ActionMenu::new();
    tab_menu(&mut menu, pane, index, cx);
    menu.show(ctx, owner());
}

/// The action chosen in a tab menu since the last call.
pub fn take_tab_menu(ctx: &egui::Context) -> Option<ChromeAction> {
    ActionMenu::take(ctx, owner())
}

/// A tab's menu: close, move to another workspace, its group, and the
/// vertical tabs toggle.
fn tab_menu(menu: &mut ActionMenu<ChromeAction>, pane: &Pane, index: usize, cx: &Cx) {
    let Some(tab) = pane.tabs().get(index) else { return };
    menu.add(MenuItem::new("", "Close Tab").icon(Icon::X), ChromeAction::CloseTab(tab.id));
    let others: Vec<_> = cx.model.workspaces.iter().enumerate().filter(|(i, _)| cx.model.active != Some(*i)).collect();
    // As in Swift, the last tab may go too: its workspace then closes.
    if !others.is_empty() {
        menu.submenu("Move to Workspace", |menu| {
            for (workspace, info) in others {
                menu.action(&info.name, ChromeAction::Tab(TabOp::MoveToWorkspace { tab: tab.id, workspace }));
            }
        });
    }
    #[cfg(feature = "tab-groups")]
    group_items(menu, pane, index);
    #[cfg(feature = "vertical-tabs")]
    {
        menu.separator();
        let vertical = super::tab_bar::vertical_tabs(cx);
        menu.add(
            MenuItem::new("", "Vertical Tabs").checked(vertical),
            ChromeAction::Tab(TabOp::SetVerticalTabs(!vertical)),
        );
        if vertical {
            let right = matches!(super::tab_bar::tab_layout(cx), super::tab_bar::TabLayout::Column { right: true });
            menu.add(
                MenuItem::new("", "Tabs on Right").checked(right),
                ChromeAction::Tab(TabOp::SetVerticalTabsRight(!right)),
            );
        }
    }
}

/// New Group, Add to Group or Remove from Group. A crew's tabs stay put:
/// the agent code owns crews.
#[cfg(feature = "tab-groups")]
fn group_items(menu: &mut ActionMenu<ChromeAction>, pane: &Pane, index: usize) {
    let tab = &pane.tabs()[index];
    let op = |op| ChromeAction::Tab(op);
    match pane.group(tab.group_id) {
        Some(group) if group.is_crew() => {}
        Some(_) => {
            menu.separator();
            menu.action("Remove from Group", op(TabOp::RemoveFromGroup { pane: pane.id, index }));
        }
        None => {
            menu.separator();
            menu.action("New Group", op(TabOp::NewGroup { pane: pane.id, index }));
            let groups: Vec<_> = pane.groups().iter().filter(|group| !group.is_crew()).collect();
            if !groups.is_empty() {
                menu.submenu("Add to Group", |menu| {
                    for group in groups {
                        let name = if group.name.is_empty() { group.color.label() } else { group.name.clone() };
                        menu.action(name, op(TabOp::AddToGroup { pane: pane.id, index, group: group.id }));
                    }
                });
            }
        }
    }
}

/// A group chip's items: Rename… (the edit popover), colour, collapse,
/// ungroup (not for a crew), close.
pub fn group_chip_items(menu: &mut workspace_menu::Menu, pane: &Pane, group: &TabGroup) {
    let op = |op| Choice::Do(ChromeAction::Tab(op));
    let (pane_id, group_id) = (pane.id, group.id);
    let edit = EditTarget::TabGroup { pane: pane_id, group: group_id, name: group.name.clone(), color: group.color };
    menu.add(MenuItem::new("", "Rename…").icon(Icon::Pencil), Choice::Edit(edit));
    menu.submenu("Color", |menu| {
        for color in WorkspaceColor::PALETTE {
            menu.add(
                MenuItem::new("", color.label()).checked(group.color == color),
                op(TabOp::SetGroupColor { pane: pane_id, group: group_id, color }),
            );
        }
    });
    menu.separator();
    let toggle = if group.is_collapsed { "Expand Group" } else { "Collapse Group" };
    menu.action(toggle, op(TabOp::ToggleGroup { pane: pane_id, group: group_id }));
    if !group.is_crew() {
        menu.action("Ungroup", op(TabOp::Ungroup { pane: pane_id, group: group_id }));
    }
    menu.add(
        MenuItem::new("", "Close Group").icon(Icon::X).destructive(),
        op(TabOp::CloseGroup { pane: pane_id, group: group_id }),
    );
}

/// A group chip's menu, from inside the chip's `context_menu`: shows the
/// native menu and closes the egui popup at once. The edit popover takes
/// the choice.
pub fn group_menu(ui: &mut egui::Ui, pane: &Pane, group: &TabGroup, _cx: &Cx, _actions: &mut [ChromeAction]) {
    let mut menu = workspace_menu::Menu::new();
    group_chip_items(&mut menu, pane, group);
    workspace_menu::show(ui.ctx(), menu);
    ui.close();
}
