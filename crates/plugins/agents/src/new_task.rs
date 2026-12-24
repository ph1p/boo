//! New Agent Task…: a name, an optional first message and the agent, then
//! `new_agent_task` starts the agent in a pane beside the terminal, in its
//! folder. Branches and worktrees stay with the user.
//!
//! With a crew picked, the dialog asks for the crew's goal instead: Boo
//! starts the crew's lead in a new tab of the project, on the harness of its
//! agent file.

use std::path::{Path, PathBuf};

use boo_core::agents::catalog::{project_root, Catalog};
use boo_core::agents::AgentKind;
use boo_plugin::egui;
use boo_plugin::serde_json::{json, Value};
use boo_plugin::style::{Button, ButtonSize, Icon, Select, Space, Type};
use boo_plugin::ui::{field_label, text_area, text_field, Dialog, Outcome};
use boo_plugin::{NativeFrame, NativeWindow, PluginContext, Window};

use crate::model::reply_error;
use crate::state::Shared;

pub const TITLE: &str = "New Agent Task";
/// The title of the alert a failed start shows.
pub const ERROR_TITLE: &str = "Can't Start Agent Task";
/// The content width: room for the message on two lines.
const WIDTH: f32 = 380.0;
/// The window height it opens at; it then follows its content.
const OPEN_HEIGHT: f32 = 430.0;
/// The first message field's height, in lines.
const PROMPT_ROWS: usize = 3;
/// Room for the Edit… button beside the crew picker.
const EDIT_WIDTH: f32 = 72.0;
/// Shown under the fields when Start is pressed with nothing to start.
const NUDGE: &str = "Name the task or write a first message.";
/// Shown when Start is pressed for a crew without a goal.
const CREW_NUDGE: &str = "Write the crew's goal.";

/// What the dialog holds while open.
#[derive(Default)]
struct Form {
    /// The folder the agent starts in: the terminal's.
    folder: String,
    /// The project folder of `folder`: where crews are read and started.
    crew_folder: String,
    /// The crews `crew_folder` sees: name and file.
    crews: Vec<(String, PathBuf)>,
    /// `Shared.catalog_rev` when `crews` was read.
    rev: u64,
    /// The crew to start; None for a single agent.
    crew: Option<String>,
    name: String,
    /// The first message, or the crew's goal.
    prompt: String,
    kind: Option<AgentKind>,
    /// The start failed: shown instead of the form.
    error: Option<String>,
    focus: bool,
    /// Start was pressed with neither a name nor a message.
    nudge: bool,
}

impl Form {
    /// Start (or Return) was pressed: whether the task may start. With
    /// nothing to start it focuses the first field and says what is missing,
    /// so Start stays the accented default instead of a greyed-out button.
    fn start_pressed(&mut self) -> bool {
        let ready = self.ready();
        self.nudge = !ready;
        self.focus = !ready;
        ready
    }

    fn ready(&self) -> bool {
        match self.crew {
            Some(_) => !self.prompt.trim().is_empty(),
            None => can_start(&self.name, &self.prompt),
        }
    }

    /// The `new_agent_task` arguments for what the form holds.
    fn args(&self) -> Value {
        match &self.crew {
            Some(crew) => crew_args(&self.crew_folder, crew, &self.prompt),
            None => task_args(&self.folder, &self.name, &self.prompt, self.kind.unwrap_or(AgentKind::TASK_KINDS[0])),
        }
    }
}

pub struct NewTaskWindow {
    shared: Shared,
    form: Form,
}

impl NewTaskWindow {
    pub fn new(shared: Shared) -> Self {
        NewTaskWindow { shared, form: Form::default() }
    }
}

/// The dialog's message for `folder`, `~` for the home folder.
pub fn message(folder: &str, home: Option<&str>) -> String {
    let folder = boo_core::agents::handoff::abbreviating_with_tilde(folder, home);
    format!("Starts the agent in a pane beside this terminal, in {folder}.")
}

/// The crews `folder` sees, by name, with their files.
fn crews_in(folder: &str) -> Vec<(String, PathBuf)> {
    let crews = Catalog::load(Path::new(folder), crate::agent_edit::boo_dir().as_deref()).crews;
    crews.into_iter().map(|crew| (crew.name, crew.path)).collect()
}

/// The dialog's message with a crew picked.
pub fn crew_message(crew: &str, folder: &str, home: Option<&str>) -> String {
    let folder = boo_core::agents::handoff::abbreviating_with_tilde(folder, home);
    format!("Starts the lead of {crew} in a new tab, in {folder}. It plans the goal and hands out the work.")
}

/// The `new_agent_task` arguments. An empty name leaves naming to the app,
/// which takes the first words of the prompt.
pub fn task_args(folder: &str, name: &str, prompt: &str, kind: AgentKind) -> Value {
    json!({"cwd": folder, "name": name.trim(), "prompt": prompt, "agent": kind.ipc_name()})
}

