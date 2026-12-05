//! Modal dialogs: close a workspace, discard an editor's changes, move a
//! workspace's last tab out, pick a folder, and the agent approval the app asks before anything else.

use std::path::PathBuf;

use boo_plugin::style::{Button, ButtonSize, Space, Type};
use boo_plugin::ui::{field_label, text_field, Dialog, Outcome as DialogOutcome};
use eframe::egui::{self, Key};

use super::{ChromeAction, Cx, Part, Slot};
use crate::folder_picker::{FolderPicker, Outcome};
use crate::keys::Action;
use crate::plugin_host::PluginHost;

/// Asks before a workspace closes with its terminals, as Swift does.
#[derive(Clone, Copy, Debug, Default)]
pub struct ConfirmClose;

impl Part for ConfirmClose {
    fn id(&self) -> &'static str {
        "confirm-close"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn modal(&self, cx: &Cx) -> bool {
        cx.model.confirm_close.is_some()
    }

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let Some(id) = cx.model.confirm_close else { return Vec::new() };
        let Some(ws) = cx.model.workspaces.iter().find(|ws| ws.id == id) else {
            return vec![ChromeAction::CancelClose];
        };
        if crate::native_dialog::available() {
            let detail = format!("{} and {} close with it.", plural(ws.panes, "pane"), plural(ws.tabs.len(), "tab"));
            let title = format!("Close workspace \u{201c}{}\u{201d}?", ws.name);
            return match crate::native_dialog::ask(&title, &detail, &["Close", "Cancel"], true) {
                Some(0) => vec![ChromeAction::Close(id)],
                _ => vec![ChromeAction::CancelClose],
            };
        }
        let mut choice = None;
        let modal = egui::Modal::new(egui::Id::unique("close-workspace")).show(ui.ctx(), |ui| {
            ui.set_max_width(320.0);
            ui.label(Type::Title.rich(format!("Close workspace \u{201c}{}\u{201d}?", ws.name)));
            ui.label(format!("{} and {} close with it.", plural(ws.panes, "pane"), plural(ws.tabs.len(), "tab")));
            ui.add_space(Space::MD);
            ui.horizontal(|ui| {
                let close = ui.add(Button::destructive("Close").confirming(true).size(ButtonSize::Lg));
                if close.clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                    choice = Some(true);
                }
                if ui.add(Button::secondary("Cancel").size(ButtonSize::Lg)).clicked() {
                    choice = Some(false);
                }
            });
        });
        match choice {
            Some(true) => vec![ChromeAction::Close(id)],
            Some(false) => vec![ChromeAction::CancelClose],
            None if modal.should_close() => vec![ChromeAction::CancelClose],
            None => Vec::new(),
        }
    }
}

/// Asks before a drop moves a workspace's last tab into another one,
/// which closes the emptied workspace, as Swift does.
#[derive(Clone, Copy, Debug, Default)]
pub struct ConfirmTabMove;

impl Part for ConfirmTabMove {
    fn id(&self) -> &'static str {
        "confirm-tab-move"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn modal(&self, cx: &Cx) -> bool {
        cx.model.confirm_tab_move.is_some()
    }

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let Some(op) = cx.model.confirm_tab_move.clone() else { return Vec::new() };
        let Some(name) = super::tab_ops::closes_workspace(cx.core, &op) else {
            return vec![ChromeAction::CancelTabMove];
        };
        if crate::native_dialog::available() {
            let title = format!("Move last tab out of \u{201c}{name}\u{201d}?");
            let detail = "This is the only tab in that workspace. Moving it will close the workspace.";
            return match crate::native_dialog::ask(&title, detail, &["Move & Close Workspace", "Cancel"], true) {
                Some(0) => vec![ChromeAction::Tab(op)],
                _ => vec![ChromeAction::CancelTabMove],
            };
        }
        let mut choice = None;
        let modal = egui::Modal::new(egui::Id::unique("move-last-tab")).show(ui.ctx(), |ui| {
            ui.set_max_width(320.0);
            ui.label(Type::Title.rich(format!("Move last tab out of \u{201c}{name}\u{201d}?")));
            ui.label("This is the only tab in that workspace. Moving it will close the workspace.");
            ui.add_space(Space::MD);
            ui.horizontal(|ui| {
                let confirm = ui.add(Button::primary("Move & Close Workspace").size(ButtonSize::Lg));
                if confirm.clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                    choice = Some(true);
                }
                if ui.add(Button::secondary("Cancel").size(ButtonSize::Lg)).clicked() {
                    choice = Some(false);
                }
            });
        });
        match choice {
            Some(true) => vec![ChromeAction::Tab(op)],
            Some(false) => vec![ChromeAction::CancelTabMove],
            None if modal.should_close() => vec![ChromeAction::CancelTabMove],
            None => Vec::new(),
        }
    }
}

