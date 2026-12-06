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
    /// A single click, once the double-click window has passed: toggle.
    Toggle,
    /// A double-click: rename, with the group left as it was.
    Rename,
}

/// When a pending single click, pressed at `pressed`, turns into a toggle:
/// after the double-click window, and only once the button is up (a slow
/// second click is still on its way).
pub fn click_settles(pressed: f64, now: f64, window: f64, button_down: bool) -> bool {
    !button_down && now - pressed > window
}

/// A group head's `response` read as a toggle or a rename. A single click
/// toggles only once the double-click window has passed, so a double-click
/// renames without collapsing and re-expanding the group first. Call it
/// every frame the head is drawn.
pub fn head_click(ctx: &egui::Context, response: &egui::Response) -> HeadClick {
    let key = response.id.with("boo.head_click");
    if response.double_clicked() {
        ctx.data_mut(|d| d.remove::<f64>(key));
        return HeadClick::Rename;
    }
    let window = ctx.options(|o| o.input_options.max_double_click_delay);
    let (now, down) = ctx.input(|i| (i.time, i.pointer.any_down()));
    if response.clicked() {
        ctx.data_mut(|d| d.insert_temp(key, now));
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(window + 0.02));
        return HeadClick::None;
    }
    match ctx.data(|d| d.get_temp::<f64>(key)) {
        Some(pressed) if click_settles(pressed, now, window, down) => {
            ctx.data_mut(|d| d.remove::<f64>(key));
            HeadClick::Toggle
        }
        Some(_) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
            HeadClick::None
        }
        None => HeadClick::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_click_toggles_only_after_the_double_click_window_and_button_up() {
        assert!(!click_settles(1.0, 1.2, 0.3, false));
        assert!(!click_settles(1.0, 1.5, 0.3, true));
        assert!(click_settles(1.0, 1.31, 0.3, false));
    }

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
}
