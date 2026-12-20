//! Wires Boo into the shells and coding agents on this machine, at startup.
//!
//! - `~/.boo/bin/boo` and `~/.boo/shell-integration/boo-mcp`: stable
//!   launchers for the `boo` and `boo-mcp` programs next to the app.
//! - `~/.boo/shell-integration/boo.{zsh,bash,fish}`: command marks, `boo` on
//!   PATH, agent exits; sourced from the shell's rc file (one line, added once).
//! - The agent hook `boo hook` registered in Claude Code, Codex and Copilot,
//!   and Boo's plugins for OpenCode, pi and Hermes. An agent never set up on
//!   this machine is skipped; user entries in its config are kept.
//!
//! While agents are off, only `~/.boo/agents-disabled` is written: the hooks
//! already installed see it and do nothing.

use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// Claude Code events the hook reports, plus SessionStart, where it tells the
/// agent about the `boo` CLI. Subagent starts and stops tell a turn that ends
/// with background work left.
pub const CLAUDE_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Notification",
    "Stop",
    "StopFailure",
    "SubagentStart",
    "SubagentStop",
    "SessionEnd",
];

/// PreToolUse is needed only to read the question an agent asks.
const CLAUDE_MATCHERS: &[(&str, &str)] = &[("PreToolUse", "AskUserQuestion")];

/// Codex lifecycle hooks the hook reports.
pub const CODEX_EVENTS: &[&str] =
    &["SessionStart", "UserPromptSubmit", "PostToolUse", "PermissionRequest", "Stop", "Interrupt", "SessionEnd"];

/// Copilot CLI hook events the hook reports.
pub const COPILOT_EVENTS: &[&str] =
    &["sessionStart", "userPromptSubmitted", "preToolUse", "notification", "agentStop", "errorOccurred", "sessionEnd"];

/// Commands of earlier Boo releases' hook, replaced by `boo hook`.
const RETIRED_HOOK: &str = "boo-claude-hook";

const SHELL_SCRIPTS: &[(&str, &str)] = &[
    ("boo.zsh", include_str!("../assets/integration/boo.zsh")),
    ("boo.bash", include_str!("../assets/integration/boo.bash")),
    ("boo.fish", include_str!("../assets/integration/boo.fish")),
];
const OPENCODE_PLUGIN: &str = include_str!("../assets/integration/boo-opencode-plugin.js");
const PI_EXTENSION: &str = include_str!("../assets/integration/boo-pi-extension.ts");
const HERMES_PLUGIN: &str = include_str!("../assets/integration/boo-hermes-plugin.py");
const HERMES_MANIFEST: &str = "name: boo\nversion: 1.0.0\n\
description: Reports Hermes' state to Boo's agent inbox and types Boo's first prompt.\n";

/// Marks the rc line Boo adds, so it is added once.
const RC_SENTINEL: &str = "# Boo shell integration";

/// Where integration files go, and where Boo's programs are.
#[derive(Clone, Debug)]
pub struct Integration {
    home: PathBuf,
    /// The folder with `boo` and `boo-mcp`; None skips the launchers.
    programs: Option<PathBuf>,
    copilot_home: Option<PathBuf>,
}

impl Integration {
    pub fn new(home: impl Into<PathBuf>, programs: Option<PathBuf>) -> Self {
        Self { home: home.into(), programs, copilot_home: None }
    }

    /// Copilot's home when `$COPILOT_HOME` moves it.
    pub fn with_copilot_home(mut self, dir: Option<PathBuf>) -> Self {
        self.copilot_home = dir.filter(|d| !d.as_os_str().is_empty());
        self
    }

    fn boo_dir(&self) -> PathBuf {
        self.home.join(".boo")
    }

    fn shell_dir(&self) -> PathBuf {
        self.boo_dir().join("shell-integration")
    }

    /// `~/.boo/agents-disabled`: present while agents are off.
    pub fn disabled_flag(&self) -> PathBuf {
        self.boo_dir().join("agents-disabled")
    }

