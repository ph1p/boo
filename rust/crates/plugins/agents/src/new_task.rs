//! New Agent Task… (Swift's `promptForAgentTask`): a name, an optional first
//! message and the agent, then `new_agent_task` starts the agent in a pane
//! beside the terminal, in its folder. Branches and worktrees stay with the user.

use boo_core::agents::AgentKind;
use boo_plugin::egui;
use boo_plugin::serde_json::{json, Value};
use boo_plugin::style::{Icon, Select, Space, Type};
use boo_plugin::ui::{field_label, text_area, text_field, Dialog, Outcome};
use boo_plugin::{NativeFrame, NativeWindow, PluginContext, Window};

use crate::model::reply_error;

pub const TITLE: &str = "New Agent Task";
/// The title of the alert a failed start shows.
pub const ERROR_TITLE: &str = "Can't Start Agent Task";
/// The content width: room for the message on two lines.
const WIDTH: f32 = 380.0;
/// The window height it opens at; it then follows its content.
const OPEN_HEIGHT: f32 = 430.0;
/// The first message field's height, in lines.
const PROMPT_ROWS: usize = 3;
/// Shown under the fields when Start is pressed with nothing to start.
const NUDGE: &str = "Name the task or write a first message.";

/// What the dialog holds while open.
#[derive(Default)]
struct Form {
    /// The folder the agent starts in: the terminal's.
    folder: String,
    name: String,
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
    /// nothing to start it focuses the name and says what is missing, so
    /// Start stays the accented default instead of a greyed-out button.
    fn start_pressed(&mut self) -> bool {
        let ready = can_start(&self.name, &self.prompt);
        self.nudge = !ready;
        self.focus = !ready;
        ready
    }
}

pub struct NewTaskWindow {
    form: Form,
}

impl NewTaskWindow {
    pub fn new() -> Self {
        NewTaskWindow { form: Form::default() }
    }
}

impl Default for NewTaskWindow {
    fn default() -> Self {
        Self::new()
    }
}

/// The dialog's message for `folder`, `~` for the home folder.
pub fn message(folder: &str, home: Option<&str>) -> String {
    let folder = boo_core::agents::handoff::abbreviating_with_tilde(folder, home);
    format!("Starts the agent in a pane beside this terminal, in {folder}.")
}

/// The `new_agent_task` arguments. An empty name leaves naming to the app,
/// which takes the first words of the prompt.
pub fn task_args(folder: &str, name: &str, prompt: &str, kind: AgentKind) -> Value {
    json!({"cwd": folder, "name": name.trim(), "prompt": prompt, "agent": kind.ipc_name()})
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
        let terminal = cx.terminal;
        let folder =
            if terminal.local_cwd.is_empty() { terminal.workspace_folder.clone() } else { terminal.local_cwd.clone() };
        self.form = Form { folder, kind: Some(AgentKind::TASK_KINDS[0]), focus: true, ..Form::default() };
    }

    fn native(&self) -> Option<NativeWindow> {
        let width = Dialog::new("agents.new_task", TITLE).width(WIDTH).window_width();
        Some(NativeWindow { size: [width, OPEN_HEIGHT], min_size: [width, 160.0], resizable: false })
    }

    fn show_native(&mut self, ui: &mut egui::Ui, frame: NativeFrame, open: &mut bool, cx: &mut PluginContext) {
        let top = frame.title_bar;
        let form = &mut self.form;
        if let Some(error) = form.error.clone() {
            let outcome = Dialog::alert("agents.new_task.error", ERROR_TITLE)
                .icon(Icon::TriangleAlert)
                .message(&error)
                .width(WIDTH)
                .primary("OK")
                .cancel(None)
                .ask_in(ui, top);
            if outcome != Outcome::Open {
                *open = false;
            }
            return;
        }
        let message = message(&form.folder, std::env::var("HOME").ok().as_deref());
        let outcome = Dialog::new("agents.new_task", TITLE)
            .icon(Icon::Bot)
            .width(WIDTH)
            .message(&message)
            .primary("Start")
            .show_in(ui, top, |ui, theme| {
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
                let width = ui.available_width();
                ui.add(
                    Select::new("agents.new_task.kind", &mut form.kind)
                        .options(AgentKind::TASK_KINDS.map(|kind| (Some(kind), kind.display_name())))
                        .width(width),
                );
                if form.nudge && !can_start(&form.name, &form.prompt) {
                    ui.add_space(Space::SM);
                    ui.label(Type::Caption.rich(NUDGE).color(theme.warning));
                }
            });
        let close = match outcome {
            Outcome::Open => false,
            Outcome::Alternate | Outcome::Cancel => true,
            Outcome::Confirm if !form.start_pressed() => false,
            Outcome::Confirm => {
                let kind = form.kind.unwrap_or(AgentKind::TASK_KINDS[0]);
                let reply = cx.host.control("new_agent_task", task_args(&form.folder, &form.name, &form.prompt, kind));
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
    use boo_plugin::{RecordingHost, TerminalContext, Theme};

    #[test]
    fn message_names_the_folder() {
        assert_eq!(
            message("/Users/me/dev/boo", Some("/Users/me")),
            "Starts the agent in a pane beside this terminal, in ~/dev/boo."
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
    fn start_with_nothing_nudges_instead_of_starting() {
        let mut form = Form::default();
        assert!(!form.start_pressed());
        assert!(form.nudge && form.focus);
        form.prompt = "fix the login redirect".into();
        assert!(form.start_pressed());
        assert!(!form.nudge);
    }

    #[test]
    fn opening_reads_the_folder_from_the_terminal() {
        let mut window = NewTaskWindow::new();
        let terminal = TerminalContext::local("/Users/me/dev/boo/src");
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(crate::ID, &terminal, &theme, &mut host);
        window.opened(&mut cx);
        assert_eq!(window.form.folder, "/Users/me/dev/boo/src");
        assert_eq!(window.form.kind, Some(AgentKind::ClaudeCode));
        assert!(window.form.focus);
    }
}
