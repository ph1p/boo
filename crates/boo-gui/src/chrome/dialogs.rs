//! Modal dialogs: close a workspace, discard an editor's changes, move a
//! workspace's last tab out, allow a clipboard read, paste text that could
//! run commands, and pick a folder.
//! Every one is the shared sheet ([`Dialog`]), so they read alike.

use std::path::PathBuf;

use boo_core::agents::State;
use boo_core::Id;
use boo_plugin::style::{Icon, Space, Type};
use boo_plugin::ui::{field_label, text_field, well, Dialog, Outcome as DialogOutcome};
use eframe::egui;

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
        let title = format!("Close workspace \u{201c}{}\u{201d}?", ws.name);
        let detail = close_detail(ws.panes, ws.tabs.len(), &running_in(cx, &ws.tabs));
        let outcome = Dialog::alert("close-workspace", &title)
            .icon(Icon::LayoutGrid)
            .message(&detail)
            .primary("Close")
            .destructive(true)
            .ask(ui.ctx());
        match outcome {
            DialogOutcome::Open => Vec::new(),
            DialogOutcome::Confirm => vec![ChromeAction::Close(id)],
            DialogOutcome::Alternate | DialogOutcome::Cancel => vec![ChromeAction::CancelClose],
        }
    }
}

/// The close confirmation's message: what closes with the workspace, and
/// which programs still run in it.
fn close_detail(panes: usize, tabs: usize, running: &[String]) -> String {
    let closes = format!("{} and {} close with it.", plural(panes, "pane"), plural(tabs, "tab"));
    if running.is_empty() {
        return closes;
    }
    let mut names = running.iter().take(RUNNING_NAMES).cloned().collect::<Vec<_>>().join(", ");
    if running.len() > RUNNING_NAMES {
        names.push_str(&format!(" and {} more", running.len() - RUNNING_NAMES));
    }
    format!("{closes}\n\nStill running: {names}.")
}

/// How many running programs the close confirmation names.
const RUNNING_NAMES: usize = 4;

/// The agents at work and the commands still running in `tabs`. Commands are
/// known only in shells with shell integration.
fn running_in(cx: &Cx, tabs: &[Id]) -> Vec<String> {
    let agents = || cx.model.agents.iter().filter(|agent| tabs.contains(&agent.tab));
    let working = agents().filter(|agent| matches!(agent.state, State::Working | State::NeedsInput));
    let mut names: Vec<String> = working.map(|agent| agent.name.clone()).collect();
    cx.core.handler().with_state(|state| {
        // An agent's tab is named by its agent, at work or not.
        for tab in tabs.iter().filter(|tab| !agents().any(|agent| agent.tab == **tab)) {
            let Some(at) = state.locate_tab(*tab) else { continue };
            let Some(pane) = state.windows[at.window].workspaces[at.workspace].panes().get(&at.pane) else { continue };
            let tab = &pane.tabs()[at.tab_index].state;
            if tab.is_command_running && !tab.foreground_process.is_empty() {
                names.push(tab.foreground_process.clone());
            }
        }
    });
    names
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
        let title = format!("Move last tab out of \u{201c}{name}\u{201d}?");
        let outcome = Dialog::alert("move-last-tab", &title)
            .icon(Icon::ArrowUpRight)
            .message("This is the only tab in that workspace, so the workspace closes. The tab and its program keep running.")
            .primary("Move & Close Workspace")
            .ask(ui.ctx());
        match outcome {
            DialogOutcome::Open => Vec::new(),
            DialogOutcome::Confirm => vec![ChromeAction::Tab(op)],
            DialogOutcome::Alternate | DialogOutcome::Cancel => vec![ChromeAction::CancelTabMove],
        }
    }
}

/// Asks before a program reads the clipboard (OSC 52), showing what it
/// would get, as Ghostty does. Allow hands it the text; Deny (and Escape)
/// answers with an empty clipboard.
#[derive(Clone, Copy, Debug, Default)]
pub struct ConfirmClipboardRead;

