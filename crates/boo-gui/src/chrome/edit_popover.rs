//! The small dialog behind Rename… and New Group… in the workspace, group
//! and tab group menus: a name field and colour swatches. Native menus
//! cannot hold either, so they open this instead of editing inline.
//!
//! It also takes every choice made in those menus ([`workspace_menu`]): an
//! app action goes on to the app, an edit opens here.

use boo_core::pane::WorkspaceColor;
use boo_core::Id;
use boo_plugin::style::Space;
use boo_plugin::ui::{field_label, swatches, text_field, Dialog, Outcome};
use eframe::egui;

use super::tab_ops::TabOp;
use super::workspace_menu::{self, Choice};
use super::workspace_ops::WorkspaceOp;
use super::{ChromeAction, Cx, Keyboard, Part, Slot};
use crate::plugin_host::PluginHost;

/// What the dialog edits, and the values it starts from.
#[derive(Clone, Debug, PartialEq)]
pub enum EditTarget {
    /// `color` is `None` for a custom colour no preset matches.
    Workspace {
        id: Id,
        name: String,
        color: Option<WorkspaceColor>,
    },
    WorkspaceGroup {
        id: String,
        name: String,
        color: Option<WorkspaceColor>,
    },
    /// A new workspace group holding `workspace`.
    NewWorkspaceGroup {
        workspace: Id,
        name: String,
    },
    TabGroup {
        pane: Id,
        group: Id,
        name: String,
        color: WorkspaceColor,
    },
}

impl EditTarget {
    fn title(&self) -> &'static str {
        match self {
            EditTarget::Workspace { .. } => "Edit Workspace",
            EditTarget::WorkspaceGroup { .. } | EditTarget::TabGroup { .. } => "Edit Group",
            EditTarget::NewWorkspaceGroup { .. } => "New Group",
        }
    }

    fn primary(&self) -> &'static str {
        match self {
            EditTarget::NewWorkspaceGroup { .. } => "Create",
            _ => "Save",
        }
    }

    fn name(&self) -> &str {
        match self {
            EditTarget::Workspace { name, .. }
            | EditTarget::WorkspaceGroup { name, .. }
            | EditTarget::NewWorkspaceGroup { name, .. }
            | EditTarget::TabGroup { name, .. } => name,
        }
    }

    fn color(&self) -> Option<WorkspaceColor> {
        match self {
            EditTarget::Workspace { color, .. } | EditTarget::WorkspaceGroup { color, .. } => *color,
            EditTarget::TabGroup { color, .. } => Some(*color),
            EditTarget::NewWorkspaceGroup { .. } => None,
        }
    }

    /// The colours to offer: workspaces and their groups may be neutral;
    /// tab groups always have one; a new group takes the next free one.
    fn palette(&self) -> &'static [WorkspaceColor] {
        match self {
            EditTarget::Workspace { .. } | EditTarget::WorkspaceGroup { .. } => &WorkspaceColor::ALL,
            EditTarget::TabGroup { .. } => &WorkspaceColor::PALETTE,
            EditTarget::NewWorkspaceGroup { .. } => &[],
        }
    }
}

/// What saving `name` and `color` for `target` asks the app to do: only
/// what changed. An empty name keeps the old one.
pub fn commit(target: &EditTarget, name: &str, color: Option<WorkspaceColor>) -> Vec<ChromeAction> {
    let name = name.trim();
    let renamed = (!name.is_empty() && name != target.name()).then(|| name.to_string());
    let recolored = color.filter(|c| Some(*c) != target.color());
    let mut out = Vec::new();
    match target {
        EditTarget::Workspace { id, .. } => {
            out.extend(renamed.map(|name| ChromeAction::Rename(*id, name)));
            out.extend(recolored.map(|color| ChromeAction::Workspace(WorkspaceOp::SetColor { workspace: *id, color })));
        }
        EditTarget::WorkspaceGroup { id, .. } => {
            let group = id.clone();
            out.extend(renamed.map(|name| ChromeAction::Workspace(WorkspaceOp::RenameGroup { group, name })));
            let group = id.clone();
            out.extend(recolored.map(|color| ChromeAction::Workspace(WorkspaceOp::SetGroupColor { group, color })));
        }
        EditTarget::NewWorkspaceGroup { workspace, name: suggested } => {
            let name = if name.is_empty() { suggested.clone() } else { name.to_string() };
            out.push(ChromeAction::Workspace(WorkspaceOp::NewGroup { workspace: *workspace, name }));
        }
        EditTarget::TabGroup { pane, group, .. } => {
            let (pane, group) = (*pane, *group);
            out.extend(renamed.map(|name| ChromeAction::Tab(TabOp::RenameGroup { pane, group, name })));
            out.extend(recolored.map(|color| ChromeAction::Tab(TabOp::SetGroupColor { pane, group, color })));
        }
    }
    out
}

