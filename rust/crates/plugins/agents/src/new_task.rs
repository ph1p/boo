//! New Agent Task… (Swift's `promptForAgentTask`): a name, an optional first
//! message and the agent, then `new_agent_task` makes the branch, the
//! worktree and the workspace the agent starts in.

use boo_core::agents::AgentKind;
use boo_plugin::egui::{self, Key};
use boo_plugin::serde_json::{json, Value};
use boo_plugin::style::{Button, ButtonSize, Select, Size, Space, Type};
use boo_plugin::{PluginContext, Window};

use crate::model::reply_error;

pub const TITLE: &str = "New Agent Task";
/// The title of the alert a failed start shows.
pub const ERROR_TITLE: &str = "Can't Start Agent Task";
const WIDTH: f32 = 320.0;

/// What the dialog holds while open.
#[derive(Default)]
struct Form {
    /// The main checkout the task branches from; `None`: not in a repo.
    repo: Option<String>,
    /// The folder that is not a repository, for the error.
    folder: String,
    name: String,
    prompt: String,
    kind: Option<AgentKind>,
    /// The start failed: shown instead of the form.
    error: Option<String>,
    focus: bool,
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

/// The dialog's message for `repo`.
pub fn message(repo: &str) -> String {
    let name = repo.trim_end_matches('/').rsplit('/').next().unwrap_or(repo);
    format!("Creates a branch and worktree of {name} and starts the agent in a new workspace.")
}

/// The error when `folder` is no repository, `~` for the home folder.
pub fn not_a_repo(folder: &str, home: Option<&str>) -> String {
    format!("{} is not a git repository.", boo_core::agents::handoff::abbreviating_with_tilde(folder, home))
}

/// The `new_agent_task` arguments. An empty name leaves naming to the app,
/// which takes the first words of the prompt.
pub fn task_args(repo: &str, name: &str, prompt: &str, kind: AgentKind) -> Value {
    json!({"repo": repo, "name": name.trim(), "prompt": prompt, "agent": kind.ipc_name()})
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
        self.form = Form {
            repo: terminal.git_root.clone(),
            folder,
            kind: Some(AgentKind::TASK_KINDS[0]),
            focus: true,
            ..Form::default()
        };
    }

    fn show(&mut self, ctx: &egui::Context, open: &mut bool, cx: &mut PluginContext) {
        let form = &mut self.form;
        let mut start = false;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("agents.new_task")).show(ctx, |ui| {
            ui.set_width(WIDTH);
            let failure = match (&form.repo, &form.error) {
                (_, Some(error)) => Some(error.clone()),
                (None, None) => Some(not_a_repo(&form.folder, std::env::var("HOME").ok().as_deref())),
                _ => None,
            };
            if let Some(error) = failure {
                ui.label(Type::Title.rich(ERROR_TITLE));
                ui.add_space(Space::SM);
                ui.label(Type::Body.rich(error));
                ui.add_space(Space::LG);
                let ok = ui.add(Button::primary("OK").size(ButtonSize::Lg));
                if ok.clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                    close = true;
                }
                return;
            }
            let repo = form.repo.clone().unwrap_or_default();
            ui.label(Type::Title.rich(TITLE));
            ui.add_space(Space::SM);
            ui.label(Type::Body.rich(message(&repo)));
            ui.add_space(Space::MD);
            let name = ui.add(
                egui::TextEdit::singleline(&mut form.name)
                    .hint_text("Task name, e.g. fix login redirect")
                    .desired_width(f32::INFINITY)
                    .min_size(egui::vec2(0.0, Size::CONTROL)),
            );
            if form.focus {
                name.request_focus();
                form.focus = false;
            }
            ui.add_space(Space::SM);
            ui.add(
                egui::TextEdit::singleline(&mut form.prompt)
                    .hint_text("First message to the agent (optional)")
                    .desired_width(f32::INFINITY)
                    .min_size(egui::vec2(0.0, Size::CONTROL)),
            );
            ui.add_space(Space::SM);
            ui.add(
                Select::new("agents.new_task.kind", &mut form.kind)
                    .options(AgentKind::TASK_KINDS.map(|kind| (Some(kind), kind.display_name())))
                    .width(WIDTH),
            );
            ui.add_space(Space::LG);
            ui.horizontal(|ui| {
                let ready = can_start(&form.name, &form.prompt);
                let go = ui.add(Button::primary("Start").size(ButtonSize::Lg).enabled(ready));
                if go.clicked() || (ready && ui.input(|i| i.key_pressed(Key::Enter))) {
                    start = true;
                }
                if ui.add(Button::secondary("Cancel").size(ButtonSize::Lg)).clicked() {
                    close = true;
                }
            });
        });
        if modal.should_close() || ctx.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        if start {
            let repo = form.repo.clone().unwrap_or_default();
            let kind = form.kind.unwrap_or(AgentKind::TASK_KINDS[0]);
            let reply = cx.host.control("new_agent_task", task_args(&repo, &form.name, &form.prompt, kind));
            match reply_error(&reply) {
                Some(error) => form.error = Some(error),
                None => close = true,
            }
        }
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
    fn message_names_the_repo_folder() {
        assert_eq!(
            message("/Users/me/dev/boo/"),
            "Creates a branch and worktree of boo and starts the agent in a new workspace."
        );
        assert_eq!(not_a_repo("/Users/me/tmp", Some("/Users/me")), "~/tmp is not a git repository.");
    }

    #[test]
    fn args_carry_the_agent_and_trimmed_name() {
        let args = task_args("/r", " fix login ", "go", AgentKind::Codex);
        assert_eq!(args, json!({"repo": "/r", "name": "fix login", "prompt": "go", "agent": "codex"}));
        assert!(can_start("", "do it"));
        assert!(can_start("x", ""));
        assert!(!can_start(" ", "\n"));
    }

    #[test]
    fn opening_reads_the_repo_from_the_terminal() {
        let mut window = NewTaskWindow::new();
        let mut terminal = TerminalContext::local("/Users/me/dev/boo/src");
        terminal.git_root = Some("/Users/me/dev/boo".into());
        let theme = Theme::default();
        let mut host = RecordingHost::new();
        let mut cx = PluginContext::new(crate::ID, &terminal, &theme, &mut host);
        window.opened(&mut cx);
        assert_eq!(window.form.repo.as_deref(), Some("/Users/me/dev/boo"));
        assert_eq!(window.form.kind, Some(AgentKind::ClaudeCode));
        assert!(window.form.focus);
    }
}
