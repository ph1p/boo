//! Inline renaming of a workspace or a workspace group, shared by the
//! sidebar, the header strip and the rail: a double click puts a text field
//! over the name. Return or a click outside commits, Escape cancels. A blank
//! or unchanged name changes nothing. While a field is open, the part that
//! shows it claims the keyboard.

use boo_core::Id;
use boo_plugin::style::{Space, Type};
use eframe::egui::{self, vec2, Rect};

use super::workspace_ops::WorkspaceOp;
use super::ChromeAction;

/// What is being renamed.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Workspace(Id),
    /// A group, by its id.
    Group(String),
}

/// An open rename field.
#[derive(Clone, Debug)]
pub struct Rename {
    pub target: Target,
    /// The name before the edit.
    original: String,
    /// The text so far.
    pub text: String,
    /// Whether the field took focus yet.
    focused: bool,
}

/// What a frame of the field ended in.
#[derive(Clone, Debug)]
pub enum Outcome {
    Editing,
    Cancel,
    /// Run this action; the field closes.
    Commit(ChromeAction),
}

impl Rename {
    pub fn new(target: Target, name: &str) -> Self {
        Self { target, original: name.to_string(), text: name.to_string(), focused: false }
    }

    pub fn workspace(id: Id, name: &str) -> Self {
        Self::new(Target::Workspace(id), name)
    }

    pub fn group(id: &str, name: &str) -> Self {
        Self::new(Target::Group(id.to_string()), name)
    }

    /// Whether this field renames `target`.
    pub fn is(&self, target: &Target) -> bool {
        self.target == *target
    }

    /// Draws the field over `rect` in `style` and reads this frame's keys.
    pub fn field(&mut self, ui: &mut egui::Ui, rect: Rect, style: Type) -> Outcome {
        let edit = egui::TextEdit::singleline(&mut self.text)
            .font(style.font())
            .margin(vec2(Space::XS, 1.0))
            .desired_width(rect.width())
            .id(egui::Id::unique(("boo.inline_rename", &self.target)));
        let response = ui.put(rect, edit);
        if !self.focused {
            response.request_focus();
            self.focused = true;
        }
        let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
        outcome(escape, response.lost_focus(), &self.target, &self.original, &self.text)
    }
}

/// The result of one frame: Escape cancels before anything else; losing
/// focus (Return, Tab or a click outside) commits a changed, non-blank name.
pub fn outcome(escape: bool, lost_focus: bool, target: &Target, original: &str, text: &str) -> Outcome {
    if escape {
        return Outcome::Cancel;
    }
    if !lost_focus {
        return Outcome::Editing;
    }
    let name = text.trim();
    if name.is_empty() || name == original {
        return Outcome::Cancel;
    }
    let name = name.to_string();
    Outcome::Commit(match target {
        Target::Workspace(id) => ChromeAction::Rename(*id, name),
        Target::Group(group) => ChromeAction::Workspace(WorkspaceOp::RenameGroup { group: group.clone(), name }),
    })
}

/// Runs one frame of `rename` over `rect`: commits into `actions` and
/// closes the field when it ends.
pub fn show(rename: &mut Option<Rename>, ui: &mut egui::Ui, rect: Rect, style: Type, actions: &mut Vec<ChromeAction>) {
    let Some(field) = rename.as_mut() else { return };
    match field.field(ui, rect, style) {
        Outcome::Editing => {}
        Outcome::Cancel => *rename = None,
        Outcome::Commit(action) => {
            actions.push(action);
            *rename = None;
        }
    }
}

/// What a click on a group head asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadClick {
    None,
    /// A single click: toggle at once.
    Toggle,
    /// A double-click: rename, and toggle back what its first click
    /// toggled, so the group ends as it was.
    Rename,
}

/// A group head's `response` read as a toggle or a rename. A click toggles
/// at once, so the group never waits out the double-click window; the
/// second click of a double-click undoes that toggle and starts a rename,
/// but only when its first click toggled this same head. A quick click on a
/// head that moved under the pointer, or a second click after a press that
/// toggled nothing, stays a toggle.
pub fn head_click(response: &egui::Response) -> HeadClick {
    let ctx = &response.ctx;
    let key = egui::Id::unique("boo.inline_rename.head_click");
    let now = ctx.input(|i| i.time);
    let previous = ctx.data(|data| data.get_temp::<(egui::Id, f64)>(key));
    let click = read_click(response.clicked(), response.double_clicked(), previous, response.id, now);
    match click {
        HeadClick::Toggle => {
            ctx.data_mut(|data| {
                data.insert_temp(key, (response.id, now));
            });
        }
        HeadClick::Rename => ctx.data_mut(|data| data.remove::<(egui::Id, f64)>(key)),
        HeadClick::None => {}
    }
    click
}

/// How long after a toggle a second click on the same head still renames.
const SECOND_CLICK: f64 = 0.5;

fn read_click(clicked: bool, double: bool, previous: Option<(egui::Id, f64)>, id: egui::Id, now: f64) -> HeadClick {
    let paired = previous.is_some_and(|(at, time)| at == id && now - time <= SECOND_CLICK);
    if double && paired {
        HeadClick::Rename
    } else if clicked || double {
        HeadClick::Toggle
    } else {
        HeadClick::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_cancels_even_when_focus_goes_too() {
        let target = Target::Group("g".into());
        assert!(matches!(outcome(true, true, &target, "Old", "New"), Outcome::Cancel));
        assert!(matches!(outcome(false, false, &target, "Old", "New"), Outcome::Editing));
    }

    #[test]
    fn return_or_a_click_outside_commits_the_trimmed_name() {
        let id = Id::new();
        assert!(matches!(
            outcome(false, true, &Target::Workspace(id), "web", " api "),
            Outcome::Commit(ChromeAction::Rename(got, name)) if got == id && name == "api"
        ));
        assert!(matches!(
            outcome(false, true, &Target::Group("g".into()), "Group", "Infra"),
            Outcome::Commit(ChromeAction::Workspace(WorkspaceOp::RenameGroup { group, name }))
                if group == "g" && name == "Infra"
        ));
    }

    #[test]
    fn a_blank_or_unchanged_name_changes_nothing() {
        let target = Target::Group("g".into());
        assert!(matches!(outcome(false, true, &target, "Group", "   "), Outcome::Cancel));
        assert!(matches!(outcome(false, true, &target, "Group", "Group "), Outcome::Cancel));
    }

    #[test]
    fn a_double_click_renames_only_after_a_toggle_of_the_same_head() {
        let a = egui::Id::unique("a");
        let b = egui::Id::unique("b");
        assert_eq!(read_click(true, false, None, a, 1.0), HeadClick::Toggle);
        assert_eq!(read_click(true, true, Some((a, 0.8)), a, 1.0), HeadClick::Rename);
        // The head moved under the pointer: the second click toggles it.
        assert_eq!(read_click(true, true, Some((b, 0.8)), a, 1.0), HeadClick::Toggle);
        // No first click on record (it was a drag, or long ago).
        assert_eq!(read_click(true, true, None, a, 1.0), HeadClick::Toggle);
        assert_eq!(read_click(true, true, Some((a, 0.2)), a, 1.0), HeadClick::Toggle);
        assert_eq!(read_click(false, false, Some((a, 0.9)), a, 1.0), HeadClick::None);
    }
}