    /// `~/.boo/bin/boo` (`boo.cmd` on Windows): what agents' hooks run.
    pub fn cli_launcher(&self) -> PathBuf {
        self.boo_dir().join("bin").join(if cfg!(windows) { "boo.cmd" } else { "boo" })
    }

    /// `~/.boo/shell-integration/boo-mcp`: agents' MCP configs start this.
    pub fn mcp_launcher(&self) -> PathBuf {
        self.shell_dir().join(if cfg!(windows) { "boo-mcp.cmd" } else { "boo-mcp" })
    }

    /// The hook command line for `args`, as an agent's shell runs it.
    pub fn hook_command(&self, args: &str) -> String {
        format!("{} hook {args}", shell_word(&self.cli_launcher().to_string_lossy()))
    }

    /// Applies the agents switch. Returns what could not be written.
    pub fn sync(&self, agents_enabled: bool) -> Vec<String> {
        let mut problems = Vec::new();
        let mut note = |what: &str, result: std::io::Result<()>| {
            if let Err(e) = result {
                problems.push(format!("{what}: {e}"));
            }
        };
        if !agents_enabled {
            note("agents-disabled flag", write_if_changed(&self.disabled_flag(), b"", false));
            return problems;
        }
        if self.disabled_flag().exists() {
            note("agents-disabled flag", std::fs::remove_file(self.disabled_flag()));
        }
        note("launchers", self.install_launchers());
        note("shell integration", self.install_shell_scripts());
        note("Claude Code hook", self.install_claude());
        note("Codex hooks", self.install_codex());
        note("Copilot hooks", self.install_copilot());
        note("OpenCode plugin", self.install_plugins());
        problems
    }

    fn install_launchers(&self) -> std::io::Result<()> {
        let Some(programs) = &self.programs else { return Ok(()) };
        let exe =
            |program: &str| programs.join(if cfg!(windows) { format!("{program}.exe") } else { program.to_string() });
        let (boo, boo_mcp) = (exe("boo"), exe("boo-mcp"));
        if boo.exists() {
            write_if_changed(&self.cli_launcher(), launcher_script(&boo, "").as_bytes(), true)?;
        }
        // Windows ships no boo-mcp.exe: `boo mcp` serves MCP there.
        let mcp = if boo_mcp.exists() {
            Some(launcher_script(&boo_mcp, ""))
        } else if boo.exists() {
            Some(launcher_script(&boo, "mcp "))
        } else {
            None
        };
        if let Some(script) = mcp {
            write_if_changed(&self.mcp_launcher(), script.as_bytes(), true)?;
        }
        Ok(())
    }

    fn install_shell_scripts(&self) -> std::io::Result<()> {
        let dir = self.shell_dir();
        for (name, body) in SHELL_SCRIPTS {
            write_if_changed(&dir.join(name), body.as_bytes(), true)?;
        }
        if cfg!(windows) {
            return Ok(());
        }
        let rc_files = [
            (".zshrc", "boo.zsh"),
            (".bashrc", "boo.bash"),
            (".bash_profile", "boo.bash"),
            (".config/fish/config.fish", "boo.fish"),
        ];
        for (rc, script) in rc_files {
            let rc = self.home.join(rc);
            let Ok(existing) = std::fs::read_to_string(&rc) else { continue };
            if let Some(updated) = with_rc_line(&existing, &dir.join(script)) {
                write_user_file(&rc, updated.as_bytes())?;
            }
        }
        Ok(())
    }

    fn install_claude(&self) -> std::io::Result<()> {
        let dir = self.home.join(".claude");
        if !dir.is_dir() {
            return Ok(());
        }
        let path = dir.join("settings.json");
        let mut root = match read_json(&path)? {
            Some(root) => root,
            None if path.exists() => return Ok(()), // never overwrite a file we can't read back
            None => json!({}),
        };
        let spec = HookSpec { events: CLAUDE_EVENTS, matchers: CLAUDE_MATCHERS, run_async: true, timeout: 5 };
        if merge_hooks(&mut root, &self.hook_command("claude"), &spec) {
            write_user_file(&path, pretty(&root).as_bytes())?;
        }
        Ok(())
    }