/// The `new_agent_task` arguments that start `crew` on `goal`; the lead's
/// agent file picks the harness.
pub fn crew_args(folder: &str, crew: &str, goal: &str) -> Value {
    json!({"cwd": folder, "crew": crew, "prompt": goal.trim()})
}

/// Whether Start can run: a name or a first message.
pub fn can_start(name: &str, prompt: &str) -> bool {
    !name.trim().is_empty() || !prompt.trim().is_empty()
}

impl Window for NewTaskWindow {
    fn id(&self) -> &'static str {
        crate::NEW_TASK_WINDOW
    }

    fn title(&self) -> &'static str {
        TITLE
    }

    fn command_title(&self) -> Option<&'static str> {
        Some("Agents: New Agent Task\u{2026}")
    }

    fn menu(&self) -> Option<&'static str> {
        Some("File")
    }

    fn opened(&mut self, cx: &mut PluginContext) {
        let folder = crate::agent_edit::folder(cx);
        let crew_folder = project_root(&folder);
        let crews = crews_in(&crew_folder);
        self.form = Form {
            folder,
            crew_folder,
            crews,
            rev: self.shared.borrow().catalog_rev,
            kind: Some(AgentKind::TASK_KINDS[0]),
            focus: true,
            ..Form::default()
        };
    }

    fn native(&self) -> Option<NativeWindow> {
        let width = Dialog::new("agents.new_task", TITLE).width(WIDTH).window_width();
        Some(NativeWindow { size: [width, OPEN_HEIGHT], min_size: [width, 160.0], resizable: false })
    }

    fn show_native(&mut self, ui: &mut egui::Ui, frame: NativeFrame, open: &mut bool, cx: &mut PluginContext) {
        let top = frame.title_bar;
        let form = &mut self.form;
        let (focus, rev) = {
            let mut shared = self.shared.borrow_mut();
            (shared.crew_focus.take(), shared.catalog_rev)
        };
        // A crew was saved: read the crews again.
        if rev != form.rev {
            form.rev = rev;
            form.crews = crews_in(&form.crew_folder);
            form.crew = form.crew.take().filter(|crew| form.crews.iter().any(|(name, _)| name == crew));
        }
        // A crew row of the sidebar asks for its crew.
        if let Some(crew) = focus {
            form.crew = form.crews.iter().any(|(name, _)| *name == crew).then_some(crew);
            form.focus = true;
        }
        if let Some(error) = form.error.clone() {
            let outcome = Dialog::alert("agents.new_task.error", ERROR_TITLE)
                .icon(Icon::TriangleAlert)
                .message(&error)
                .width(WIDTH)
                .primary("OK")
                .cancel(None)
                .ask_in(ui, top);
            // Back to the form with what was typed, to fix it and try again.
            if outcome != Outcome::Open {
                form.error = None;
                form.focus = true;
            }
            return;
        }
        let home = crate::fetch::home();
        let message = match &form.crew {
            Some(crew) => crew_message(crew, &form.crew_folder, home.as_deref()),
            None => message(&form.folder, home.as_deref()),
        };
        let mut edit_crew = None;
        let outcome = Dialog::new("agents.new_task", TITLE)
            .icon(Icon::Bot)
            .width(WIDTH)
            .message(&message)
            .primary("Start")
            .show_in(ui, top, |ui, theme| {
                let width = ui.available_width();
                if !form.crews.is_empty() {
                    field_label(ui, theme, "Crew");
                    let options = std::iter::once((None, "None: one agent".to_string()))
                        .chain(form.crews.iter().map(|(crew, _)| (Some(crew.clone()), crew.clone())));
                    let path = form
                        .crew
                        .as_ref()
                        .and_then(|crew| form.crews.iter().find(|(name, _)| name == crew))
                        .map(|(_, path)| path.clone());
                    ui.horizontal(|ui| {
                        let edit = Button::secondary("Edit\u{2026}").size(ButtonSize::Md);
                        let select_width = if path.is_some() { width - EDIT_WIDTH } else { width };
                        ui.add(
                            Select::new("agents.new_task.crew", &mut form.crew).options(options).width(select_width),
                        );
                        if let Some(path) = path {
                            if ui.add(edit).clicked() {
                                edit_crew = Some(path);
                            }
                        }
                    });
                    ui.add_space(Space::LG);
                }
                if form.crew.is_some() {
                    field_label(ui, theme, "Goal");
                    let goal = text_area(ui, &mut form.prompt, "What the crew should get done", PROMPT_ROWS);
                    if form.focus {
                        goal.request_focus();
                        form.focus = false;
                    }
                } else {
                    field_label(ui, theme, "Task name");
                    let name = text_field(ui, &mut form.name, "e.g. fix login redirect");
                    if form.focus {
                        name.request_focus();
                        form.focus = false;
                    }
                    ui.add_space(Space::LG);
                    field_label(ui, theme, "First message (optional)");
                    text_area(ui, &mut form.prompt, "What the agent should do first", PROMPT_ROWS);
                    ui.add_space(Space::LG);
                    field_label(ui, theme, "Agent");
                    ui.add(
                        Select::new("agents.new_task.kind", &mut form.kind)
                            .options(AgentKind::TASK_KINDS.map(|kind| (Some(kind), kind.display_name())))
                            .width(width),
                    );
                }
                if form.nudge && !form.ready() {
                    ui.add_space(Space::SM);
                    let nudge = if form.crew.is_some() { CREW_NUDGE } else { NUDGE };
                    ui.label(Type::Caption.rich(nudge).color(theme.warning));
                }
            });
        if let Some(path) = edit_crew {
            self.shared.borrow_mut().crew_edit = Some(crate::crew_edit::Target::File(path));
            cx.host.open_window(crate::CREW_EDIT_WINDOW);
        }
        let close = match outcome {
            Outcome::Open => false,
            Outcome::Alternate | Outcome::Cancel => true,
            Outcome::Confirm if !form.start_pressed() => false,
            Outcome::Confirm => {
                let reply = cx.host.control("new_agent_task", form.args());
                match reply_error(&reply) {
                    Some(error) => {
                        form.error = Some(error);
                        false
                    }
                    None => true,
                }
            }
        };
        if close {
            *open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Agents;
    use boo_plugin::{RecordingHost, TerminalContext, Theme};

    #[test]
    fn message_names_the_folder() {
        assert_eq!(
            message("/Users/me/dev/boo", Some("/Users/me")),
            "Starts the agent in a pane beside this terminal, in ~/dev/boo."
        );
        assert_eq!(
            crew_message("app", "/Users/me/dev/boo", Some("/Users/me")),
            "Starts the lead of app in a new tab, in ~/dev/boo. It plans the goal and hands out the work."
        );
    }

    #[test]
    fn args_carry_the_agent_and_trimmed_name() {
        let args = task_args("/r", " fix login ", "go", AgentKind::Codex);
        assert_eq!(args, json!({"cwd": "/r", "name": "fix login", "prompt": "go", "agent": "codex"}));
        assert!(can_start("", "do it"));
        assert!(can_start("x", ""));
        assert!(!can_start(" ", "\n"));
    }

    #[test]
    fn a_crew_needs_a_goal_and_starts_in_the_project() {
        let mut form = Form {
            folder: "/r/src".into(),
            crew_folder: "/r".into(),
            crew: Some("app".into()),
            name: "ignored".into(),
            ..Form::default()
        };
        assert!(!form.start_pressed(), "a name is no goal");
        assert!(form.nudge);
        form.prompt = " add a filter ".into();
        assert!(form.start_pressed());
        assert_eq!(form.args(), json!({"cwd": "/r", "crew": "app", "prompt": "add a filter"}));
    }

    #[test]
    fn a_failed_start_goes_back_to_the_filled_form() {
        let mut window = NewTaskWindow::new(Agents::shared());
        window.form.prompt = "fix the login redirect".into();
        window.form.error = Some("no such folder".into());
        let terminal = TerminalContext::local("/r");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(crate::ID, &terminal, &theme, &mut host);
        let mut open = true;
        let ctx = boo_plugin::style::context();
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let input = egui::RawInput { events: vec![enter], ..Default::default() };
        ctx.run_ui(input, |ui| window.show_native(ui, NativeFrame::default(), &mut open, &mut cx))
            .textures_delta
            .clear();
        assert!(open, "the window stays");
        assert_eq!(window.form.error, None);
        assert_eq!(window.form.prompt, "fix the login redirect");
    }

    #[test]
    fn start_with_nothing_nudges_instead_of_starting() {
        let mut form = Form::default();
        assert!(!form.start_pressed());
        assert!(form.nudge && form.focus);
        form.prompt = "fix the login redirect".into();
        assert!(form.start_pressed());
        assert!(!form.nudge);
    }

    #[test]
    fn opening_reads_the_folder_and_its_crews() {
        let root = std::env::temp_dir().join(format!("boo-newtask-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".boo/crews")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join(".boo/crews/app.md"), "---\nlead: po\n---\n").unwrap();
        let mut window = NewTaskWindow::new(Agents::shared());
        let terminal = TerminalContext::local(root.join("src").to_str().unwrap());
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(crate::ID, &terminal, &theme, &mut host);
        window.opened(&mut cx);
        assert_eq!(window.form.folder, root.join("src").to_str().unwrap());
        assert_eq!(window.form.crew_folder, root.to_str().unwrap());
        assert!(window.form.crews.iter().any(|(name, _)| name == "app"), "{:?}", window.form.crews);
        assert_eq!(window.form.crew, None);
        assert_eq!(window.form.kind, Some(AgentKind::ClaudeCode));
        assert!(window.form.focus);
        std::fs::remove_dir_all(&root).ok();
    }
}
