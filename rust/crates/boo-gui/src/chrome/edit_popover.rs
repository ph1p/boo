//! The small dialog behind Rename… and New Group… in the workspace, group
//! and tab group menus: a name field and colour swatches. Native menus
//! cannot hold either, so they open this instead of editing inline.
//!
//! It also takes every choice made in those menus ([`workspace_menu`]): an
//! app action goes on to the app, an edit opens here.

use boo_core::pane::WorkspaceColor;
use boo_core::Id;
use boo_plugin::style::{Button, ButtonSize, Size, Space, Type};
use eframe::egui::{self, Key};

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

/// The width of the dialog's content.
const WIDTH: f32 = 280.0;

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
            None => {}
        }
        let Some(editing) = self.editing.as_mut() else { return out };
        let mut done = None;
        let modal = egui::Modal::new(egui::Id::unique("boo.edit_popover")).show(ui.ctx(), |ui| {
            ui.set_width(WIDTH);
            ui.label(Type::Title.rich(editing.target.title()));
            ui.add_space(Space::MD);
            let field = ui.add(
                egui::TextEdit::singleline(&mut editing.name)
                    .hint_text("Name")
                    .desired_width(f32::INFINITY)
                    .min_size(egui::vec2(0.0, Size::CONTROL)),
            );
            if editing.focus {
                field.request_focus();
                editing.focus = false;
            }
            let palette = editing.target.palette();
            if !palette.is_empty() {
                ui.add_space(Space::MD);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = Space::SM;
                    for &color in palette {
                        let ink = cx.tokens.group_color(color);
                        let neutral = color == WorkspaceColor::None;
                        let fill = if neutral { cx.tokens.neutral } else { ink };
                        if swatch(ui, fill, editing.color == Some(color), &color.label()).clicked() {
                            editing.color = Some(color);
                        }
                    }
                });
            }
            ui.add_space(Space::LG);
            ui.horizontal(|ui| {
                let save = ui.add(Button::primary("Save").size(ButtonSize::Lg));
                let enter = ui.input(|i| i.key_pressed(Key::Enter));
                if save.clicked() || enter {
                    done = Some(true);
                }
                if ui.add(Button::secondary("Cancel").size(ButtonSize::Lg)).clicked() {
                    done = Some(false);
                }
            });
        });
        if done.is_none() && (modal.should_close() || ui.input(|i| i.key_pressed(Key::Escape))) {
            done = Some(false);
        }
        if let Some(save) = done {
            if save {
                out.extend(commit(&editing.target, &editing.name, editing.color));
            }
            self.editing = None;
        }
        out
    }
}

/// A colour dot to pick: filled, ringed when `selected`.
fn swatch(ui: &mut egui::Ui, color: egui::Color32, selected: bool, label: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(Size::CONTROL_SM), egui::Sense::click());
    let radius = Size::CONTROL_SM / 2.0 - Space::XS;
    if selected {
        let ring = egui::Stroke::new(Size::ACTIVE_RING, ui.visuals().strong_text_color());
        ui.painter().circle_stroke(rect.center(), radius + Space::XXS + 1.0, ring);
    }
    let fill = if response.hovered() { color.gamma_multiply(0.85) } else { color };
    ui.painter().circle_filled(rect.center(), radius, fill);
    response.on_hover_text(Type::Body.rich(label))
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
