//! What the workspace lists share apart from layout: which group each
//! workspace is in, group tints, and the workspace and group context menus.
//! The top strip, the sidebar section, the rail and the title bar switcher
//! all use these.
//!
//! The menus are native ([`ActionMenu`]). A native menu cannot hold a text
//! field or colour swatches, so Rename… and New Group… open the edit
//! popover ([`super::edit_popover`]), which also takes every choice made in
//! these menus.

use std::collections::HashMap;

use boo_core::pane::WorkspaceColor;
use boo_core::workspace::{groups as group_list, WorkspaceGroup};
use boo_plugin::menu::{ActionMenu, MenuItem};
use boo_plugin::style::Icon;
use eframe::egui::{self, Color32};

use super::edit_popover::EditTarget;
use super::inline_rename::Target;
use super::workspace_ops::WorkspaceOp;
use super::ChromeAction;
use crate::workspaces::WorkspaceInfo;

/// An 8-bit RGB colour as egui draws it.
pub fn rgb(color: [u8; 3]) -> Color32 {
    Color32::from_rgb(color[0], color[1], color[2])
}

/// A workspace group's tint as egui draws it.
pub fn group_tint(group: &WorkspaceGroup) -> Option<Color32> {
    let to = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    group.resolved_color().map(|c| Color32::from_rgb(to(c.red), to(c.green), to(c.blue)))
}

/// The group of each workspace, as an index into `groups`; pinned
/// workspaces are never grouped.
pub fn group_of_each(workspaces: &[WorkspaceInfo], groups: &[WorkspaceGroup]) -> Vec<Option<usize>> {
    let by_member = group_list::group_id_by_member(groups);
    let index_of: HashMap<&str, usize> = groups.iter().enumerate().map(|(i, g)| (g.id.as_str(), i)).collect();
    workspaces
        .iter()
        .map(|ws| {
            (!ws.pinned)
                .then(|| by_member.get(&ws.id.to_string()))
                .flatten()
                .and_then(|gid| index_of.get(gid.as_str()).copied())
        })
        .collect()
}

/// What an item of these menus does: an app action, or open the editor.
#[derive(Clone, Debug)]
pub enum Choice {
    Do(ChromeAction),
    Edit(EditTarget),
    /// Rename in place: the part that shows it opens its inline field.
    Rename(Target),
}

/// The workspace menus' items.
pub type Menu = ActionMenu<Choice>;

/// Who owns the choice of every menu built here.
pub fn owner() -> egui::Id {
    egui::Id::unique("boo.workspace_menu")
}

/// Shows `menu` at the pointer; [`take`] returns the choice later.
pub fn show(ctx: &egui::Context, menu: Menu) {
    menu.show(ctx, owner());
}

/// The choice made in a menu shown with [`show`] since the last call.
pub fn take(ctx: &egui::Context) -> Option<Choice> {
    Menu::take(ctx, owner())
}

/// The preset a workspace colour is, if it is one; `None` for a custom one.
pub fn preset_of(color: Option<[u8; 3]>) -> Option<WorkspaceColor> {
    match color {
        None => Some(WorkspaceColor::None),
        Some([r, g, b]) => WorkspaceColor::ALL.into_iter().find(|preset| preset.rgb() == Some((r, g, b))),
    }
}

fn op(op: WorkspaceOp) -> Choice {
    Choice::Do(ChromeAction::Workspace(op))
}

/// The editor for workspace `ws`'s name and colour.
pub fn edit_workspace(ws: &WorkspaceInfo) -> EditTarget {
    EditTarget::Workspace { id: ws.id, name: ws.name.clone(), color: preset_of(ws.color) }
}

/// The Color submenu: the presets, the current one checked.
fn color_items(menu: &mut Menu, current: Option<WorkspaceColor>, pick: impl Fn(WorkspaceColor) -> Choice) {
    menu.submenu("Color", |menu| {
        for color in WorkspaceColor::ALL {
            menu.add(MenuItem::new("", color.label()).checked(current == Some(color)), pick(color));
        }
    });
}