    fn install_codex(&self) -> std::io::Result<()> {
        let dir = self.home.join(".codex");
        if !dir.is_dir() {
            return Ok(());
        }
        let hooks = dir.join("hooks.json");
        let mut root = match read_json(&hooks)? {
            Some(root) => root,
            None if hooks.exists() => json!(null),
            None => json!({}),
        };
        // Codex runs every hook in sync: keep it short.
        let spec = HookSpec { events: CODEX_EVENTS, matchers: &[], run_async: false, timeout: 3 };
        if root.is_object() && merge_hooks(&mut root, &self.hook_command("codex-hooks"), &spec) {
            write_user_file(&hooks, pretty(&root).as_bytes())?;
        }
        let config = dir.join("config.toml");
        let existing = std::fs::read_to_string(&config).unwrap_or_default();
        if let Some(updated) = with_codex_notify(&existing, &self.cli_launcher().to_string_lossy()) {
            write_user_file(&config, updated.as_bytes())?;
        }
        Ok(())
    }

    fn install_copilot(&self) -> std::io::Result<()> {
        let home = self.copilot_home.clone().unwrap_or_else(|| self.home.join(".copilot"));
        if !home.is_dir() {
            return Ok(());
        }
        let hooks: Map<String, Value> = COPILOT_EVENTS
            .iter()
            .map(|event| {
                let entry = json!([{"type": "command", "bash": self.hook_command(&format!("copilot {event}")), "timeoutSec": 5}]);
                ((*event).to_string(), entry)
            })
            .collect();
        let body = pretty(&json!({"version": 1, "hooks": hooks}));
        write_if_changed(&home.join("hooks").join("boo.json"), body.as_bytes(), false)
    }

    fn install_plugins(&self) -> std::io::Result<()> {
        let opencode = self.home.join(".config/opencode");
        if opencode.is_dir() {
            // Current OpenCode reads plugins/; older releases plugin/.
            let legacy = opencode.join("plugin");
            let dir =
                if legacy.is_dir() && !opencode.join("plugins").exists() { legacy } else { opencode.join("plugins") };
            write_if_changed(&dir.join("boo.js"), OPENCODE_PLUGIN.as_bytes(), false)?;
        }
        let pi = self.home.join(".pi/agent");
        if pi.is_dir() {
            write_if_changed(&pi.join("extensions/boo.ts"), PI_EXTENSION.as_bytes(), false)?;
        }
        let hermes = self.home.join(".hermes");
        if hermes.is_dir() {
            let dir = hermes.join("plugins/boo");
            write_if_changed(&dir.join("plugin.yaml"), HERMES_MANIFEST.as_bytes(), false)?;
            write_if_changed(&dir.join("__init__.py"), HERMES_PLUGIN.as_bytes(), false)?;
        }
        Ok(())
    }
}

/// How a hook is registered in a Claude-style `hooks` table.
pub struct HookSpec<'a> {
    pub events: &'a [&'a str],
    pub matchers: &'a [(&'a str, &'a str)],
    /// Run without waiting (SessionStart always waits: its output is read).
    pub run_async: bool,
    pub timeout: u64,
}

