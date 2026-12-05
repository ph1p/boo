//! The coding agents Boo knows (`AgentKind`) and the run states the agent
//! center shows.

/// A coding agent Boo knows. The raw value is persisted (sessions, settings):
/// never rename one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AgentKind {
    ClaudeCode,
    Codex,
    OpenCode,
    Copilot,
    Pi,
    Hermes,
    /// An unknown AI process: no adapter.
    Custom,
}

impl AgentKind {
    pub const ALL: [AgentKind; 7] = [
        AgentKind::ClaudeCode,
        AgentKind::Codex,
        AgentKind::OpenCode,
        AgentKind::Copilot,
        AgentKind::Pi,
        AgentKind::Hermes,
        AgentKind::Custom,
    ];

    /// The agents a task or helper can start, in picker order.
    pub const TASK_KINDS: [AgentKind; 6] = [
        AgentKind::ClaudeCode,
        AgentKind::Codex,
        AgentKind::OpenCode,
        AgentKind::Copilot,
        AgentKind::Pi,
        AgentKind::Hermes,
    ];

    /// The order argv and terminal titles are matched in: specific names
    /// first, since `hermes -m anthropic/claude-...` also contains "claude".
    pub const DETECTION_ORDER: [AgentKind; 6] = [
        AgentKind::Hermes,
        AgentKind::Pi,
        AgentKind::Copilot,
        AgentKind::Codex,
        AgentKind::OpenCode,
        AgentKind::ClaudeCode,
    ];

    /// The env var Hermes' Boo plugin reads its first prompt from.
    pub const FIRST_PROMPT_ENV_KEY: &'static str = "_BOO_FIRST_PROMPT";

    /// The persisted raw value.
    pub fn raw_value(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "claude-code",
            AgentKind::Codex => "codex",
            AgentKind::OpenCode => "opencode",
            AgentKind::Copilot => "copilot",
            AgentKind::Pi => "pi",
            AgentKind::Hermes => "hermes",
            AgentKind::Custom => "custom",
        }
    }

    pub fn from_raw_value(raw: &str) -> Option<AgentKind> {
        Self::ALL.into_iter().find(|kind| kind.raw_value() == raw)
    }

    pub fn display_name(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::OpenCode => "OpenCode",
            AgentKind::Copilot => "GitHub Copilot",
            AgentKind::Pi => "pi",
            AgentKind::Hermes => "Hermes",
            AgentKind::Custom => "AI Agent",
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "Claude",
            AgentKind::Copilot => "Copilot",
            AgentKind::Custom => "Agent",
            other => other.display_name(),
        }
    }

    /// The command that starts the agent; None for `Custom`.
    pub fn binary(self) -> Option<&'static str> {
        match self {
            AgentKind::ClaudeCode => Some("claude"),
            AgentKind::Codex => Some("codex"),
            AgentKind::OpenCode => Some("opencode"),
            AgentKind::Copilot => Some("copilot"),
            AgentKind::Pi => Some("pi"),
            AgentKind::Hermes => Some("hermes"),
            AgentKind::Custom => None,
        }
    }

    /// `agent_kind` metadata values and process names that mean this agent.
    pub fn aliases(self) -> &'static [&'static str] {
        match self {
            AgentKind::ClaudeCode => &["claude", "claude-code", "claudecode"],
            AgentKind::Codex => &["codex"],
            AgentKind::OpenCode => &["opencode", "open-code", "open_code"],
            AgentKind::Copilot => &["copilot", "github-copilot", "copilot-cli", "github"],
            AgentKind::Pi => &["pi"],
            AgentKind::Hermes => &["hermes"],
            AgentKind::Custom => &[],
        }
    }

    /// The name the socket, `boo run --agent` and inbox rows use ("claude"
    /// for Claude Code).
    pub fn ipc_name(self) -> &'static str {
        self.binary().unwrap_or(self.raw_value())
    }

    /// The task kind with this ipc name.
    pub fn from_ipc_name(name: &str) -> Option<AgentKind> {
        Self::TASK_KINDS.into_iter().find(|kind| kind.ipc_name() == name)
    }

    /// "claude, codex, opencode, ..." for help texts and errors.
    pub fn ipc_name_list() -> String {
        Self::TASK_KINDS.map(AgentKind::ipc_name).join(", ")
    }

    /// "claude, codex, ... or hermes": the commands that start each agent.
    pub fn binary_list() -> String {
        let binaries: Vec<&str> = Self::TASK_KINDS.iter().filter_map(|kind| kind.binary()).collect();
        let (last, rest) = binaries.split_last().map(|(last, rest)| (*last, rest)).unwrap_or(("", &[]));
        format!("{} or {}", rest.join(", "), last)
    }

    /// The agent from `agent_kind` metadata, else from the process name.
    pub fn infer(process_name: &str, agent_kind: Option<&str>) -> Option<AgentKind> {
        if let Some(raw) = agent_kind.map(str::to_lowercase) {
            if let Some(kind) = Self::TASK_KINDS.into_iter().find(|kind| kind.aliases().contains(&raw.as_str())) {
                return Some(kind);
            }
        }
        let name = process_name.to_lowercase();
        Self::TASK_KINDS.into_iter().find(|kind| kind.binary() == Some(name.as_str()))
    }
}