/// The dialog's state while it is open.
struct Editing {
    target: EditTarget,
    name: String,
    color: Option<WorkspaceColor>,
    /// The name field still needs the focus.
    focus: bool,
}

/// The dialog: an overlay part, modal while open.
#[derive(Default)]
pub struct EditPopover {
    editing: Option<Editing>,
}

impl EditPopover {
    /// Opens the dialog on `target`.
    pub fn open(&mut self, target: EditTarget) {
        let name = target.name().to_string();
        let color = target.color();
        self.editing = Some(Editing { target, name, color, focus: true });
    }

    pub fn is_open(&self) -> bool {
        self.editing.is_some()
    }
}

impl Part for EditPopover {
    fn id(&self) -> &'static str {
        "edit-popover"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn keyboard(&self, _cx: &Cx) -> Keyboard {
        if self.is_open() {
            Keyboard::Exclusive
        } else {
            Keyboard::None
        }
    }

    fn modal(&self, _cx: &Cx) -> bool {
        self.is_open()
    }

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let mut out = Vec::new();
        match workspace_menu::take(ui.ctx()) {
            Some(Choice::Do(action)) => out.push(action),
            Some(Choice::Edit(target)) => self.open(target),
            Some(Choice::Rename(target)) => super::inline_rename::request(ui.ctx(), target),
            None => {}
        }
        let Some(editing) = self.editing.as_mut() else { return out };
        let palette = editing.target.palette();
        let colors: Vec<(Option<egui::Color32>, String)> = palette
            .iter()
            .map(|&color| {
                let fill = (color != WorkspaceColor::None).then(|| cx.tokens.group_color(color));
                (fill, color.label().to_string())
            })
            .collect();
        let selected = editing.color.and_then(|c| palette.iter().position(|p| *p == c));
        let outcome = Dialog::new("boo.edit_popover", editing.target.title()).primary(editing.target.primary()).show(
            ui.ctx(),
            |ui, theme| {
                field_label(ui, theme, "Name");
                let field = text_field(ui, &mut editing.name, editing.target.name());
                if editing.focus {
                    field.request_focus();
                    editing.focus = false;
                }
                if !colors.is_empty() {
                    ui.add_space(Space::LG);
                    field_label(ui, theme, "Colour");
                    if let Some(i) = swatches(ui, theme, &colors, selected) {
                        editing.color = Some(palette[i]);
                    }
                }
            },
        );
        match outcome {
            Outcome::Open => {}
            Outcome::Confirm => {
                out.extend(commit(&editing.target, &editing.name, editing.color));
                self.editing = None;
            }
            Outcome::Alternate | Outcome::Cancel => self.editing = None,
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> EditTarget {
        EditTarget::Workspace { id: Id::new(), name: "api".into(), color: Some(WorkspaceColor::Blue) }
    }

    #[test]
    fn saving_unchanged_values_does_nothing() {
        assert!(commit(&workspace(), "api", Some(WorkspaceColor::Blue)).is_empty());
        assert!(commit(&workspace(), "  ", Some(WorkspaceColor::Blue)).is_empty());
    }

    #[test]
    fn saving_sends_only_what_changed() {
        let out = commit(&workspace(), " web ", Some(WorkspaceColor::Blue));
        assert!(matches!(out.as_slice(), [ChromeAction::Rename(_, name)] if name == "web"));
        let out = commit(&workspace(), "api", Some(WorkspaceColor::Red));
        assert!(matches!(
            out.as_slice(),
            [ChromeAction::Workspace(WorkspaceOp::SetColor { color: WorkspaceColor::Red, .. })]
        ));
        let group =
            EditTarget::TabGroup { pane: Id::new(), group: Id::new(), name: "g".into(), color: WorkspaceColor::Green };
        assert_eq!(commit(&group, "h", Some(WorkspaceColor::Pink)).len(), 2);
    }

    #[test]
    fn a_new_group_keeps_its_suggested_name_when_left_empty() {
        let target = EditTarget::NewWorkspaceGroup { workspace: Id::new(), name: "Group 2".into() };
        let out = commit(&target, "", None);
        assert!(matches!(
            out.as_slice(),
            [ChromeAction::Workspace(WorkspaceOp::NewGroup { name, .. })] if name == "Group 2"
        ));
    }
}