/// Adds `command` to `root.hooks` for every event in `spec` that lacks it
/// and drops the retired hook's entries. Other entries stay. True when
/// `root` changed.
pub fn merge_hooks(root: &mut Value, command: &str, spec: &HookSpec<'_>) -> bool {
    let Some(object) = root.as_object_mut() else { return false };
    let hooks = object.entry("hooks").or_insert_with(|| json!({}));
    let Some(hooks) = hooks.as_object_mut() else { return false };
    let mut changed = false;
    let commands = |entry: &Value| -> Vec<String> {
        entry
            .get("hooks")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter().filter_map(|h| h.get("command").and_then(Value::as_str)).map(str::to_string).collect()
            })
            .unwrap_or_default()
    };
    for entries in hooks.values_mut() {
        let Some(list) = entries.as_array_mut() else { continue };
        let before = list.len();
        list.retain(|entry| !commands(entry).iter().any(|c| c.contains(RETIRED_HOOK)));
        changed |= list.len() != before;
    }
    hooks.retain(|_, entries| entries.as_array().is_none_or(|list| !list.is_empty()));
    for event in spec.events {
        let entries = hooks.entry(event.to_string()).or_insert_with(|| json!([]));
        let Some(list) = entries.as_array_mut() else { continue };
        if list.iter().any(|entry| commands(entry).iter().any(|c| c == command)) {
            continue;
        }
        let mut hook = json!({"type": "command", "command": command, "timeout": spec.timeout});
        if spec.run_async && *event != "SessionStart" {
            hook["async"] = json!(true);
        }
        let mut entry = json!({"hooks": [hook]});
        if let Some((_, matcher)) = spec.matchers.iter().find(|(name, _)| name == event) {
            entry["matcher"] = json!(matcher);
        }
        list.push(entry);
        changed = true;
    }
    changed
}

/// `toml` with Boo's hook as Codex' `notify` program; None when it already
/// sets another one (Codex takes one) or ours. A retired Boo hook is replaced.
pub fn with_codex_notify(toml: &str, launcher: &str) -> Option<String> {
    let quoted = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let line = format!("notify = [{}, \"hook\", \"codex\"]", quoted(launcher));
    let lines: Vec<&str> = toml.lines().collect();
    for (index, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.starts_with('[') {
            break; // a table: top-level keys end here
        }
        let is_notify = trimmed.strip_prefix("notify").is_some_and(|rest| rest.trim_start().starts_with('='));
        if !is_notify {
            continue;
        }
        if !trimmed.contains(RETIRED_HOOK) {
            return None;
        }
        let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        out[index] = line;
        let mut text = out.join("\n");
        if toml.ends_with('\n') {
            text.push('\n');
        }
        return Some(text);
    }
    let block = format!("# Boo agent inbox: reports when a Codex turn ends.\n{line}\n");
    Some(if toml.is_empty() { block } else { format!("{block}\n{toml}") })
}

/// `rc` with a line that sources `script`; None when Boo's line is there.
pub fn with_rc_line(rc: &str, script: &Path) -> Option<String> {
    if rc.contains(RC_SENTINEL) {
        return None;
    }
    let path = script.to_string_lossy();
    let source = if path.ends_with(".fish") {
        format!("if test -f \"{path}\"; source \"{path}\"; end")
    } else {
        format!("[ -f \"{path}\" ] && source \"{path}\"")
    };
    Some(format!("{rc}\n{RC_SENTINEL}\n{source}\n"))
}

/// A launcher that runs `exe` with its arguments.
/// `args` go before the caller's arguments: empty, or words that each end in a space.
fn launcher_script(exe: &Path, args: &str) -> String {
    let exe = exe.to_string_lossy();
    if cfg!(windows) {
        format!("@echo off\r\nrem Written by Boo on every launch.\r\n\"{exe}\" {args}%*\r\n")
    } else {
        format!("#!/bin/sh\n# Written by Boo on every launch.\nexec {} {args}\"$@\"\n", shell_word(&exe))
    }
}

/// `s` as one word for the shell an agent runs its hooks with.
fn shell_word(s: &str) -> String {
    if cfg!(windows) {
        return format!("\"{s}\"");
    }
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+:@%".contains(c)) {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn pretty(value: &Value) -> String {
    let mut text = serde_json::to_string_pretty(value).unwrap_or_default();
    text.push('\n');
    text
}