/// What an agent in the agent center does right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentRunState {
    Running,
    Idle,
    NeedsInput,
    Unknown,
}

impl AgentRunState {
    pub fn raw_value(self) -> &'static str {
        match self {
            AgentRunState::Running => "running",
            AgentRunState::Idle => "idle",
            AgentRunState::NeedsInput => "needs-input",
            AgentRunState::Unknown => "unknown",
        }
    }

    pub fn from_raw_value(raw: &str) -> Option<AgentRunState> {
        [AgentRunState::Running, AgentRunState::Idle, AgentRunState::NeedsInput, AgentRunState::Unknown]
            .into_iter()
            .find(|state| state.raw_value() == raw)
    }

    pub fn display_name(self) -> &'static str {
        match self {
            AgentRunState::NeedsInput => "needs input",
            other => other.raw_value(),
        }
    }
}

/// How the shell a launch line is typed into quotes, chains commands and sets
/// variables. Boo types launch lines into the tab's shell, so they must be in
/// its language: POSIX on Unix, cmd.exe or PowerShell on Windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShellSyntax {
    #[default]
    Posix,
    PowerShell,
    /// cmd.exe. `%NAME%` still expands inside quotes: cmd has no way to stop it.
    Cmd,
}

impl ShellSyntax {
    /// The syntax of a shell program, by its file name: `cmd`, `powershell`
    /// and `pwsh` (with or without `.exe`), else POSIX.
    pub fn of_program(program: &str) -> Self {
        let name = program.rsplit(['/', '\\']).next().unwrap_or(program).to_ascii_lowercase();
        match name.strip_suffix(".exe").unwrap_or(&name) {
            "cmd" => ShellSyntax::Cmd,
            "powershell" | "pwsh" => ShellSyntax::PowerShell,
            _ => ShellSyntax::Posix,
        }
    }

    /// `text` as one argument, taken literally.
    pub fn quote(self, text: &str) -> String {
        match self {
            ShellSyntax::Posix => format!("'{}'", text.replace('\'', "'\\''")),
            ShellSyntax::PowerShell => format!("'{}'", text.replace('\'', "''")),
            // `""` is a literal quote to Windows programs and keeps cmd's quote
            // state balanced, so `&` and `|` stay inside. A line break would end
            // the typed line early.
            ShellSyntax::Cmd => {
                let flat = text.replace("\r\n", " ").replace(['\n', '\r'], " ");
                format!("\"{}\"", flat.replace('"', "\"\""))
            }
        }
    }