impl Part for ConfirmClipboardRead {
    fn id(&self) -> &'static str {
        "confirm-clipboard-read"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn modal(&self, cx: &Cx) -> bool {
        cx.model.clipboard_read.is_some()
    }

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let Some((tab, text)) = cx.model.clipboard_read.as_ref() else { return Vec::new() };
        let preview = clipboard_preview(text.as_deref());
        let outcome = Dialog::alert("clipboard-read", "Allow clipboard access?")
            .icon(Icon::Clipboard)
            .message("A program in this terminal wants to read the clipboard. It would get:")
            .primary("Allow")
            .cancel(Some("Deny"))
            .show(ui.ctx(), |ui, theme| {
                well(ui, theme, |ui| {
                    let filled = text.as_deref().is_some_and(|text| !text.is_empty());
                    let color = if filled { theme.text } else { theme.muted };
                    ui.add(egui::Label::new(Type::MonoBody.rich(preview).color(color)).wrap());
                });
            });
        match outcome {
            DialogOutcome::Open => Vec::new(),
            DialogOutcome::Confirm => vec![ChromeAction::AnswerClipboardRead(*tab, true)],
            DialogOutcome::Alternate | DialogOutcome::Cancel => vec![ChromeAction::AnswerClipboardRead(*tab, false)],
        }
    }
}

/// Asks before a paste whose line breaks the program would take as Return,
/// so no command runs unread.
#[derive(Clone, Copy, Debug, Default)]
pub struct ConfirmPaste;

impl Part for ConfirmPaste {
    fn id(&self) -> &'static str {
        "confirm-paste"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn modal(&self, cx: &Cx) -> bool {
        cx.model.confirm_paste.is_some()
    }

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let Some((_, text)) = cx.model.confirm_paste.as_ref() else { return Vec::new() };
        answer(ask_paste(ui.ctx(), text, false)).map(ChromeAction::AnswerPaste).into_iter().collect()
    }
}

/// A yes or no dialog's answer; `None` while it is open.
pub(crate) fn answer(outcome: DialogOutcome) -> Option<bool> {
    match outcome {
        DialogOutcome::Open => None,
        DialogOutcome::Confirm => Some(true),
        DialogOutcome::Alternate | DialogOutcome::Cancel => Some(false),
    }
}

/// The paste question, showing `text`. `in_window`: a sheet inside the
/// window that asks, for one that floats above other windows.
pub(crate) fn ask_paste(ctx: &egui::Context, text: &str, in_window: bool) -> DialogOutcome {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    Dialog::alert("confirm-paste", "Paste text with line breaks?")
        .icon(Icon::Clipboard)
        .message(&paste_detail(text.lines().count()))
        .primary("Paste")
        .in_window(in_window)
        .show(ctx, |ui, theme| {
            well(ui, theme, |ui| {
                let preview = clipboard_preview(Some(&text));
                ui.add(egui::Label::new(Type::MonoBody.rich(preview).color(theme.text)).wrap());
            });
        })
}

fn paste_detail(lines: usize) -> String {
    let what = if lines == 1 { "The line".to_string() } else { format!("Each of the {lines} lines") };
    format!("{what} can run as a command as soon as it lands: this program reads a line break as Return.")
}

/// Asks before Boo installs Boo Server on an SSH host that lacks it, saying
/// what goes where and how to remove it. Cancel leaves the host waiting;
/// the Hosts panel can still install it.
#[derive(Clone, Copy, Debug, Default)]
pub struct ConfirmRemoteInstall;

impl Part for ConfirmRemoteInstall {
    fn id(&self) -> &'static str {
        "confirm-remote-install"
    }

    fn slot(&self, _cx: &Cx) -> Slot {
        Slot::Overlay
    }

    fn modal(&self, cx: &Cx) -> bool {
        cx.model.remote_install.is_some()
    }

    fn show(&mut self, ui: &mut egui::Ui, _rect: egui::Rect, cx: &Cx, _plugins: &mut PluginHost) -> Vec<ChromeAction> {
        let Some(host) = cx.model.remote_install.as_ref() else { return Vec::new() };
        let title = format!("Install Boo Server on \u{201c}{host}\u{201d}?");
        let outcome = Dialog::alert("remote-install", &title)
            .icon(Icon::Server)
            .message(&remote_install_detail(host))
            .primary("Install")
            .cancel(Some("Cancel"))
            .ask(ui.ctx());
        match outcome {
            DialogOutcome::Open => Vec::new(),
            DialogOutcome::Confirm => vec![ChromeAction::AnswerRemoteInstall(host.clone(), true)],
            DialogOutcome::Alternate | DialogOutcome::Cancel => {
                vec![ChromeAction::AnswerRemoteInstall(host.clone(), false)]
            }
        }
    }
}