/// Asks before an editor tab with unsaved changes closes.
#[derive(Clone, Copy, Debug, Default)]
pub struct ConfirmDiscard;

impl Part for ConfirmDiscard {
    fn id(&self) -> &'static str {
        "confirm-discard"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn modal(&self, cx: &Cx) -> bool {
        cx.model.confirm_discard.is_some()
    }

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        if cx.model.confirm_discard.is_none() {
            return Vec::new();
        }
        let Some((tab, name)) = cx.discard.clone() else { return vec![ChromeAction::CancelDiscard] };
        if crate::native_dialog::available() {
            let title = format!("Save changes to \u{201c}{name}\u{201d}?");
            let detail = "Your changes are lost if you do not save them.";
            let buttons = ["Save", "Don\u{2019}t Save", "Cancel"];
            return match crate::native_dialog::ask(&title, detail, &buttons, false) {
                Some(0) => vec![ChromeAction::SaveAndClose(tab)],
                Some(1) => vec![ChromeAction::DiscardAndClose(tab)],
                _ => vec![ChromeAction::CancelDiscard],
            };
        }
        // Some(true): save, then close; Some(false): close without saving.
        let mut choice = None;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("discard-edits")).show(ui.ctx(), |ui| {
            ui.set_max_width(320.0);
            ui.label(Type::Title.rich(format!("Save changes to \u{201c}{name}\u{201d}?")));
            ui.label("Your changes are lost if you do not save them.");
            ui.add_space(Space::MD);
            ui.horizontal(|ui| {
                if ui.add(Button::primary("Save").size(ButtonSize::Lg)).clicked()
                    || ui.input(|i| i.key_pressed(Key::Enter))
                {
                    choice = Some(true);
                }
                if ui.add(Button::destructive("Don\u{2019}t Save").size(ButtonSize::Lg)).clicked() {
                    choice = Some(false);
                }
                cancel = ui.add(Button::secondary("Cancel").size(ButtonSize::Lg)).clicked();
            });
        });
        if cancel || (choice.is_none() && modal.should_close()) {
            return vec![ChromeAction::CancelDiscard];
        }
        match choice {
            Some(true) => vec![ChromeAction::SaveAndClose(tab)],
            Some(false) => vec![ChromeAction::DiscardAndClose(tab)],
            None => Vec::new(),
        }
    }
}

/// The folder picker behind Open Folder; the folder opens as a workspace.
#[derive(Default)]
pub struct FolderPickerPart {
    picker: Option<FolderPicker>,
}

impl Part for FolderPickerPart {
    fn id(&self) -> &'static str {
        "folder-picker"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn on_action(&mut self, action: Action, cx: &Cx) -> bool {
        if action != Action::OpenFolder {
            return false;
        }
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
        self.picker = Some(FolderPicker::new(&cx.model.next_cwd(), home));
        true
    }

    fn modal(&self, _cx: &Cx) -> bool {
        self.picker.is_some()
    }

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, _cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let Some(picker) = self.picker.as_mut() else { return Vec::new() };
        match picker.show(ui.ctx()) {
            Some(Outcome::Open(path)) => {
                self.picker = None;
                vec![ChromeAction::OpenWorkspace(path)]
            }
            Some(Outcome::Cancel) => {
                self.picker = None;
                Vec::new()
            }
            None => Vec::new(),
        }
    }
}

/// Save Workspace as Recipe: asks for the recipe's name (the workspace's,
/// not yet taken, to start with), then saves and toasts where it went.
#[derive(Default)]
pub struct SaveRecipePrompt {
    /// The name being typed; `None` while closed.
    name: Option<String>,
    /// The field has had its focus.
    focused: bool,
}

/// What the prompt asks for this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Prompted {
    Stay,
    Cancel,
    Save(String),
}

impl SaveRecipePrompt {
    /// Draws the prompt for `name`; `taken` says a recipe file of that name
    /// exists (saving replaces it).
    pub fn draw(ctx: &egui::Context, name: &mut String, focus: bool, taken: bool) -> Prompted {
        let blank = name.trim().is_empty();
        let outcome = Dialog::new("save-recipe", "Save Workspace as Recipe").enabled(!blank).show(ctx, |ui, theme| {
            field_label(ui, theme, "Name");
            let field = text_field(ui, name, "Recipe name");
            if focus {
                field.request_focus();
            }
            if taken {
                ui.add_space(Space::XS);
                ui.label(
                    Type::Caption.rich("A recipe with this name exists; saving replaces it.").color(theme.warning),
                );
            }
        });
        match outcome {
            DialogOutcome::Open => Prompted::Stay,
            DialogOutcome::Confirm => Prompted::Save(name.trim().to_string()),
            DialogOutcome::Cancel => Prompted::Cancel,
        }
    }
}

