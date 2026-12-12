//! Inline renaming of a workspace or a workspace group, shared by the
//! sidebar, the header strip and the rail: a double click on a workspace, or
//! Rename… in a group's menu, puts a text field over the name. Return or a click outside commits, Escape cancels. A blank
//! or unchanged name changes nothing. While a field is open, the part that
//! shows it claims the keyboard.

use std::borrow::Cow;

use boo_core::Id;
use boo_plugin::icons::display_text;
use boo_plugin::style::{focus_ring_at, Radius, Space, Type};
use eframe::egui::{self, vec2, Color32, Rect, StrokeKind};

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

/// How a rename field looks: its type style, where the text sits, its ink,
/// and whether it draws its own backdrop. A [`Type`] alone gives a
/// left-aligned field on a backdrop with an accent ring.
#[derive(Clone, Debug)]
pub struct Look {
    pub font: egui::FontId,
    pub align: egui::Align,
    /// The text colour; `None` keeps the theme's.
    pub ink: Option<Color32>,
    /// Draw a backdrop and an accent ring; off when the host paints one.
    pub backdrop: bool,
}

impl From<Type> for Look {
    fn from(style: Type) -> Self {
        Look { font: style.font(), align: egui::Align::LEFT, ink: None, backdrop: true }
    }
}

impl Look {
    /// Text in `ink` with no backdrop and no margin, for a field that
    /// takes the place of the name it edits: the name stays where it was.
    pub fn inline(font: egui::FontId, ink: Color32, align: egui::Align) -> Self {
        Look { font, align, ink: Some(ink), backdrop: false }
    }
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

    /// Draws the field over `rect` as `look` says and reads this frame's keys.
    pub fn field(&mut self, ui: &mut egui::Ui, rect: Rect, look: Look) -> Outcome {
        // An emoji from the picker may carry a variation selector or a
        // joiner, which the fonts draw as a box: keep what the label shows.
        if let Cow::Owned(shown) = display_text(&self.text) {
            self.text = shown;
        }
        let margin = if look.backdrop { Space::XS } else { 0.0 };
        if look.backdrop {
            let visuals = ui.visuals();
            let border = visuals.widgets.inactive.bg_stroke;
            ui.painter().rect(rect, Radius::CONTROL, visuals.extreme_bg_color, border, StrokeKind::Inside);
        }
        let mut edit = egui::TextEdit::singleline(&mut self.text)
            .font(look.font)
            .frame(egui::Frame::NONE.inner_margin(vec2(margin, 0.0)))
            .desired_width(rect.width())
            .align(egui::Align2([look.align, egui::Align::Center]))
            .id(egui::Id::unique(("boo.inline_rename", &self.target)));
        if let Some(ink) = look.ink {
            edit = edit.text_color(ink);
        }
        let response = ui.put(rect, edit);
        if look.backdrop {
            focus_ring_at(ui, &response, rect, Radius::corners(Radius::CONTROL));
        }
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
pub fn show(
    rename: &mut Option<Rename>,
    ui: &mut egui::Ui,
    rect: Rect,
    look: impl Into<Look>,
    actions: &mut Vec<ChromeAction>,
) {
    let Some(field) = rename.as_mut() else { return };
    match field.field(ui, rect, look.into()) {
        Outcome::Editing => {}
        Outcome::Cancel => *rename = None,
        Outcome::Commit(action) => {
            actions.push(action);
            *rename = None;
        }
    }
}

/// Asks for an inline field on `target`, as a menu's Rename… does: the part
/// that shows it takes the request with [`requested`] and opens the field.
pub fn request(ctx: &egui::Context, target: Target) {
    ctx.data_mut(|data| data.insert_temp(request_key(), target));
}

/// Whether a rename of `target` was asked for; taking it ends the request.
pub fn requested(ctx: &egui::Context, target: &Target) -> bool {
    ctx.data_mut(|data| {
        let asked = data.get_temp::<Target>(request_key()).is_some_and(|t| t == *target);
        if asked {
            data.remove::<Target>(request_key());
        }
        asked
    })
}

fn request_key() -> egui::Id {
    egui::Id::unique("boo.inline_rename.request")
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
    fn a_request_opens_its_target_once() {
        let ctx = egui::Context::default();
        let a = Target::Group("a".into());
        request(&ctx, a.clone());
        assert!(!requested(&ctx, &Target::Group("b".into())));
        assert!(requested(&ctx, &a));
        assert!(!requested(&ctx, &a));
    }
}