/// The install question's message: what Boo copies, where, and how to remove it.
fn remote_install_detail(host: &str) -> String {
    format!(
        "Remote tabs need Boo Server on the host: a small program that keeps their shells \
         running while Boo is closed or the network drops. Boo copies it over ssh to \
         ~/.local/bin/boo-server; nothing else on {host} changes.\n\n\
         To remove it, choose Uninstall Boo Server in the Hosts panel, or run \
         “boo remote uninstall {host}” in a Boo terminal."
    )
}

/// The lines of the clipboard the read dialog shows: at most
/// [`PREVIEW_LINES`] lines of [`PREVIEW_CHARS`] characters, an ellipsis
/// where it cuts and the number of lines left out.
fn clipboard_preview(text: Option<&str>) -> String {
    let Some(text) = text.filter(|text| !text.is_empty()) else { return "The clipboard is empty.".into() };
    let mut lines: Vec<String> = text
        .lines()
        .take(PREVIEW_LINES)
        .map(|line| match line.char_indices().nth(PREVIEW_CHARS) {
            Some((end, _)) => format!("{}\u{2026}", &line[..end]),
            None => line.to_string(),
        })
        .collect();
    let more = text.lines().count().saturating_sub(PREVIEW_LINES);
    if more > 0 {
        lines.push(format!("\u{2026} {}", plural(more, "more line")));
    }
    lines.join("\n")
}