/// The JSON object in `path`; None when it is missing or not an object.
fn read_json(path: &Path) -> std::io::Result<Option<Value>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice::<Value>(&bytes).ok().filter(Value::is_object)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Writes a file Boo owns unless it already holds `bytes`.
fn write_if_changed(path: &Path, bytes: &[u8], executable: bool) -> std::io::Result<()> {
    if std::fs::read(path).is_ok_and(|current| current == bytes) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("boo-tmp");
    std::fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = executable;
    std::fs::rename(&tmp, path)
}

/// Writes a file the user owns: through a symlink (dotfiles often link into
/// a repo) and keeping its permissions.
fn write_user_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let permissions = std::fs::metadata(&target).ok().map(|m| m.permissions());
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = target.with_extension("boo-tmp");
    std::fs::write(&tmp, bytes)?;
    if let Some(permissions) = permissions {
        std::fs::set_permissions(&tmp, permissions)?;
    }
    std::fs::rename(&tmp, &target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boo-integration-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn claude_spec() -> HookSpec<'static> {
        HookSpec { events: CLAUDE_EVENTS, matchers: CLAUDE_MATCHERS, run_async: true, timeout: 5 }
    }

    #[test]
    fn merge_adds_each_event_once_and_keeps_user_hooks() {
        let mut root =
            json!({"model": "x", "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "say done"}]}]}});
        assert!(merge_hooks(&mut root, "/b/boo hook claude", &claude_spec()));
        assert!(!merge_hooks(&mut root, "/b/boo hook claude", &claude_spec()));
        let hooks = root["hooks"].as_object().unwrap();
        assert_eq!(hooks.len(), CLAUDE_EVENTS.len());
        assert_eq!(hooks["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(hooks["Stop"][0]["hooks"][0]["command"], "say done");
        assert_eq!(hooks["Stop"][1]["hooks"][0]["async"], true);
        assert!(hooks["SessionStart"][0]["hooks"][0].get("async").is_none());
        assert_eq!(hooks["PreToolUse"][0]["matcher"], "AskUserQuestion");
        assert_eq!(root["model"], "x");
    }

    #[test]
    fn merge_replaces_the_retired_hook() {
        let old = json!([{"hooks": [{"type": "command", "command": "/h/.boo/shell-integration/boo-claude-hook"}]}]);
        let mut root = json!({"hooks": {"Stop": old.clone(), "Elicitation": old}});
        assert!(merge_hooks(&mut root, "boo hook claude", &claude_spec()));
        let text = root.to_string();
        assert!(!text.contains("boo-claude-hook"), "{text}");
        assert!(root["hooks"].get("Elicitation").is_none());
        assert_eq!(root["hooks"]["Stop"][0]["hooks"][0]["command"], "boo hook claude");
    }

    #[test]
    fn codex_notify_is_added_once_and_never_replaces_another_program() {
        let added = with_codex_notify("model = \"o3\"\n", "/h/.boo/bin/boo").unwrap();
        assert!(added.starts_with("# Boo agent inbox"));
        assert!(added.contains("notify = [\"/h/.boo/bin/boo\", \"hook\", \"codex\"]\n\nmodel = \"o3\"\n"));
        assert_eq!(with_codex_notify(&added, "/h/.boo/bin/boo"), None);
        assert_eq!(with_codex_notify("notify = [\"other\"]\n", "/b"), None);
        // A key inside a table is not the top-level notify.
        assert!(with_codex_notify("[tui]\nnotify = true\n", "/b").is_some());
        let retired = "notify = [\"/h/.boo/shell-integration/boo-claude-hook\", \"codex\"]\nmodel = \"o3\"\n";
        assert_eq!(
            with_codex_notify(retired, "/b").unwrap(),
            "notify = [\"/b\", \"hook\", \"codex\"]\nmodel = \"o3\"\n"
        );
    }

    #[test]
    fn rc_line_is_added_once() {
        let script = Path::new("/h/.boo/shell-integration/boo.zsh");
        let rc = with_rc_line("export A=1\n", script).unwrap();
        assert!(rc.ends_with("# Boo shell integration\n[ -f \"/h/.boo/shell-integration/boo.zsh\" ] && source \"/h/.boo/shell-integration/boo.zsh\"\n"));
        assert_eq!(with_rc_line(&rc, script), None);
        let fish = with_rc_line("", Path::new("/h/boo.fish")).unwrap();
        assert!(fish.contains("if test -f \"/h/boo.fish\"; source \"/h/boo.fish\"; end"));
    }

    #[test]
    fn shell_words_are_quoted_only_when_needed() {
        if cfg!(windows) {
            return;
        }
        assert_eq!(shell_word("/Users/me/.boo/bin/boo"), "/Users/me/.boo/bin/boo");
        assert_eq!(shell_word("/Users/my name/it's"), "'/Users/my name/it'\\''s'");
    }

    #[test]
    fn sync_installs_for_agents_that_are_set_up() {
        let home = temp("sync");
        let programs = home.join("app");
        std::fs::create_dir_all(&programs).unwrap();
        let exe = if cfg!(windows) { "boo.exe" } else { "boo" };
        std::fs::write(programs.join(exe), "").unwrap();
        for dir in [".claude", ".codex", ".copilot", ".config/opencode", ".pi/agent", ".hermes"] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
        }
        std::fs::write(home.join(".zshrc"), "# mine\n").unwrap();
        let integration = Integration::new(&home, Some(programs.clone()));
        assert_eq!(integration.sync(true), Vec::<String>::new());

        let launcher = std::fs::read_to_string(integration.cli_launcher()).unwrap();
        assert!(launcher.contains(&programs.join(exe).to_string_lossy().to_string()));
        let mcp = std::fs::read_to_string(integration.mcp_launcher()).unwrap();
        assert!(mcp.contains(" mcp "), "no boo-mcp next to the app: `boo mcp` serves MCP");
        std::fs::write(programs.join(if cfg!(windows) { "boo-mcp.exe" } else { "boo-mcp" }), "").unwrap();
        assert!(integration.sync(true).is_empty());
        let mcp = std::fs::read_to_string(integration.mcp_launcher()).unwrap();
        assert!(mcp.contains("boo-mcp") && !mcp.contains(" mcp "), "a boo-mcp next to the app wins");
        let claude = std::fs::read_to_string(home.join(".claude/settings.json")).unwrap();
        assert!(claude.contains("hook claude"));
        let codex = std::fs::read_to_string(home.join(".codex/hooks.json")).unwrap();
        assert!(codex.contains("hook codex-hooks"));
        assert!(std::fs::read_to_string(home.join(".codex/config.toml")).unwrap().contains("\"hook\", \"codex\""));
        assert!(std::fs::read_to_string(home.join(".copilot/hooks/boo.json")).unwrap().contains("copilot agentStop"));
        assert!(home.join(".config/opencode/plugins/boo.js").exists());
        assert!(home.join(".pi/agent/extensions/boo.ts").exists());
        assert!(home.join(".hermes/plugins/boo/__init__.py").exists());
        assert!(home.join(".boo/shell-integration/boo.bash").exists());
        if cfg!(unix) {
            assert!(std::fs::read_to_string(home.join(".zshrc")).unwrap().contains(RC_SENTINEL));
        }

        // Off: only the flag; on again removes it. A second sync changes nothing.
        assert!(integration.sync(false).is_empty());
        assert!(integration.disabled_flag().exists());
        assert!(integration.sync(true).is_empty());
        assert!(!integration.disabled_flag().exists());
        assert_eq!(std::fs::read_to_string(home.join(".claude/settings.json")).unwrap(), claude);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn sync_skips_agents_never_set_up_and_unreadable_settings() {
        let home = temp("skip");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::write(home.join(".claude/settings.json"), "{ not json").unwrap();
        assert!(Integration::new(&home, None).sync(true).is_empty());
        assert_eq!(std::fs::read_to_string(home.join(".claude/settings.json")).unwrap(), "{ not json");
        assert!(!home.join(".codex").exists() && !home.join(".boo/bin").exists());
        let _ = std::fs::remove_dir_all(&home);
    }
}