    /// Runs `second` after `first`, whether or not `first` failed.
    pub fn then(self, first: &str, second: &str) -> String {
        match self {
            ShellSyntax::Cmd => format!("{first} & {second}"),
            _ => format!("{first}; {second}"),
        }
    }

    /// Sets the environment variable `key` for the commands after it.
    pub fn set_env(self, key: &str, value: &str) -> String {
        match self {
            ShellSyntax::Posix => format!("export {key}={}", self.quote(value)),
            ShellSyntax::PowerShell => format!("$env:{key}={}", self.quote(value)),
            ShellSyntax::Cmd => format!("set \"{key}={}\"", value.replace('"', "")),
        }
    }
}

/// `setup; command` when the Agents setting "Setup command" is set: it runs
/// in a new task's worktree before the agent, in the same terminal. `;`, not
/// `&&`: a failed install still starts the agent, which can fix it.
pub fn with_task_setup(command: &str, setup: &str, syntax: ShellSyntax) -> String {
    let setup = setup.trim();
    if setup.is_empty() {
        command.to_string()
    } else {
        syntax.then(setup, command)
    }
}

impl AgentKind {
    /// The shell command that reopens the session `session_id` in this agent,
    /// for a tab restored after a quit or reboot. None where the agent has no
    /// resume flag Boo is sure of (pi, hermes, custom) or the id holds anything
    /// but letters, digits and `-_.:` (it is typed into a shell).
    pub fn resume_command(self, session_id: &str) -> Option<String> {
        let id = session_id.trim();
        let safe = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c));
        if !safe {
            return None;
        }
        match self {
            AgentKind::ClaudeCode => Some(format!("claude --resume {id}")),
            AgentKind::Codex => Some(format!("codex resume {id}")),
            AgentKind::OpenCode => Some(format!("opencode --session {id}")),
            AgentKind::Copilot => Some(format!("copilot --resume {id}")),
            AgentKind::Pi | AgentKind::Hermes | AgentKind::Custom => None,
        }
    }

    /// The shell command that starts this agent with `prompt` as its first
    /// message (Swift's `agentLaunch`). The prompt is quoted inline: a
    /// terminal here takes a command, not an environment. `Custom` starts
    /// Claude Code.
    pub fn start_command(self, model: Option<&str>, prompt: &str, syntax: ShellSyntax) -> String {
        let kind = if self == AgentKind::Custom { AgentKind::ClaudeCode } else { self };
        let model = model.map(str::trim).filter(|model| !model.is_empty());
        let model_flag = model.map(|model| format!(" --model {}", syntax.quote(model))).unwrap_or_default();
        let base = match kind {
            AgentKind::Hermes => format!("hermes chat{model_flag}"),
            other => format!("{}{model_flag}", other.binary().unwrap_or("claude")),
        };
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return base;
        }
        let quoted = syntax.quote(prompt);
        match kind {
            AgentKind::Copilot => format!("{base} -i {quoted}"),
            AgentKind::OpenCode => format!("{base} --prompt {quoted}"),
            AgentKind::Hermes if syntax == ShellSyntax::Posix => {
                format!("{}={quoted} {base}", Self::FIRST_PROMPT_ENV_KEY)
            }
            AgentKind::Hermes => syntax.then(&syntax.set_env(Self::FIRST_PROMPT_ENV_KEY, prompt), &base),
            _ => format!("{base} {quoted}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_lookups() {
        assert_eq!(AgentKind::ipc_name_list(), "claude, codex, opencode, copilot, pi, hermes");
        assert_eq!(AgentKind::binary_list(), "claude, codex, opencode, copilot, pi or hermes");
        assert_eq!(AgentKind::from_ipc_name("claude"), Some(AgentKind::ClaudeCode));
        assert_eq!(AgentKind::from_ipc_name("custom"), None);
        assert_eq!(AgentKind::Custom.ipc_name(), "custom");
        assert_eq!(AgentKind::from_raw_value("opencode"), Some(AgentKind::OpenCode));
        assert_eq!(AgentKind::infer("zsh", Some("GitHub-Copilot")), Some(AgentKind::Copilot));
        assert_eq!(AgentKind::infer("Codex", None), Some(AgentKind::Codex));
        assert_eq!(AgentKind::infer("claude-code", None), None);
        assert_eq!(AgentKind::ClaudeCode.short_name(), "Claude");
        assert_eq!(AgentRunState::NeedsInput.display_name(), "needs input");
        assert_eq!(AgentRunState::from_raw_value("needs-input"), Some(AgentRunState::NeedsInput));
    }

    #[test]
    fn start_commands() {
        use ShellSyntax::{Cmd, Posix, PowerShell};
        assert_eq!(AgentKind::ClaudeCode.start_command(None, "  ", Posix), "claude");
        assert_eq!(
            AgentKind::ClaudeCode.start_command(Some(" opus "), "it's done", Posix),
            "claude --model 'opus' 'it'\\''s done'"
        );
        assert_eq!(AgentKind::Copilot.start_command(None, "go", Posix), "copilot -i 'go'");
        assert_eq!(AgentKind::OpenCode.start_command(Some(""), "go", Posix), "opencode --prompt 'go'");
        assert_eq!(
            AgentKind::Hermes.start_command(Some("m"), "go", Posix),
            "_BOO_FIRST_PROMPT='go' hermes chat --model 'm'"
        );
        assert_eq!(AgentKind::Custom.start_command(None, "go", Posix), "claude 'go'");
        assert_eq!(with_task_setup("claude", " pnpm i \n", Posix), "pnpm i; claude");
        assert_eq!(with_task_setup("claude", " ", Posix), "claude");

        assert_eq!(AgentKind::ClaudeCode.start_command(None, "it's", PowerShell), "claude 'it''s'");
        assert_eq!(AgentKind::Hermes.start_command(None, "go", PowerShell), "$env:_BOO_FIRST_PROMPT='go'; hermes chat");
        assert_eq!(
            AgentKind::ClaudeCode.start_command(None, "say \"a & b\"\nok", Cmd),
            "claude \"say \"\"a & b\"\" ok\""
        );
        assert_eq!(AgentKind::Hermes.start_command(None, "go", Cmd), "set \"_BOO_FIRST_PROMPT=go\" & hermes chat");
        assert_eq!(with_task_setup("claude", "pnpm i", Cmd), "pnpm i & claude");
    }

    #[test]
    fn resume_commands() {
        assert_eq!(AgentKind::ClaudeCode.resume_command("abc-1").as_deref(), Some("claude --resume abc-1"));
        assert_eq!(AgentKind::Codex.resume_command("abc").as_deref(), Some("codex resume abc"));
        assert_eq!(AgentKind::OpenCode.resume_command("ses_1").as_deref(), Some("opencode --session ses_1"));
        assert_eq!(AgentKind::Copilot.resume_command("x").as_deref(), Some("copilot --resume x"));
        assert_eq!(AgentKind::Pi.resume_command("x"), None);
        assert_eq!(AgentKind::ClaudeCode.resume_command("a; rm -rf ~"), None);
        assert_eq!(AgentKind::ClaudeCode.resume_command(" "), None);
    }

    #[test]
    fn shell_syntax_comes_from_the_program_name() {
        assert_eq!(ShellSyntax::of_program("/bin/zsh"), ShellSyntax::Posix);
        assert_eq!(ShellSyntax::of_program(r"C:\Windows\System32\cmd.exe"), ShellSyntax::Cmd);
        assert_eq!(ShellSyntax::of_program("PowerShell.EXE"), ShellSyntax::PowerShell);
        assert_eq!(ShellSyntax::of_program(r"C:\Program Files\PowerShell\7\pwsh.exe"), ShellSyntax::PowerShell);
        assert_eq!(ShellSyntax::of_program("bash.exe"), ShellSyntax::Posix);
        assert_eq!(ShellSyntax::PowerShell.set_env("A", "x'y"), "$env:A='x''y'");
    }
}