/// How many lines of the clipboard the read dialog shows.
const PREVIEW_LINES: usize = 8;
/// How many characters of a line the read dialog shows.
const PREVIEW_CHARS: usize = 120;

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
        let title = format!("Save changes to \u{201c}{name}\u{201d}?");
        let outcome = Dialog::alert("discard-edits", &title)
            .icon(Icon::FileText)
            .message("Your changes are lost if you do not save them.")
            .primary("Save")
            .alternate("Don\u{2019}t Save")
            .ask(ui.ctx());
        match outcome {
            DialogOutcome::Open => Vec::new(),
            DialogOutcome::Confirm => vec![ChromeAction::SaveAndClose(tab)],
            DialogOutcome::Alternate => vec![ChromeAction::DiscardAndClose(tab)],
            DialogOutcome::Cancel => vec![ChromeAction::CancelDiscard],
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
        let outcome = Dialog::new("save-recipe", "Save Workspace as Recipe")
            .icon(Icon::ScrollText)
            .enabled(!blank)
            .show(ctx, |ui, theme| {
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
            DialogOutcome::Alternate | DialogOutcome::Cancel => Prompted::Cancel,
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
                let (text, kind) = match super::nav::save_recipe(cx.model, cx.core, &name) {
                    Ok(path) => (format!("Saved recipe {path}"), boo_plugin::ToastKind::Success),
                    Err(error) => (format!("Could not save the recipe: {error}"), boo_plugin::ToastKind::Error),
                };
                plugins.toast_kind(&text, kind);
            }
        }
        Vec::new()
    }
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
    use super::{
        clipboard_preview, close_detail, paste_detail, plural, remote_install_detail, Prompted, SaveRecipePrompt,
    };
    use boo_plugin::ui::{Dialog, Outcome as DialogOutcome};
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

    /// Runs a destructive alert, presses `key` with `modifiers`, and returns
    /// every outcome it gave.
    fn alert_after(key: egui::Key, modifiers: egui::Modifiers) -> Vec<DialogOutcome> {
        let mut harness = Harness::builder()
            .allow_missing_glyphs()
            .with_context_setup(|ctx| {
                crate::fonts::install_fallbacks(ctx);
            })
            .build_ui_state(
                |ui, answers: &mut Vec<DialogOutcome>| {
                    let outcome = Dialog::alert("test-alert", "Close workspace?")
                        .message("2 panes and 3 tabs close with it.")
                        .primary("Close")
                        .destructive(true)
                        .ask(ui.ctx());
                    if outcome != DialogOutcome::Open {
                        answers.push(outcome);
                    }
                },
                Vec::new(),
            );
        harness.run();
        harness.key_press_modifiers(modifiers, key);
        harness.run();
        harness.state().clone()
    }

    #[test]
    fn alerts_confirm_on_return_and_cancel_on_escape() {
        let none = egui::Modifiers::NONE;
        assert_eq!(alert_after(egui::Key::Enter, none), vec![DialogOutcome::Confirm]);
        assert_eq!(alert_after(egui::Key::Escape, none), vec![DialogOutcome::Cancel]);
        assert_eq!(alert_after(egui::Key::Enter, egui::Modifiers::SHIFT), Vec::new());
    }

    #[test]
    fn clipboard_preview_cuts_long_text() {
        assert_eq!(clipboard_preview(None), "The clipboard is empty.");
        assert_eq!(clipboard_preview(Some("")), "The clipboard is empty.");
        assert_eq!(clipboard_preview(Some("secret\ntoken")), "secret\ntoken");
        let long = "x".repeat(130);
        assert_eq!(clipboard_preview(Some(&long)), format!("{}\u{2026}", "x".repeat(120)));
        let many = (1..=10).map(|n| n.to_string()).collect::<Vec<_>>().join("\n");
        assert_eq!(clipboard_preview(Some(&many)), "1\n2\n3\n4\n5\n6\n7\n8\n\u{2026} 2 more lines");
    }

    #[test]
    fn the_paste_question_counts_the_lines() {
        assert!(paste_detail(1).starts_with("The line can run"));
        assert!(paste_detail(3).starts_with("Each of the 3 lines can run"));
    }

    #[test]
    fn the_install_question_says_where_and_how_to_remove() {
        let detail = remote_install_detail("web");
        assert!(detail.contains("~/.local/bin/boo-server"));
        assert!(detail.contains("Uninstall Boo Server"));
        assert!(detail.contains("boo remote uninstall web"));
    }

    #[test]
    fn close_detail_counts_what_closes() {
        assert_eq!(close_detail(1, 3, &[]), "1 pane and 3 tabs close with it.");
    }

    #[test]
    fn close_detail_names_what_still_runs() {
        let running = |count: usize| (1..=count).map(|n| format!("p{n}")).collect::<Vec<_>>();
        assert!(close_detail(1, 1, &running(2)).ends_with("\n\nStill running: p1, p2."));
        assert!(close_detail(1, 1, &running(6)).ends_with("Still running: p1, p2, p3, p4 and 2 more."));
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

    /// Pictures of the confirmations: the `BOO_SNAPSHOT_DIR` run of
    /// [`super::super::snapshot`].
    #[test]
    #[ignore = "renders with wgpu; run with --ignored"]
    fn dialog_snapshots() {
        use super::super::snapshot::{self, Shot};
        use super::super::Part;
        use crate::workspaces::{AgentRow, WorkspaceInfo};
        let blank = || {
            let mut model = snapshot::model();
            model.confirm_close = None;
            model
        };
        let mut close = blank();
        let ws = WorkspaceInfo::of(&crate::actions::new_workspace("/tmp"), None);
        close.confirm_close = Some(ws.id);
        close.agents = vec![AgentRow {
            tab: ws.tabs[0],
            handle: "t1".into(),
            name: "fix login redirect".into(),
            state: boo_core::agents::State::Working,
            attention: false,
            detail: String::new(),
        }]
        .into();
        close.workspaces = vec![ws];
        let mut clipboard = blank();
        let text = (1..=12).map(|n| format!("line {n} of the clipboard")).collect::<Vec<_>>().join("\n");
        clipboard.clipboard_read = Some((boo_core::Id::new(), Some(text)));
        let mut paste = blank();
        paste.confirm_paste = Some((boo_core::Id::new(), "cd /srv/app\ngit pull\nmake install\n".into()));
        let mut install = blank();
        install.remote_install = Some("web".into());
        let mut parts: [(&str, _, Box<dyn Part>); 4] = [
            ("close", close, Box::new(super::ConfirmClose)),
            ("clipboard", clipboard, Box::new(super::ConfirmClipboardRead)),
            ("paste", paste, Box::new(super::ConfirmPaste)),
            ("remote-install", install, Box::new(super::ConfirmRemoteInstall)),
        ];
        let mut plugins = crate::plugin_host::PluginHost::new(boo_plugin::Registry::new());
        for (name, model, part) in &mut parts {
            for (theme, suffix) in [("Boo Dark", "dark"), ("Boo Light", "light")] {
                let name = format!("dialog-{name}-{suffix}");
                let shot = Shot { name: &name, theme, size: egui::vec2(560.0, 460.0), pointer: None };
                shot.render(model, |ui, cx| {
                    let rect = ui.max_rect();
                    let _ = part.show(ui, rect, cx, &mut plugins);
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