impl Part for SaveRecipePrompt {
    fn id(&self) -> &'static str {
        "save-recipe"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn on_action(&mut self, action: Action, cx: &Cx) -> bool {
        if action != Action::SaveAsRecipe {
            return false;
        }
        self.name = Some(super::nav::suggested_recipe_name(cx.model));
        self.focused = false;
        true
    }

    fn modal(&self, _cx: &Cx) -> bool {
        self.name.is_some()
    }

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, cx: &Cx, plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let Some(name) = self.name.as_mut() else { return Vec::new() };
        let taken = super::nav::recipe_taken(name);
        let focus = !std::mem::replace(&mut self.focused, true);
        match Self::draw(ui.ctx(), name, focus, taken) {
            Prompted::Stay => {}
            Prompted::Cancel => self.name = None,
            Prompted::Save(name) => {
                self.name = None;
                let text = match super::nav::save_recipe(cx.model, cx.core, &name) {
                    Ok(path) => format!("Saved recipe {path}"),
                    Err(error) => format!("Could not save the recipe: {error}"),
                };
                plugins.toast(&text);
            }
        }
        Vec::new()
    }
}

/// Asks the user to allow an agent's merge or discard (`Frontend::confirm`):
/// `Some(answer)` once given.
pub fn approval(ctx: &egui::Context, prompt: &str) -> Option<bool> {
    if crate::native_dialog::available() {
        let answer = crate::native_dialog::ask("An agent asks for approval", prompt, &["Allow", "Deny"], false);
        return Some(answer == Some(0));
    }
    let mut answer = None;
    let modal = egui::Modal::new(egui::Id::unique("task-approval")).show(ctx, |ui| {
        ui.set_max_width(440.0);
        ui.label(Type::Title.rich("An agent asks for approval"));
        ui.add_space(Space::XS);
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            ui.label(prompt);
        });
        ui.add_space(Space::MD);
        ui.horizontal(|ui| {
            if ui.add(Button::primary("Allow").size(ButtonSize::Lg)).clicked() {
                answer = Some(true);
            }
            if ui.add(Button::secondary("Deny").size(ButtonSize::Lg)).clicked() {
                answer = Some(false);
            }
        });
    });
    if answer.is_none() && modal.should_close() {
        answer = Some(false);
    }
    answer
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

#[cfg(test)]
mod tests {
    use super::{plural, Prompted, SaveRecipePrompt};
    use eframe::egui;
    use egui_kittest::Harness;

    /// Runs the Save as Recipe prompt on `name`, presses Enter, and returns
    /// every answer it gave.
    fn enter_on(name: &str) -> Vec<Prompted> {
        let mut harness = Harness::builder()
            .allow_missing_glyphs()
            .with_context_setup(|ctx| {
                crate::fonts::install_fallbacks(ctx);
            })
            .build_ui_state(
                |ui, (name, answers, frame): &mut (String, Vec<Prompted>, usize)| {
                    let answer = SaveRecipePrompt::draw(ui.ctx(), name, *frame == 0, false);
                    *frame += 1;
                    if answer != Prompted::Stay {
                        answers.push(answer);
                    }
                },
                (name.to_string(), Vec::new(), 0),
            );
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        harness.state().1.clone()
    }

    #[test]
    fn save_recipe_prompt_saves_on_enter_unless_blank() {
        assert_eq!(enter_on("  Build  "), vec![Prompted::Save("Build".into())]);
        assert_eq!(enter_on("   "), Vec::new());
    }

    #[test]
    #[ignore = "writes snapshots"]
    fn save_recipe_prompt_snapshots() {
        use super::super::snapshot::Shot;
        let model = super::super::snapshot::model();
        for (theme, tag) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
            for (taken, what) in [(false, "new"), (true, "taken")] {
                let shot = Shot {
                    name: &format!("save-recipe-{what}-{tag}"),
                    theme,
                    size: egui::vec2(520.0, 280.0),
                    pointer: None,
                };
                shot.render(&model, |ui, _cx| {
                    let mut name = String::from("boo");
                    SaveRecipePrompt::draw(ui.ctx(), &mut name, true, taken);
                });
            }
        }
    }

    #[test]
    fn plurals() {
        assert_eq!(plural(1, "tab"), "1 tab");
        assert_eq!(plural(3, "pane"), "3 panes");
    }
}