/// A workspace's menu: rename, colour, duplicate, move, its group (Swift's
/// "Group" submenu), close.
pub fn workspace_items(
    menu: &mut Menu,
    workspaces: &[WorkspaceInfo],
    index: usize,
    group: Option<usize>,
    groups: &[WorkspaceGroup],
) {
    let Some(ws) = workspaces.get(index) else { return };
    menu.add(MenuItem::new("", "Rename…").icon(Icon::Pencil), Choice::Edit(edit_workspace(ws)));
    let id = ws.id;
    color_items(menu, preset_of(ws.color), |color| op(WorkspaceOp::SetColor { workspace: id, color }));
    if !ws.folder.is_empty() {
        let duplicate = ChromeAction::OpenWorkspace(ws.folder.clone().into());
        menu.add(MenuItem::new("", "Duplicate").icon(Icon::Copy), Choice::Do(duplicate));
    }
    menu.separator();
    let last = workspaces.len().saturating_sub(1);
    menu.add(
        MenuItem::new("", "Move Up").icon(Icon::ArrowUp).enabled(index > 0),
        op(WorkspaceOp::Reorder { from: index, to: index.saturating_sub(1) }),
    );
    menu.add(
        MenuItem::new("", "Move Down").icon(Icon::ArrowDown).enabled(index < last),
        op(WorkspaceOp::Reorder { from: index, to: index + 2 }),
    );
    if !ws.pinned {
        let current = group.and_then(|g| groups.get(g));
        let title = current.map_or("Group".to_string(), |g| format!("Group: {}", g.name));
        menu.submenu(title, |menu| {
            let name = group_list::next_name(groups);
            menu.add(
                MenuItem::new("", "New Group…").icon(Icon::FolderPlus),
                Choice::Edit(EditTarget::NewWorkspaceGroup { workspace: id, name }),
            );
            if !groups.is_empty() {
                menu.separator();
            }
            for group in groups {
                let member = current.is_some_and(|c| c.id == group.id);
                let target = (!member).then(|| group.id.clone());
                menu.add(
                    MenuItem::new("", &group.name).checked(member),
                    op(WorkspaceOp::Assign { workspace: id, group: target }),
                );
            }
            if current.is_some() {
                menu.separator();
                menu.add(
                    MenuItem::new("", "Remove from Group"),
                    op(WorkspaceOp::Assign { workspace: id, group: None }),
                );
            }
        });
    }
    if workspaces.len() > 1 && !ws.pinned {
        menu.separator();
        menu.add(
            MenuItem::new("", "Close Workspace").icon(Icon::X).destructive(),
            Choice::Do(ChromeAction::AskClose(id)),
        );
    }
}

/// Opens workspace `index`'s menu on a right click of `response`.
pub fn workspace_menu(
    response: &egui::Response,
    workspaces: &[WorkspaceInfo],
    index: usize,
    group: Option<usize>,
    groups: &[WorkspaceGroup],
) {
    if response.secondary_clicked() {
        let mut menu = Menu::new();
        workspace_items(&mut menu, workspaces, index, group, groups);
        show(&response.ctx, menu);
    }
}

/// A group header's menu, as Swift's: collapse, rename, colour, ungroup.
pub fn group_items(menu: &mut Menu, group: &WorkspaceGroup) {
    let id = group.id.clone();
    let toggle = if group.is_collapsed { "Expand" } else { "Collapse" };
    menu.action(toggle, op(WorkspaceOp::ToggleGroup(id.clone())));
    let current = if group.custom_color_hex.is_some() { None } else { Some(group.color) };
    menu.add(MenuItem::new("", "Rename…").icon(Icon::Pencil), Choice::Rename(Target::Group(id.clone())));
    let target = id.clone();
    color_items(menu, current, move |color| op(WorkspaceOp::SetGroupColor { group: target.clone(), color }));
    menu.separator();
    menu.action("Ungroup", op(WorkspaceOp::Ungroup(id)));
}

/// Opens `group`'s menu on a right click of `response`.
pub fn group_menu(response: &egui::Response, group: &WorkspaceGroup) {
    if response.secondary_clicked() {
        let mut menu = Menu::new();
        group_items(&mut menu, group);
        show(&response.ctx, menu);
    }
}

/// The title bar switcher's menu: every workspace (the shown one checked,
/// Cmd+1…9 hinted), New Workspace, and the shown one's own items.
pub fn switcher_items(menu: &mut Menu, workspaces: &[WorkspaceInfo], active: Option<usize>, groups: &[WorkspaceGroup]) {
    for (index, ws) in workspaces.iter().enumerate() {
        let mut item = MenuItem::new("", &ws.name).checked(active == Some(index));
        if index < 9 {
            item = item.shortcut(format!("Primary+{}", index + 1));
        }
        menu.add(item, Choice::Do(ChromeAction::Switch(index)));
    }
    menu.separator();
    menu.add(
        MenuItem::new("", "New Workspace").icon(Icon::Plus).shortcut("Primary+Shift+N"),
        Choice::Do(ChromeAction::NewWorkspace),
    );
    if let Some(index) = active.filter(|&i| i < workspaces.len()) {
        menu.separator();
        let group = group_of_each(workspaces, groups).get(index).copied().flatten();
        workspace_items(menu, workspaces, index, group, groups);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_match_their_rgb_and_custom_colours_match_none() {
        assert_eq!(preset_of(None), Some(WorkspaceColor::None));
        for color in WorkspaceColor::PALETTE {
            let (r, g, b) = color.rgb().unwrap();
            assert_eq!(preset_of(Some([r, g, b])), Some(color));
        }
        assert_eq!(preset_of(Some([1, 2, 3])), None);
    }
}
